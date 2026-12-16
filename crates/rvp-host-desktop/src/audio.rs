//! Audio output: a `cpal` stream fed from a ring buffer, and a silent stand-in driven by the wall clock when there is no device.
//!
//! The player writes decoded samples into the ring from the UI thread; the device callback takes them out. `queued_frames` is what is
//! in the ring and `output_latency_us` is the device's own delay (what `cpal` predicts between the callback and the sound leaving),
//! which together are what the player needs to keep video in step with what is heard.
use crate::audio_watch::{StreamWatch, Verdict};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, Stream, StreamConfig};
use rvp_core::{AudioParams, Timestamp};
use rvp_host::{AudioIssue, AudioSink, HostError, retry_delay_us};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A second of audio at most is held between the player and the device.
const RING_SECONDS: usize = 1;

struct Ring {
    buf: Vec<f32>,
    /// Read and write positions in samples, counting up forever (the buffer is indexed modulo its length).
    read: u64,
    write: u64,
}

impl Ring {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len.max(1)], read: 0, write: 0 }
    }

    fn len(&self) -> usize {
        (self.write - self.read) as usize
    }

    fn free(&self) -> usize {
        self.buf.len() - self.len()
    }

    fn push(&mut self, data: &[f32]) {
        let n = self.buf.len() as u64;
        for &s in data {
            self.buf[(self.write % n) as usize] = s;
            self.write += 1;
        }
    }

    /// Copy up to `out.len()` samples out; returns how many.
    fn pop_into(&mut self, out: &mut [f32]) -> usize {
        let n = self.buf.len() as u64;
        let take = self.len().min(out.len());
        for o in out.iter_mut().take(take) {
            *o = self.buf[(self.read % n) as usize];
            self.read += 1;
        }
        take
    }

    fn clear(&mut self) {
        self.read = self.write;
    }
}

/// State shared with the device callback.
struct Shared {
    ring: Mutex<Ring>,
    paused: AtomicBool,
    volume: AtomicU32,
    /// Device delay in microseconds as last predicted by the backend.
    latency_us: AtomicI64,
    /// Frames the device has taken (played), for the report.
    played_frames: AtomicU64,
    /// The stream reported an error (device unplugged, taken by another program, the sound server gone).
    failed: AtomicBool,
    /// What the system said when it did.
    fail_reason: Mutex<String>,
    /// Device callbacks so far (paused or not): the stream's heartbeat, which decides whether a reported error stopped it.
    callbacks: AtomicU64,
}

/// Where the sound goes.
enum Output {
    /// Not opened yet.
    Closed,
    /// A device.
    Device { _stream: Stream, name: String },
    /// No device: the ring is drained in wall-clock time so playback still runs (video, seeking, the clock).
    Silent { last: Instant },
    /// The device failed (or could not be opened because another program holds it, or it is gone): nothing drains the ring, so the audio clock and
    /// the position stand still and the queued audio waits. Retried with a growing pause until it works; the same format is used so the
    /// queued audio fits.
    Failed { device: String, issue: AudioIssue, attempt: u32, next_try: Instant },
}

/// The audio sink of the desktop host.
pub struct DesktopAudio {
    shared: Arc<Shared>,
    out: Output,
    params: Option<AudioParams>,
    /// Channels of the stream when the device has more than the player writes.
    device_channels: u16,
    force_silent: bool,
    written: u64,
    silent_carry: f64,
    /// The device the sound came back on, until the application has said so.
    recovered: Option<String>,
    /// The name of the device last tried, for the messages.
    last_device: String,
    /// What the open stream was asked for: asking again for the same keeps the stream (rebuilding it leaves a gap in the sound).
    last_want: Option<AudioParams>,
    /// A reported stream error waiting for the heartbeat's verdict.
    watch: StreamWatch,
    /// Where the person wants the sound (Linux; without it, always the system's default).
    #[cfg(target_os = "linux")]
    route: Option<crate::outputs::SharedRoute>,
    /// The chosen device the stream was last opened for (`None`: the default).
    on: Option<String>,
}

/// A device to open, and its id when it is the person's choice rather than the system's default.
type Target = (cpal::Device, Option<String>);

/// How much sound the sound server holds per callback, for a chosen device (it keeps two of these). Its own default is up to two seconds,
/// which pausing and seeking would lag behind.
const SERVER_PERIOD_MS: u32 = 40;

/// The audio system of the system's default device. On Linux that is ALSA by name: with its `pulseaudio` feature on, `cpal` would prefer
/// the sound server, which this app uses only for a device the person chose.
fn default_host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    if let Ok(alsa) = cpal::host_from_id(cpal::HostId::Alsa) {
        return alsa;
    }
    cpal::default_host()
}

/// The ring's lock, whatever happened to the thread that held it last: the ring is plain numbers, so what a panic left is still usable, and
/// neither the device's callback nor the player's thread may panic because of another thread's failure.
/// An audio error as the words [`rvp_host::classify`] understands (the platform's own wording where it has one), so busy, gone and the
/// rest are told apart the same way on every backend.
fn describe(e: &cpal::Error) -> String {
    match e.kind() {
        cpal::ErrorKind::DeviceBusy => "Device or resource busy".to_string(),
        cpal::ErrorKind::DeviceNotAvailable => "DeviceNotAvailable".to_string(),
        cpal::ErrorKind::HostUnavailable => "the sound server is not available".to_string(),
        cpal::ErrorKind::StreamInvalidated => {
            "the stream is no longer valid (device invalidated)".to_string()
        }
        _ => e.to_string(),
    }
}

fn lock_text(m: &Mutex<String>) -> std::sync::MutexGuard<'_, String> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn lock_ring(m: &Mutex<Ring>) -> std::sync::MutexGuard<'_, Ring> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl DesktopAudio {
    /// A closed sink; `silent` never touches a device.
    pub fn new(silent: bool) -> Self {
        Self {
            shared: Arc::new(Shared {
                ring: Mutex::new(Ring::new(1)),
                paused: AtomicBool::new(true),
                volume: AtomicU32::new(1.0f32.to_bits()),
                latency_us: AtomicI64::new(40_000),
                played_frames: AtomicU64::new(0),
                failed: AtomicBool::new(false),
                fail_reason: Mutex::new(String::new()),
                callbacks: AtomicU64::new(0),
            }),
            out: Output::Closed,
            params: None,
            device_channels: 2,
            force_silent: silent,
            written: 0,
            silent_carry: 0.0,
            recovered: None,
            last_device: String::new(),
            last_want: None,
            watch: StreamWatch::default(),
            #[cfg(target_os = "linux")]
            route: None,
            on: None,
        }
    }

    /// Play where `route` says from now on.
    #[cfg(target_os = "linux")]
    pub fn follow(&mut self, route: crate::outputs::SharedRoute) {
        self.route = Some(route);
    }

    /// The chosen device, while there is one and it is there.
    fn chosen_device(&self) -> Option<(String, cpal::Device)> {
        #[cfg(target_os = "linux")]
        return crate::outputs::lock(self.route.as_ref()?).target();
        #[cfg(not(target_os = "linux"))]
        None
    }

    fn target(&self) -> Result<Target, String> {
        if let Some((id, device)) = self.chosen_device() {
            return Ok((device, Some(id)));
        }
        Ok((default_host().default_output_device().ok_or("no audio output device")?, None))
    }

    /// Move what is playing when the choice changed, or its device came or went.
    fn follow_route(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(route) = &self.route {
            let open = matches!(self.out, Output::Device { .. });
            let want = {
                let mut r = crate::outputs::lock(route);
                r.set_on(open.then(|| self.on.clone()));
                r.target().map(|t| t.0)
            };
            if want != self.on && !matches!(self.out, Output::Closed) {
                self.shared.failed.store(false, Ordering::Relaxed);
                self.watch.reset();
                let device = self.last_device.clone();
                self.reopen(device, 0);
            }
        }
    }

    /// What the sound goes to: the device's name, or `none`.
    pub fn backend(&self) -> String {
        match &self.out {
            Output::Device { name, .. } => format!("cpal:{name}"),
            Output::Silent { .. } => "none".into(),
            Output::Failed { device, .. } => format!("failed:{device}"),
            Output::Closed => "closed".into(),
        }
    }

    /// Frames accepted since the device was opened.
    pub fn frames_written(&self) -> u64 {
        self.written
    }

    /// Frames the device (or the silent clock) has consumed.
    pub fn frames_played(&self) -> u64 {
        self.shared.played_frames.load(Ordering::Relaxed)
    }

    /// True if the device reported an error since it was opened.
    pub fn failed(&self) -> bool {
        self.shared.failed.load(Ordering::Relaxed) || matches!(self.out, Output::Failed { .. })
    }

    fn ring_sized(&self, frames: usize, channels: usize) {
        *lock_ring(&self.shared.ring) = Ring::new(frames * channels * RING_SECONDS);
    }

    fn try_device(&mut self, want: AudioParams, keep_ring: bool) -> Result<AudioParams, String> {
        let (device, id) = self.target()?;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "default".into());
        self.last_device = name.clone();
        self.on = id;
        let (rate, channels, format, buffer_size) = if self.on.is_some() {
            // The sound server converts whatever it is given.
            let period = cpal::BufferSize::Fixed((want.sample_rate * SERVER_PERIOD_MS / 1000).max(1));
            (want.sample_rate, want.channels, SampleFormat::F32, period)
        } else {
            let default = device.default_output_config().map_err(|e| describe(&e))?;
            // Prefer exactly what the player has (its rate and channel count), else the device's default.
            let fits = device.supported_output_configs().is_ok_and(|mut configs| {
                configs.any(|c| {
                    c.channels() == want.channels
                        && c.min_sample_rate() <= want.sample_rate
                        && c.max_sample_rate() >= want.sample_rate
                })
            });
            let (rate, channels) = if fits {
                (want.sample_rate, want.channels)
            } else {
                (default.sample_rate(), default.channels())
            };
            // The callback converts from f32 to whatever the device likes.
            (rate, channels, default.sample_format(), cpal::BufferSize::Default)
        };
        let config = StreamConfig { channels, sample_rate: rate, buffer_size };
        let player_channels = want.channels.min(channels).max(1);
        self.device_channels = channels;
        if !keep_ring {
            self.ring_sized(rate as usize, player_channels as usize);
        }
        let stream = match format {
            SampleFormat::F32 => self.build::<f32>(&device, config, player_channels),
            SampleFormat::I16 => self.build::<i16>(&device, config, player_channels),
            SampleFormat::U16 => self.build::<u16>(&device, config, player_channels),
            SampleFormat::I32 => self.build::<i32>(&device, config, player_channels),
            SampleFormat::U8 => self.build::<u8>(&device, config, player_channels),
            SampleFormat::I8 => self.build::<i8>(&device, config, player_channels),
            SampleFormat::F64 => self.build::<f64>(&device, config, player_channels),
            other => Err(format!("unsupported sample format {other}")),
        }?;
        stream.play().map_err(|e| describe(&e))?;
        self.out = Output::Device { _stream: stream, name };
        Ok(AudioParams { sample_rate: rate, channels: player_channels })
    }

    fn build<T>(
        &self,
        device: &cpal::Device,
        config: StreamConfig,
        player_channels: u16,
    ) -> Result<Stream, String>
    where
        T: SizedSample + FromSample<f32> + Send + 'static,
    {
        let shared = self.shared.clone();
        let err_shared = self.shared.clone();
        let device_channels = config.channels as usize;
        let pc = player_channels as usize;
        let rate = config.sample_rate as f64;
        let mut scratch: Vec<f32> = Vec::new();
        device
            .build_output_stream(
                config,
                move |out: &mut [T], info: &cpal::OutputCallbackInfo| {
                    shared.callbacks.fetch_add(1, Ordering::Relaxed);
                    let ts = info.timestamp();
                    if let Some(d) = ts.playback.checked_duration_since(ts.callback) {
                        let us = d.as_micros() as i64;
                        // Smooth it: the backends report a jittery estimate.
                        let old = shared.latency_us.load(Ordering::Relaxed);
                        shared.latency_us.store((old * 7 + us) / 8, Ordering::Relaxed);
                    }
                    let frames = out.len() / device_channels.max(1);
                    if shared.paused.load(Ordering::Relaxed) {
                        out.fill(T::from_sample(0.0f32));
                        return;
                    }
                    scratch.resize(frames * pc, 0.0);
                    let got = lock_ring(&shared.ring).pop_into(&mut scratch) / pc.max(1);
                    let vol = f32::from_bits(shared.volume.load(Ordering::Relaxed));
                    for f in 0..frames {
                        for c in 0..device_channels {
                            let v = if f < got && c < pc { scratch[f * pc + c] * vol } else { 0.0 };
                            out[f * device_channels + c] = T::from_sample(v.clamp(-1.0, 1.0));
                        }
                    }
                    shared.played_frames.fetch_add(got as u64, Ordering::Relaxed);
                    let _ = rate;
                },
                move |err: cpal::Error| {
                    // A reroute to the new default device, an underrun and a refused real-time priority leave the stream running.
                    if matches!(
                        err.kind(),
                        cpal::ErrorKind::DeviceChanged
                            | cpal::ErrorKind::Xrun
                            | cpal::ErrorKind::RealtimeDenied
                    ) {
                        return;
                    }
                    *lock_text(&err_shared.fail_reason) = describe(&err);
                    err_shared.failed.store(true, Ordering::Relaxed);
                },
                None,
            )
            .map_err(|e| describe(&e))
    }

    /// Drain the silent clock's ring according to the wall clock.
    fn drain_silent(&mut self) {
        let Output::Silent { last } = &mut self.out else { return };
        let now = Instant::now();
        let dt = now.duration_since(*last).as_secs_f64();
        *last = now;
        if self.shared.paused.load(Ordering::Relaxed) {
            return;
        }
        let Some(p) = self.params else { return };
        self.silent_carry += dt * p.sample_rate as f64;
        let n = self.silent_carry as usize;
        self.silent_carry -= n as f64;
        let mut ring = lock_ring(&self.shared.ring);
        let take = (n * p.channels as usize).min(ring.len());
        ring.read += take as u64;
        self.shared.played_frames.fetch_add((take / p.channels.max(1) as usize) as u64, Ordering::Relaxed);
    }
}

impl AudioSink for DesktopAudio {
    fn open(&mut self, want: AudioParams) -> Result<AudioParams, HostError> {
        self.written = 0;
        self.recovered = None;
        let same = self.last_want == Some(want)
            && matches!(self.out, Output::Device { .. })
            && !self.force_silent
            && !self.shared.failed.load(Ordering::Relaxed);
        if let (true, Some(p)) = (same, self.params) {
            return Ok(p);
        }
        self.out = Output::Closed;
        self.watch.reset();
        self.last_want = Some(want);
        let got =
            if self.force_silent { Err("audio is off".to_string()) } else { self.try_device(want, false) };
        let params = match got {
            Ok(p) => p,
            Err(e) => {
                self.ring_sized(want.sample_rate as usize, want.channels as usize);
                // A machine without any output device plays silently, as it always did. A device that exists but cannot be used right now (taken by
                // another program, gone with its sound server) is waited for: the position stays, and the sound comes back by itself.
                let no_device = self.force_silent || e.contains("no audio output device");
                if no_device {
                    if !self.force_silent {
                        eprintln!("rusty-wave: no sound ({e}); playing silently");
                    }
                    self.out = Output::Silent { last: Instant::now() };
                } else {
                    eprintln!("rusty-wave: the audio output is not available ({e}); waiting for it");
                    let device = self.last_device.clone();
                    let issue = AudioIssue::from_error(&device, &e, None);
                    self.out = Output::Failed {
                        device,
                        issue,
                        attempt: 0,
                        next_try: Instant::now() + Duration::from_micros(retry_delay_us(0) as u64),
                    };
                }
                want
            }
        };
        self.params = Some(params);
        self.silent_carry = 0.0;
        self.shared.failed.store(false, Ordering::Relaxed);
        Ok(params)
    }

    fn queued_frames(&self) -> usize {
        let ch = self.params.map_or(1, |p| p.channels.max(1) as usize);
        let mut queued = lock_ring(&self.shared.ring).len();
        if let (Output::Silent { last }, Some(p)) = (&self.out, self.params) {
            // No device: what the wall clock has played since the ring was last drained is gone too.
            if !self.shared.paused.load(Ordering::Relaxed) {
                let gone =
                    (last.elapsed().as_secs_f64() * p.sample_rate as f64 + self.silent_carry) as usize * ch;
                queued = queued.saturating_sub(gone);
            }
        }
        queued / ch
    }

    fn output_latency_us(&self) -> Timestamp {
        match self.out {
            Output::Device { .. } => self.shared.latency_us.load(Ordering::Relaxed),
            _ => 0,
        }
    }

    fn write(&mut self, interleaved: &[f32]) -> usize {
        self.drain_silent();
        let Some(p) = self.params else { return 0 };
        let ch = p.channels.max(1) as usize;
        let mut ring = lock_ring(&self.shared.ring);
        let frames = (interleaved.len() / ch).min(ring.free() / ch);
        ring.push(&interleaved[..frames * ch]);
        self.written += frames as u64;
        frames
    }

    fn flush(&mut self) {
        self.drain_silent();
        lock_ring(&self.shared.ring).clear();
    }

    fn set_paused(&mut self, paused: bool) {
        self.drain_silent();
        // Pressing play asks for the output again at once.
        if let (false, Output::Failed { next_try, .. }) = (paused, &mut self.out) {
            *next_try = Instant::now();
        }
        self.shared.paused.store(paused, Ordering::Relaxed);
        if let Output::Silent { last } = &mut self.out {
            *last = Instant::now();
        }
    }

    fn issue(&self) -> Option<AudioIssue> {
        match &self.out {
            Output::Failed { issue, .. } => Some(issue.clone()),
            _ => None,
        }
    }

    fn maintain(&mut self) {
        // A reported error only makes the stream suspect: backends report errors the stream survives. Only a stream whose callbacks stopped
        // has failed: then keep what is queued, drop the stream, and wait for the device.
        let callbacks = self.shared.callbacks.load(Ordering::Relaxed);
        if self.shared.failed.swap(false, Ordering::Relaxed) && matches!(self.out, Output::Device { .. }) {
            if !self.watch.suspect() {
                eprintln!(
                    "rusty-wave: debug: the audio stream reported an error ({}); watching it",
                    lock_text(&self.shared.fail_reason)
                );
            }
            self.watch.error(Instant::now(), callbacks);
        }
        let verdict = if matches!(self.out, Output::Device { .. }) {
            self.watch.check(Instant::now(), callbacks)
        } else {
            Verdict::Healthy
        };
        if verdict == Verdict::Stalled {
            if let Output::Device { name, .. } = &self.out {
                let name = name.clone();
                let reason = lock_text(&self.shared.fail_reason).clone();
                let issue = AudioIssue::from_error(&name, &reason, None);
                eprintln!("rusty-wave: the audio stream failed ({reason}); waiting for {name}");
                self.out = Output::Failed {
                    device: name,
                    issue,
                    attempt: 0,
                    next_try: Instant::now() + Duration::from_micros(retry_delay_us(0) as u64),
                };
            }
            self.shared.failed.store(false, Ordering::Relaxed);
        }
        let Output::Failed { attempt, next_try, device, .. } = &self.out else { return };
        if Instant::now() < *next_try {
            return;
        }
        let (attempt, device) = (*attempt, device.clone());
        if self.reopen(device, attempt + 1) {
            self.recovered = Some(self.last_device.clone());
        }
    }

    fn take_recovered(&mut self) -> Option<String> {
        self.recovered.take()
    }

    fn set_volume(&mut self, volume: f32) {
        self.shared.volume.store(volume.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
    }
}

impl DesktopAudio {
    /// Advance the silent clock (called every tick so `queued_frames` stays honest without a device) and follow the choice of output.
    pub fn poll(&mut self) {
        self.drain_silent();
        self.follow_route();
    }

    /// Open the output again for what is playing, keeping what is queued; true when it plays. Otherwise it is tried again after a pause
    /// that grows with `attempt`. It follows the person's choice, or whatever the system default is now; never another device chosen here.
    fn reopen(&mut self, device: String, attempt: u32) -> bool {
        let Some(want) = self.params else { return false };
        self.out = Output::Closed;
        let reason = match self.try_device(want, true) {
            Ok(p) if p == want => {
                self.shared.failed.store(false, Ordering::Relaxed);
                self.watch.reset();
                return true;
            }
            Ok(p) => {
                self.out = Output::Closed; // a stream of another format cannot take the queued audio
                format!("the output now uses {} Hz, {} channels", p.sample_rate, p.channels)
            }
            Err(e) => e,
        };
        let name = if self.last_device.is_empty() { device } else { self.last_device.clone() };
        let issue = AudioIssue::from_error(&name, &reason, None);
        self.out = Output::Failed {
            device: name,
            issue,
            attempt,
            next_try: Instant::now() + Duration::from_micros(retry_delay_us(attempt) as u64),
        };
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_wraps_and_flushes() {
        let mut r = Ring::new(8);
        r.push(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        let mut out = [0.0; 4];
        assert_eq!(r.pop_into(&mut out), 4);
        assert_eq!(out, [1.0, 2.0, 3.0, 4.0]);
        r.push(&[7.0, 8.0, 9.0, 10.0]); // wraps
        assert_eq!(r.len(), 6);
        let mut out = [0.0; 8];
        assert_eq!(r.pop_into(&mut out), 6);
        assert_eq!(&out[..6], &[5.0, 6.0, 7.0, 8.0, 9.0, 10.0]);
        r.push(&[1.0; 5]);
        r.clear();
        assert_eq!((r.len(), r.free()), (0, 8));
    }

    /// Only tells the two apart where a sound server runs; elsewhere `cpal` has no other choice than ALSA.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_default_output_stays_on_alsa() {
        assert_eq!(default_host().id(), cpal::HostId::Alsa);
    }

    #[test]
    fn the_silent_sink_drains_in_wall_time() {
        let mut a = DesktopAudio::new(true);
        let p = a.open(AudioParams { sample_rate: 1000, channels: 2 }).unwrap();
        assert_eq!(p, AudioParams { sample_rate: 1000, channels: 2 });
        a.set_paused(false);
        assert_eq!(a.write(&vec![0.0; 2 * 400]), 400);
        std::thread::sleep(std::time::Duration::from_millis(150));
        a.poll();
        let q = a.queued_frames();
        assert!((150..=290).contains(&q), "{q}");
        assert_eq!(a.write(&vec![0.0; 2 * 5000]), 1000 - q);
        a.flush();
        assert_eq!(a.queued_frames(), 0);
        assert_eq!(a.backend(), "none");
    }
}

#[cfg(test)]
mod poison_tests {
    use super::*;

    #[test]
    fn a_poisoned_ring_is_still_usable_by_both_threads() {
        let m = Arc::new(Mutex::new(Ring::new(8)));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _g = m2.lock().unwrap();
            panic!("a thread dies holding the ring");
        })
        .join();
        assert!(m.lock().is_err(), "poisoned");
        let mut r = lock_ring(&m);
        r.clear();
        assert_eq!(r.len(), 0);
    }
}
