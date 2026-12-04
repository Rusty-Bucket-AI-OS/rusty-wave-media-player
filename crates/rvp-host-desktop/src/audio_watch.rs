//! Whether an audio stream that reported an error has really stopped.
//!
//! `cpal`'s backends report errors the stream survives: on ALSA (and PipeWire's ALSA plugin) a transient `EAGAIN`, `EINTR`, a suspend that
//! resumes or a status call that fails once all reach the error callback while the worker carries on calling for audio. Treating each as a
//! dead device dropped a healthy stream and posted "unplugged" while the sound played. So an error only makes the stream suspect; the
//! device's own callbacks decide: if they keep coming the stream is healthy and the error is forgotten, and only a stream whose callbacks
//! stop for [`STALL`] is failed.
use std::time::{Duration, Instant};

/// How long a suspect stream may go without a callback before it is failed. Device periods are 5–50 ms, so a live stream calls many times
/// in this window; a real unplug is noticed this much later than the error, which keeps the queued audio and the position anyway.
pub const STALL: Duration = Duration::from_millis(1_500);

/// Callbacks after the error that prove the stream is alive (one may already have been running when the error was reported).
const ALIVE_CALLBACKS: u64 = 2;

/// What [`StreamWatch::check`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// No error pending, or the stream kept calling after it.
    Healthy,
    /// An error is pending and the stream has not called since; not long enough to say.
    Waiting,
    /// The stream stopped calling after an error: it is gone.
    Stalled,
}

/// The pending error of one stream: when it came and how many callbacks the stream had made by then.
#[derive(Debug, Default)]
pub struct StreamWatch {
    suspect: Option<(Instant, u64)>,
}

impl StreamWatch {
    /// The stream reported an error at `now`, when its callback count was `callbacks`. A later error while one is pending keeps the first.
    pub fn error(&mut self, now: Instant, callbacks: u64) {
        self.suspect.get_or_insert((now, callbacks));
    }

    /// Whether an error is pending.
    pub fn suspect(&self) -> bool {
        self.suspect.is_some()
    }

    /// Decide on the pending error, given the callback count now. A verdict other than `Waiting` clears it.
    pub fn check(&mut self, now: Instant, callbacks: u64) -> Verdict {
        let Some((since, at)) = self.suspect else { return Verdict::Healthy };
        if callbacks >= at + ALIVE_CALLBACKS {
            self.suspect = None;
            Verdict::Healthy
        } else if now.saturating_duration_since(since) >= STALL {
            self.suspect = None;
            Verdict::Stalled
        } else {
            Verdict::Waiting
        }
    }

    /// Forget any pending error (a new stream).
    pub fn reset(&mut self) {
        self.suspect = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_the_stream_survives_is_forgotten_and_never_fails_it() {
        // Regression: a transient backend error while the sound kept playing failed the output and posted "unplugged" every few seconds.
        let t0 = Instant::now();
        let mut w = StreamWatch::default();
        assert_eq!(w.check(t0, 10), Verdict::Healthy);
        w.error(t0, 100);
        assert_eq!(w.check(t0 + Duration::from_millis(10), 101), Verdict::Waiting);
        assert_eq!(w.check(t0 + Duration::from_millis(20), 102), Verdict::Healthy);
        assert!(!w.suspect());
        // Long after, still calling: nothing pending, nothing failed.
        assert_eq!(w.check(t0 + STALL * 4, 900), Verdict::Healthy);
    }

    #[test]
    fn a_stream_that_stops_calling_after_an_error_is_failed_once() {
        let t0 = Instant::now();
        let mut w = StreamWatch::default();
        w.error(t0, 50);
        // A second error keeps the first time, so repeated errors cannot postpone the verdict.
        w.error(t0 + STALL / 2, 51);
        assert_eq!(w.check(t0 + STALL / 2, 51), Verdict::Waiting);
        assert_eq!(w.check(t0 + STALL, 51), Verdict::Stalled);
        assert_eq!(w.check(t0 + STALL * 2, 51), Verdict::Healthy, "the verdict is given once");
    }

    #[test]
    fn reset_forgets_the_pending_error() {
        let t0 = Instant::now();
        let mut w = StreamWatch::default();
        w.error(t0, 0);
        w.reset();
        assert_eq!(w.check(t0 + STALL * 2, 0), Verdict::Healthy);
    }
}
