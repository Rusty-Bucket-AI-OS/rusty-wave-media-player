//! Choosing the sound output over App API v0.19: the list, the choice, and a device that is unplugged and comes back while it plays.
mod common;
use common::Harness;
use rvp_ui::DialogSpec;
use rvp_ui::actions::Action;

fn act(h: &mut Harness, a: Action) {
    let now = h.now();
    let p = &mut h.player;
    p.app.apply(&mut p.host, a, now);
    h.run_ms(60);
}

fn dialog(h: &Harness) -> DialogSpec {
    h.player.app.model().dialog.clone().expect("a dialog")
}

fn output_button(h: &Harness) -> Option<(u8, String)> {
    let d = dialog(h);
    let i = d.buttons.iter().position(|b| b.label.starts_with("Audio output"))?;
    Some((i as u8, d.buttons[i].label.clone()))
}

/// The rows of the page, the one that is on marked with `*`.
fn rows(h: &Harness) -> Vec<String> {
    dialog(h).toggles.iter().map(|t| format!("{}{}", if t.on { "*" } else { "" }, t.label)).collect()
}

fn open_page(h: &mut Harness) {
    act(h, Action::ShowSettings);
    let (i, _) = output_button(h).expect("the Audio output button");
    act(h, Action::DialogButton(i));
}

#[test]
fn a_device_is_chosen_unplugged_and_plugged_in_again_while_it_plays() {
    let mut h = Harness::with(|s| s.plug_output("usb:1:2", "USB DAC"));
    h.play_tone(20.0);
    open_page(&mut h);
    assert_eq!(rows(&h), ["*System default (Speakers)", "Speakers", "USB DAC"]);

    act(&mut h, Action::DialogToggle(2));
    assert_eq!(rows(&h), ["System default (Speakers)", "Speakers", "*USB DAC"]);
    assert_eq!(h.mock.with(|s| s.output_in_use().map(str::to_string)).as_deref(), Some("usb:1:2"));

    // Unplugged: still the choice and marked so, the sound goes on on the default.
    h.mock.with(|s| s.unplug_output("usb:1:2"));
    h.run_ms(100);
    assert_eq!(rows(&h), ["System default (Speakers)", "Speakers", "*USB DAC (unplugged)"]);
    let body = dialog(&h).body.join("\n");
    assert!(
        body.contains("USB DAC is unplugged. Playing on the system default (Speakers) until it is back."),
        "{body}"
    );
    let (chosen, used, closed) = h
        .mock
        .with(|s| (s.output_chosen.clone(), s.output_in_use().map(str::to_string), s.audio_closed.len()));
    assert_eq!((chosen.as_str(), used.as_deref(), closed), ("usb:1:2", Some("hda"), 0));
    // Pressing the unplugged row changes nothing.
    act(&mut h, Action::DialogToggle(2));
    assert_eq!(h.mock.with(|s| s.output_chosen.clone()), "usb:1:2");

    // Back again.
    h.mock.with(|s| s.plug_output("usb:1:2", "USB DAC"));
    h.run_ms(100);
    assert_eq!(rows(&h), ["System default (Speakers)", "Speakers", "*USB DAC"]);
    assert_eq!(h.mock.with(|s| s.output_in_use().map(str::to_string)).as_deref(), Some("usb:1:2"));

    // And back to the default.
    act(&mut h, Action::DialogToggle(0));
    assert_eq!(h.mock.with(|s| s.output_chosen.clone()), "");
    assert_eq!(rows(&h)[0], "*System default (Speakers)");
}

#[test]
fn a_device_gone_at_the_moment_of_choosing_is_said_so() {
    let mut h = Harness::with(|s| s.plug_output("usb:1:2", "USB DAC"));
    open_page(&mut h);
    // Gone without the event having arrived.
    h.mock.with(|s| s.outputs.retain(|d| d.0 != "usb:1:2"));
    act(&mut h, Action::DialogToggle(2));
    let body = dialog(&h).body.join("\n");
    assert!(body.contains("Couldn't switch to USB DAC: it is not plugged in any more."), "{body}");
    assert_eq!(rows(&h), ["*System default (Speakers)", "Speakers"]);
}

#[test]
fn an_older_system_offers_no_choice() {
    let mut h = Harness::with(|s| s.api_version = 18);
    act(&mut h, Action::ShowSettings);
    assert_eq!(output_button(&h), None);
    // A host that has the revision but not the call neither.
    let mut h = Harness::with(|s| {
        s.unsupported.insert("device_list");
    });
    act(&mut h, Action::ShowSettings);
    assert_eq!(output_button(&h), None);
}
