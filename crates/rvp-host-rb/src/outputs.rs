//! The sound outputs of App API v0.19 (`device_list`, `device_choose`, `device_chosen`, `DEVICES_CHANGED`). The OS keeps the choice and
//! moves the open stream by itself, so there is nothing to do for the audio sink.
use crate::{api, library::unescape};
use bucket_v0_sys::{self as sys, device_kind, err};
use rvp_host::{HostError, OutputDevice, OutputDevices};

/// The App API revision that brought the device calls.
const SINCE_MINOR: i32 = 19;

/// [`OutputDevices`] over the App API.
#[derive(Debug, Default)]
pub struct RbOutputs {
    changed: bool,
}

impl RbOutputs {
    /// True when this OS has the device calls.
    pub fn supported() -> bool {
        // SAFETY: no arguments.
        unsafe { sys::api_version() >= SINCE_MINOR }
    }

    /// A `DEVICES_CHANGED` event arrived.
    pub fn on_changed(&mut self, kind: u32) {
        self.changed |= kind == device_kind::OUTPUT as u32;
    }
}

/// The text of `device_list`: one `id TAB name TAB flags` line each; a short line is skipped, an unknown flag ignored.
pub fn parse_devices(text: &str) -> Vec<OutputDevice> {
    text.lines()
        .filter_map(|line| {
            let mut f = line.split('\t');
            let (id, name, flags) = (f.next()?, f.next()?, f.next()?);
            let has = |w: &str| flags.split(',').any(|x| x == w);
            Some(OutputDevice {
                id: unescape(id),
                name: unescape(name),
                is_default: has("default"),
                in_use: has("in_use"),
            })
        })
        .collect()
}

impl OutputDevices for RbOutputs {
    fn list(&mut self) -> Result<Vec<OutputDevice>, HostError> {
        // SAFETY: `text_call` passes a buffer of the size it announces.
        api::text_call(|p, cap| unsafe { sys::device_list(device_kind::OUTPUT, p, cap) })
            .map(|t| parse_devices(&t))
            .map_err(|e| HostError(api::code_name(e).into()))
    }

    fn chosen(&mut self) -> Option<String> {
        // SAFETY: as above.
        api::text_call(|p, cap| unsafe { sys::device_chosen(device_kind::OUTPUT, p, cap) })
            .ok()
            .filter(|id| !id.is_empty())
    }

    fn choose(&mut self, id: Option<&str>) -> Result<(), HostError> {
        let id = id.unwrap_or("");
        // SAFETY: the range is the string's.
        let r = unsafe { sys::device_choose(device_kind::OUTPUT, id.as_ptr(), api::len32(id.len())) };
        api::trace(&format!("output.choose id={id:?} result={r}"));
        match r {
            0.. => Ok(()),
            err::NOT_FOUND => Err(HostError("it is not plugged in any more".into())),
            e => Err(HostError(api::code_name(e).into())),
        }
    }

    fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listing_is_read_line_by_line() {
        let d =
            parse_devices("hda\tSpeakers\tdefault,in_use\nusb:1:2\tA\\tB\tchosen,new_word\nshort\tline\n");
        assert_eq!(d.len(), 2);
        assert_eq!(
            d[0],
            OutputDevice { id: "hda".into(), name: "Speakers".into(), is_default: true, in_use: true }
        );
        assert_eq!((d[1].name.as_str(), d[1].is_default, d[1].in_use), ("A\tB", false, false));
        assert!(parse_devices("").is_empty());
    }
}
