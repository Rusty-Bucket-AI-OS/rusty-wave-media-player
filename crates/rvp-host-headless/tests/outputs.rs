//! The "Audio output" page of Settings on a made-up machine: which hosts have it, what it says, and what is remembered.
use rvp_app::{APP_SETTINGS_KEY, App};
use rvp_host::{HostClock, InputEvent, Key, Modifiers, ScriptedOutputs};
use rvp_host_headless::{DefaultCodecs, UiHost};
use rvp_ui::actions::Action;
use rvp_ui::{DialogSpec, UiConfig};
use std::rc::Rc;

struct Rig {
    host: UiHost,
    app: App,
}

fn new_app() -> App {
    App::new(Rc::new(DefaultCodecs::default()), UiConfig { reduce_motion: true })
}

impl Rig {
    fn new(outputs: Option<ScriptedOutputs>) -> Rig {
        let mut r = Rig { host: UiHost::new(), app: new_app() };
        r.host.outputs = outputs;
        r.run();
        r
    }

    fn run(&mut self) {
        let clock = self.host.virtual_clock();
        for _ in 0..6 {
            self.app.tick(&mut self.host);
            clock.advance(16_000);
        }
    }

    fn act(&mut self, a: Action) {
        let now = self.host.virtual_clock().now_us();
        self.app.apply(&mut self.host, a, now);
        self.run();
    }

    fn outputs(&mut self) -> &mut ScriptedOutputs {
        self.host.outputs.as_mut().unwrap()
    }

    fn dialog(&self) -> DialogSpec {
        self.app.model().dialog.clone().expect("a dialog")
    }

    fn button(&self) -> Option<String> {
        self.dialog().buttons.iter().map(|b| b.label.clone()).find(|l| l.starts_with("Audio output"))
    }

    fn open_page(&mut self) {
        self.act(Action::ShowSettings);
        let i = self.dialog().buttons.iter().position(|b| b.label.starts_with("Audio output")).unwrap();
        self.act(Action::DialogButton(i as u8));
        assert_eq!(self.dialog().title, "Audio output");
    }
}

fn two() -> Option<ScriptedOutputs> {
    Some(ScriptedOutputs::with(&[("a", "Speakers"), ("b", "Headphones")]))
}

#[test]
fn only_a_host_that_can_choose_has_the_page() {
    let mut r = Rig::new(None);
    r.act(Action::ShowSettings);
    assert_eq!(r.button(), None);
    let mut r = Rig::new(two());
    r.act(Action::ShowSettings);
    assert_eq!(r.button().as_deref(), Some("Audio output: system default"));
}

#[test]
fn the_name_of_an_unplugged_choice_is_known_after_a_restart() {
    let mut r = Rig::new(two());
    r.open_page();
    r.act(Action::DialogToggle(2));
    assert_eq!(r.outputs().calls, [Some("b".to_string())]);
    // Pressing the row that is on asks for nothing.
    r.act(Action::DialogToggle(2));
    assert_eq!(r.outputs().calls.len(), 1);
    r.outputs().unplug("b");
    r.app = new_app();
    r.run();
    r.act(Action::ShowSettings);
    assert_eq!(r.button().as_deref(), Some("Audio output: Headphones (unplugged)"));
    // A choice this copy of the settings never saw has no name to show.
    r.host.storage.0.remove(APP_SETTINGS_KEY);
    r.app = new_app();
    r.run();
    r.act(Action::ShowSettings);
    assert_eq!(r.button().as_deref(), Some("Audio output: The chosen device (unplugged)"));
}

#[test]
fn with_nothing_plugged_in_the_page_says_so() {
    let mut r = Rig::new(Some(ScriptedOutputs::with(&[])));
    r.open_page();
    let d = r.dialog();
    assert!(d.body.iter().any(|b| b == "No output device is plugged in."), "{:?}", d.body);
    assert_eq!(d.toggles.len(), 1);
    assert!(d.toggles[0].on && d.toggles[0].label == "System default");
}

#[test]
fn a_refused_choice_is_explained_and_escape_goes_back_to_settings() {
    let mut r = Rig::new(two());
    r.outputs().choose_error = Some("it is busy".into());
    r.open_page();
    r.act(Action::DialogToggle(2));
    assert!(
        r.dialog().body.iter().any(|b| b == "Couldn't switch to Headphones: it is busy."),
        "{:?}",
        r.dialog().body
    );
    assert!(r.dialog().toggles[0].on);
    r.host.input.0.push_back(InputEvent::KeyDown {
        key: Key::Escape,
        mods: Modifiers::default(),
        repeat: false,
    });
    r.run();
    assert_eq!(r.dialog().title, "Settings");
}
