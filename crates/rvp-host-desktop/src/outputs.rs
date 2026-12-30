//! Choosing the sound output on Linux (Settings, "Audio output"): the sound server's devices, the kept choice, and where the sound goes.
//!
//! The devices are read from the PulseAudio interface (PipeWire offers it too) by a thread of its own, because the server may take its time;
//! everyone else reads what it saw last. Without a choice the sound stays on ALSA's default device as before. While the chosen device is
//! away the sound goes to that default, and back when the device returns: [`crate::audio`] follows [`Route::target`].
use crate::storage::FileStorage;
use cpal::traits::{DeviceTrait, HostTrait};
use rvp_host::{HostError, OutputDevice, OutputDevices};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How often the devices are read.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// The kept choice: a device id, or nothing for the system's default.
const KEY: &str = "desktop/audio-output";

/// A device the server has now. `D` is what opens it (tests use a plain value).
#[derive(Debug, Clone)]
pub struct Seen<D> {
    id: String,
    name: String,
    is_default: bool,
    device: D,
}

/// The devices, the choice, and where the sound is.
#[derive(Debug)]
pub struct Route<D> {
    /// `None` while the server cannot be asked.
    seen: Option<Vec<Seen<D>>>,
    chosen: Option<String>,
    changed: bool,
    /// The open stream: `Some(None)` on the default, `Some(Some(id))` on the chosen device.
    on: Option<Option<String>>,
}

/// The route as the window's thread, the audio sink and the reading thread share it.
pub type SharedRoute = Arc<Mutex<Route<cpal::Device>>>;

/// The lock; what a thread that died left is still whole.
pub fn lock<D>(r: &Mutex<Route<D>>) -> MutexGuard<'_, Route<D>> {
    r.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<D: Clone> Route<D> {
    fn new(chosen: Option<String>) -> Self {
        Self { seen: None, chosen, changed: false, on: None }
    }

    /// The chosen device if it is there; `None` means the system's default.
    pub fn target(&self) -> Option<(String, D)> {
        let id = self.chosen.as_ref()?;
        let d = self.seen.as_ref()?.iter().find(|d| d.id == *id)?;
        Some((d.id.clone(), d.device.clone()))
    }

    /// The sound goes here now (`None`: nothing is open).
    pub fn set_on(&mut self, on: Option<Option<String>>) {
        self.on = on;
    }

    /// Take what the server has now.
    fn saw(&mut self, seen: Option<Vec<Seen<D>>>) {
        let face = |s: &Option<Vec<Seen<D>>>| {
            s.as_ref()
                .map(|v| v.iter().map(|d| (d.id.clone(), d.name.clone(), d.is_default)).collect::<Vec<_>>())
        };
        self.changed |= face(&self.seen) != face(&seen);
        // Also when it looks the same: a device that was replugged is opened by its new handle.
        self.seen = seen;
    }

    fn list(&self) -> Option<Vec<OutputDevice>> {
        Some(
            self.seen
                .as_ref()?
                .iter()
                .map(|d| OutputDevice {
                    id: d.id.clone(),
                    name: d.name.clone(),
                    is_default: d.is_default,
                    in_use: match &self.on {
                        Some(Some(id)) => *id == d.id,
                        Some(None) => d.is_default,
                        None => false,
                    },
                })
                .collect(),
        )
    }
}

/// The desktop's [`OutputDevices`].
pub struct DesktopOutputs {
    route: SharedRoute,
    storage: FileStorage,
}

impl DesktopOutputs {
    /// Read the kept choice from `storage` and start watching the devices, until this is dropped.
    pub fn start(storage: FileStorage) -> Self {
        let route = Arc::new(Mutex::new(Route::new(load(&storage))));
        let watched = Arc::downgrade(&route);
        let spawned = std::thread::Builder::new().name("outputs".into()).spawn(move || {
            let mut server = None;
            loop {
                let seen = read_devices(&mut server);
                let Some(route) = watched.upgrade() else { return };
                lock(&route).saw(seen);
                drop(route);
                std::thread::sleep(LOOK_EVERY);
            }
        });
        if let Err(e) = spawned {
            eprintln!("rusty-wave: the sound outputs cannot be listed: {e}");
        }
        Self { route, storage }
    }

    /// For the audio sink.
    pub fn route(&self) -> SharedRoute {
        self.route.clone()
    }
}

fn load(storage: &FileStorage) -> Option<String> {
    String::from_utf8(storage.get(KEY)?).ok().filter(|id| !id.is_empty())
}

fn save(storage: &FileStorage, id: Option<&str>) {
    storage.put(KEY, id.unwrap_or_default().as_bytes());
}

/// The server's outputs, connecting first when needed; `None` when it does not answer (the next look connects again).
fn read_devices(server: &mut Option<cpal::Host>) -> Option<Vec<Seen<cpal::Device>>> {
    if server.is_none() {
        // Under the app's name: the volume mixer shows it, and the server remembers the volume by it.
        *server = cpal::platform::PulseAudioHost::with_client_name(crate::APP_NAME).ok().map(Into::into);
    }
    let host = server.as_ref()?;
    let Ok(devices) = host.output_devices() else {
        *server = None;
        return None;
    };
    let default = host.default_output_device().and_then(|d| d.id().ok());
    Some(
        devices
            .filter_map(|device| {
                let id = device.id().ok()?;
                let name = device.description().ok()?.name().to_string();
                Some(Seen { is_default: default.as_ref() == Some(&id), id: id.to_string(), name, device })
            })
            .collect(),
    )
}

impl OutputDevices for DesktopOutputs {
    fn list(&mut self) -> Result<Vec<OutputDevice>, HostError> {
        lock(&self.route).list().ok_or_else(|| HostError("the sound server does not answer".into()))
    }

    fn chosen(&mut self) -> Option<String> {
        lock(&self.route).chosen.clone()
    }

    fn choose(&mut self, id: Option<&str>) -> Result<(), HostError> {
        save(&self.storage, id);
        lock(&self.route).chosen = id.map(str::to_string);
        Ok(())
    }

    fn take_changed(&mut self) -> bool {
        std::mem::take(&mut lock(&self.route).changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(ids: &[(&str, u32)]) -> Option<Vec<Seen<u32>>> {
        let one = |(i, (id, device)): (usize, &(&str, u32))| Seen {
            id: id.to_string(),
            name: id.to_uppercase(),
            is_default: i == 0,
            device: *device,
        };
        Some(ids.iter().enumerate().map(one).collect())
    }

    #[test]
    fn the_sound_goes_to_the_choice_while_it_is_there_and_else_to_the_default() {
        let mut r = Route::new(None);
        r.saw(seen(&[("speakers", 1), ("bt", 2)]));
        assert_eq!(r.target(), None, "no choice: the default");
        r.chosen = Some("bt".into());
        assert_eq!(r.target(), Some(("bt".into(), 2)));
        r.saw(seen(&[("speakers", 1)]));
        assert_eq!(r.target(), None, "unplugged");
        r.saw(None);
        assert_eq!(r.target(), None, "no server");
        // Back, under a new handle: the choice was kept.
        r.saw(seen(&[("speakers", 1), ("bt", 7)]));
        assert_eq!(r.target(), Some(("bt".into(), 7)));
    }

    #[test]
    fn a_change_is_reported_for_what_a_person_sees_only() {
        let mut r = Route::new(None);
        assert!(r.list().is_none(), "nothing read yet: no choice to offer");
        r.saw(seen(&[("a", 1), ("b", 2)]));
        assert!(std::mem::take(&mut r.changed));
        r.saw(seen(&[("a", 8), ("b", 9)]));
        assert!(!r.changed, "new handles only");
        r.saw(seen(&[("b", 2), ("a", 1)]));
        assert!(std::mem::take(&mut r.changed), "another default");
        r.saw(None);
        assert!(r.changed);
    }

    #[test]
    fn the_device_in_use_is_the_open_one() {
        let mut r = Route::new(Some("b".into()));
        r.saw(seen(&[("a", 1), ("b", 2)]));
        let used = |r: &Route<u32>| {
            r.list().unwrap().into_iter().filter(|d| d.in_use).map(|d| d.id).collect::<Vec<_>>()
        };
        assert!(used(&r).is_empty());
        r.set_on(Some(None));
        assert_eq!(used(&r), ["a"]);
        r.set_on(Some(Some("b".into())));
        assert_eq!(used(&r), ["b"]);
    }

    #[test]
    fn the_choice_is_kept_between_runs() {
        let dir = std::env::temp_dir().join(format!("outputs-{}", std::process::id()));
        let storage = FileStorage::new(dir.clone());
        assert_eq!(load(&storage), None);
        save(&storage, Some("pulseaudio:bt"));
        assert_eq!(load(&FileStorage::new(dir.clone())), Some("pulseaudio:bt".into()));
        save(&storage, None);
        assert_eq!(load(&storage), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
