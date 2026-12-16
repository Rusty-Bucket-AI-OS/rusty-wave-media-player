//! The "Audio output" page of Settings: which device the app plays on, where the host lets an app choose (see
//! [`rvp_host::OutputDevices`]). The system default comes first, then every device by name; a chosen device that is unplugged stays in the
//! list, marked so, while the sound plays on the default.
use super::App;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use rvp_core::Timestamp;
use rvp_host::{FrameSink, Host, OutputDevice};
use rvp_ui::{DialogSpec, DialogToggle};

/// What a row of the page stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Default,
    Device(usize),
    /// The choice, unplugged.
    Gone,
}

/// What the host last said about its outputs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Outputs {
    devices: Vec<OutputDevice>,
    chosen: Option<String>,
    /// The name of the choice, also while it is unplugged.
    chosen_name: String,
}

impl Outputs {
    fn chosen_at(&self) -> Option<usize> {
        let id = self.chosen.as_ref()?;
        self.devices.iter().position(|d| d.id == *id)
    }

    fn gone(&self) -> bool {
        self.chosen.is_some() && self.chosen_at().is_none()
    }

    fn default_name(&self) -> Option<&str> {
        self.devices.iter().find(|d| d.is_default).map(|d| d.name.as_str())
    }

    fn rows(&self) -> Vec<Row> {
        let mut v = alloc::vec![Row::Default];
        v.extend((0..self.devices.len()).map(Row::Device));
        if self.gone() {
            v.push(Row::Gone);
        }
        v
    }

    /// The label of the Settings button.
    pub(crate) fn button(&self) -> String {
        match (&self.chosen, self.gone()) {
            (None, _) => "Audio output: system default".into(),
            (Some(_), false) => format!("Audio output: {}", self.chosen_name),
            (Some(_), true) => format!("Audio output: {} (unplugged)", self.chosen_name),
        }
    }

    /// Fill in the page: the text and one switch per row, of which one is on.
    pub(crate) fn fill(&self, spec: &mut DialogSpec) {
        spec.title = "Audio output".into();
        spec.back = Some("Settings".into());
        spec.compact = true;
        spec.body.push("Where Rusty Wave plays. Other apps keep their own output.".into());
        if self.gone() {
            let on = match self.default_name() {
                Some(n) => format!("Playing on the system default ({n}) until it is back."),
                None => "There is no other output to play on.".into(),
            };
            spec.body.push(format!("{} is unplugged. {on}", self.chosen_name));
        } else if self.devices.is_empty() {
            spec.body.push("No output device is plugged in.".into());
        }
        for row in self.rows() {
            let (label, on) = match row {
                Row::Default => (
                    match self.default_name() {
                        Some(n) => format!("System default ({n})"),
                        None => "System default".into(),
                    },
                    self.chosen.is_none(),
                ),
                Row::Device(i) => (self.devices[i].name.clone(), self.chosen_at() == Some(i)),
                Row::Gone => (format!("{} (unplugged)", self.chosen_name), true),
            };
            spec.toggles.push(DialogToggle { label, desc: String::new(), on });
        }
    }
}

impl App {
    /// Read the outputs once at the start and again whenever the host says they changed.
    pub(crate) fn outputs_tick<H>(&mut self, host: &mut H)
    where
        H: Host<Video = FrameSink>,
    {
        let Some(o) = host.outputs() else { return };
        if o.take_changed() || !self.svc.outputs_read {
            self.svc.outputs_read = true;
            self.read_outputs(host);
        }
    }

    pub(crate) fn read_outputs<H>(&mut self, host: &mut H)
    where
        H: Host<Video = FrameSink>,
    {
        let Some(o) = host.outputs() else { return };
        // A host that cannot list them has no choice to offer.
        let Ok(devices) = o.list() else {
            self.svc.outputs = None;
            return;
        };
        let chosen = o.chosen();
        let mut out = Outputs { devices, chosen, chosen_name: String::new() };
        if let Some(id) = out.chosen.clone() {
            // The host only knows the id of a device that is away: its name is remembered here.
            let kept = &mut self.svc.settings;
            if let Some(i) = out.chosen_at() {
                let name = out.devices[i].name.clone();
                if kept.output_id != id || kept.output_name != name {
                    kept.output_id = id;
                    kept.output_name = name;
                    self.save_app_settings(host);
                }
                out.chosen_name = self.svc.settings.output_name.clone();
            } else if kept.output_id == id && !kept.output_name.is_empty() {
                out.chosen_name = kept.output_name.clone();
            } else {
                out.chosen_name = "The chosen device".into();
            }
        }
        self.svc.outputs = Some(out);
    }

    /// Row `n` of the page was pressed.
    pub(crate) fn choose_output<H>(&mut self, host: &mut H, n: usize, now: Timestamp)
    where
        H: Host<Video = FrameSink>,
    {
        let Some(out) = self.svc.outputs.clone() else { return };
        let (id, name) = match out.rows().get(n) {
            Some(Row::Default) => (None, "the system default".to_string()),
            Some(Row::Device(i)) => (Some(out.devices[*i].id.clone()), out.devices[*i].name.clone()),
            // The unplugged choice is already the choice.
            Some(Row::Gone) | None => return,
        };
        if id == out.chosen {
            return;
        }
        if let Some(Err(e)) = host.outputs().map(|o| o.choose(id.as_deref())) {
            self.svc.notice = Some(format!("Couldn't switch to {name}: {e}."));
        }
        self.read_outputs(host);
        self.refresh_model(now);
    }
}
