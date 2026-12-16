//! Choosing the sound output: an optional capability of a host whose system lets one app play on a device of its own choice.
//!
//! The host owns the choice: it keeps it across runs and while the device is unplugged, plays on the system's default meanwhile, and goes
//! back to the chosen device when it returns. The app only shows the list and passes the person's choice on.
use crate::HostError;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

/// A sound output that is there now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutputDevice {
    /// The host's id: stable across a replug and a restart, opaque (compare it whole, never take it apart).
    pub id: String,
    /// The name to show.
    pub name: String,
    /// The system's own choice.
    pub is_default: bool,
    /// The app's sound goes here now (false for all while nothing is open).
    pub in_use: bool,
}

/// The sound outputs of the host, and which one the app plays on.
pub trait OutputDevices {
    /// The outputs there are now, in the system's order. An error means the host cannot say (and the app offers no choice).
    fn list(&mut self) -> Result<Vec<OutputDevice>, HostError>;
    /// The id of the app's choice (`None`: it follows the system's default), also while that device is unplugged.
    fn chosen(&mut self) -> Option<String>;
    /// Play on the device with this id from now on (`None`: follow the system's default). What is playing moves to it.
    fn choose(&mut self, id: Option<&str>) -> Result<(), HostError>;
    /// True once after devices came or went: [`list`](Self::list) is worth reading again. Cheap; called every tick.
    fn take_changed(&mut self) -> bool;
}

/// A scripted [`OutputDevices`] for tests: the test plugs and unplugs, the requests are recorded.
#[derive(Debug, Default)]
pub struct ScriptedOutputs {
    /// What is plugged in. The first one is the system's default.
    pub devices: Vec<(String, String)>,
    /// The choice kept.
    pub chosen: Option<String>,
    /// An error `choose` returns instead of doing it.
    pub choose_error: Option<String>,
    /// The choices received.
    pub calls: Vec<Option<String>>,
    changed: bool,
}

impl ScriptedOutputs {
    /// With these `(id, name)` devices plugged in.
    pub fn with(devices: &[(&str, &str)]) -> Self {
        Self {
            devices: devices.iter().map(|(i, n)| (i.to_string(), n.to_string())).collect(),
            ..Self::default()
        }
    }

    /// Plug a device in.
    pub fn plug(&mut self, id: &str, name: &str) {
        self.devices.push((id.to_string(), name.to_string()));
        self.changed = true;
    }

    /// Pull a device out.
    pub fn unplug(&mut self, id: &str) {
        self.devices.retain(|d| d.0 != id);
        self.changed = true;
    }

    /// The device the sound goes to: the choice while it is there, else the default.
    pub fn playing_on(&self) -> Option<&str> {
        let there = |id: &String| self.devices.iter().find(|d| d.0 == *id);
        self.chosen.as_ref().and_then(there).or(self.devices.first()).map(|d| d.0.as_str())
    }
}

impl OutputDevices for ScriptedOutputs {
    fn list(&mut self) -> Result<Vec<OutputDevice>, HostError> {
        let on = self.playing_on().map(ToString::to_string);
        Ok(self
            .devices
            .iter()
            .enumerate()
            .map(|(i, (id, name))| OutputDevice {
                id: id.clone(),
                name: name.clone(),
                is_default: i == 0,
                in_use: on.as_ref() == Some(id),
            })
            .collect())
    }
    fn chosen(&mut self) -> Option<String> {
        self.chosen.clone()
    }
    fn choose(&mut self, id: Option<&str>) -> Result<(), HostError> {
        let id = id.map(ToString::to_string);
        self.calls.push(id.clone());
        if let Some(e) = &self.choose_error {
            return Err(HostError(e.clone()));
        }
        self.chosen = id;
        Ok(())
    }
    fn take_changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }
}
