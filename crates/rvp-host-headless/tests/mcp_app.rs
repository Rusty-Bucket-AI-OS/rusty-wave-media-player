//! The MCP tools on the real app, in virtual time with the generated library: each does what it says, every answer fits the tool's own
//! output schema, and what is refused changes nothing.
use rvp_app::App;
use rvp_host::{FileEntry, RecordingNowPlaying, ScriptedLibrary, ScriptedOutputs};
use rvp_host_headless::{DefaultCodecs, UiHost, walk_listing};
use rvp_mcp::control::{ControlError, Reply, Request};
use rvp_mcp::{Player, call_tool, schema, tools};
use rvp_ui::UiConfig;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Once;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn music() -> Option<PathBuf> {
    if std::env::var_os("RVP_SKIP_FIXTURES").is_some() {
        return None;
    }
    let dir =
        std::env::var_os("RVP_FIXTURES").map(PathBuf::from).unwrap_or_else(|| root().join("target/fixtures"));
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let st = Command::new("bash")
            .arg(root().join("tools/gen-fixtures.sh"))
            .arg(&dir)
            .env("RVP_FIXTURE_SET", "library")
            .status()
            .expect("run tools/gen-fixtures.sh");
        assert!(
            st.success(),
            "fixture generation failed (ffmpeg and python3 needed; RVP_SKIP_FIXTURES=1 skips)"
        );
    });
    Some(dir.join("library/music"))
}

struct Rig {
    host: UiHost,
    app: App,
}

impl Player for Rig {
    fn control(&mut self, request: Request) -> Result<Reply, ControlError> {
        self.app.control(&mut self.host, request)
    }
}

impl Rig {
    /// The app with the generated library scanned; `None` when fixtures are skipped.
    fn new() -> Option<Rig> {
        let listing = walk_listing("music", "music", &music()?);
        let mut host = UiHost::new();
        host.library = Some(ScriptedLibrary::default());
        host.now_playing = Some(RecordingNowPlaying::default());
        host.outputs = Some(ScriptedOutputs::with(&[("a", "Speakers"), ("b", "Headphones")]));
        let app = App::new(Rc::new(DefaultCodecs::default()), UiConfig { reduce_motion: true });
        let mut r = Rig { host, app };
        r.scan(listing);
        Some(r)
    }

    fn scan(&mut self, listing: rvp_host::Listing) {
        self.host.library.as_mut().unwrap().listings.push_back(listing);
        self.run(2);
        for _ in 0..4000 {
            self.run(1);
            if self.app.scan_status().is_none() {
                return;
            }
        }
        panic!("the scan did not finish");
    }

    fn run(&mut self, ticks: usize) {
        for _ in 0..ticks {
            self.app.tick(&mut self.host);
            self.host.virtual_clock().advance(16_000);
        }
    }

    /// A call that works; its answer fits the schema.
    fn ok(&mut self, tool: &str, args: Value) -> Value {
        let v = call_tool(self, tool, &args).unwrap().unwrap_or_else(|e| panic!("{tool} {args}: {e}"));
        let t = tools().into_iter().find(|t| t.name == tool).unwrap();
        schema::check(&t.output, &v).unwrap_or_else(|e| panic!("{tool} {args}: {e} in {v}"));
        v
    }

    /// A call that is refused; the reason.
    fn no(&mut self, tool: &str, args: Value) -> String {
        call_tool(self, tool, &args).unwrap().expect_err(tool)
    }

    fn find(&mut self, kind: &str, query: &str) -> Vec<Value> {
        let v = self.ok("search_library", json!({"kind": kind, "query": query, "limit": 200}));
        v["items"].as_array().unwrap().clone()
    }

    fn first(&mut self, kind: &str, query: &str) -> String {
        self.find(kind, query)[0]["item_id"].as_str().unwrap().to_string()
    }

    /// The titles in the queue.
    fn queue(&mut self) -> Vec<String> {
        let v = self.ok("get_queue", json!({"limit": 200}));
        v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["item"]["title"].as_str().unwrap().to_string())
            .collect()
    }
}

#[test]
fn search_pages_and_describes_what_it_finds() {
    let Some(mut r) = Rig::new() else { return };
    let album = &r.find("album", "polar nights")[0].clone();
    assert_eq!((&album["title"], &album["artist"]), (&json!("Polar Nights"), &json!("Aurora Vale")));
    assert_eq!(album["is_available"], true);
    let artist = &r.find("artist", "aurora")[0].clone();
    assert_eq!((&artist["title"], &artist["kind"]), (&json!("Aurora Vale"), &json!("artist")));
    let all = r.find("track", "aurora");
    assert!(all.len() > 4);
    let v = r.ok("search_library", json!({"kind": "track", "query": "aurora", "offset": 1, "limit": 2}));
    assert_eq!(v["total"], all.len());
    assert_eq!(v["items"], json!(all[1..3]));
    let v = r.ok("search_library", json!({"kind": "track", "query": "aurora", "offset": 9999}));
    assert_eq!((&v["items"], &v["total"]), (&json!([]), &json!(all.len())));
    assert!(r.find("video", "aurora").is_empty());
}

#[test]
fn playing_an_album_and_driving_it() {
    let Some(mut r) = Rig::new() else { return };
    assert_eq!(r.ok("get_now_playing", json!({}))["state"], "stopped");
    assert_eq!(r.no("control_playback", json!({"action": "play"})), "unavailable: the queue is empty");
    assert_eq!(r.no("control_playback", json!({"action": "pause"})), "unavailable: nothing is loaded");
    assert!(r.no("seek_playback", json!({"position_s": 1})).starts_with("unavailable"));

    let album = r.first("album", "polar nights");
    let n = r.ok("play_items", json!({"item_ids": [album]}));
    assert_eq!(n["item"]["album"], "Polar Nights");
    r.run(20);
    let n = r.ok("get_now_playing", json!({}));
    assert_eq!(n["state"], "playing");
    let first = n["item"]["title"].clone();
    let queue = r.queue();
    assert_eq!(json!(queue[0]), first);

    let n = r.ok("control_playback", json!({"action": "next"}));
    assert_eq!(n["item"]["title"], queue[1]);
    r.run(20);
    assert_eq!(r.ok("control_playback", json!({"action": "previous"}))["item"]["title"], first);
    r.run(20);
    r.ok("control_playback", json!({"action": "pause"}));
    r.run(2);
    assert_eq!(
        r.ok("control_playback", json!({"action": "pause"}))["state"],
        "paused",
        "pausing twice stays paused"
    );
    // The answer says where it is going; the songs here are 0.4 s long.
    assert_eq!(r.ok("seek_playback", json!({"position_s": 0.1}))["position_s"], 0.1);
    let n = r.ok("seek_playback", json!({"position_s": 1000}));
    assert!(n["position_s"].as_f64() < n["duration_s"].as_f64(), "past the end is the end: {n}");
    assert_eq!(r.ok("set_volume", json!({"level": 0.4}))["volume"], 0.4);
    let n = r.ok("set_play_mode", json!({"shuffle": true, "repeat": "all"}));
    assert_eq!((&n["shuffle"], &n["repeat"]), (&json!(true), &json!("all")));
    let n = r.ok("set_play_mode", json!({"shuffle": false}));
    assert_eq!((&n["shuffle"], &n["repeat"]), (&json!(false), &json!("all")), "what is not named stays");
    r.ok("set_play_mode", json!({"repeat": "off"}));
    while r.queue().len() > 1 {
        r.ok("control_playback", json!({"action": "next"}));
    }
    assert_eq!(
        r.no("control_playback", json!({"action": "next"})),
        "unavailable: this is the end of the queue"
    );
}

#[test]
fn filling_the_queue_starts_nothing_and_entries_keep_their_ids() {
    let Some(mut r) = Rig::new() else { return };
    let songs = r.find("track", "polar nights");
    let id = |n: usize| songs[n]["item_id"].clone();
    let title = |n: usize| songs[n]["title"].as_str().unwrap().to_string();
    let v = r.ok("add_to_queue", json!({"item_ids": [id(0), id(1), id(0)]}));
    assert_eq!(v["total"], 3);
    let entries = v["entry_ids"].as_array().unwrap().clone();
    assert!(entries[0] != entries[2], "the same song twice is two entries");
    r.run(20);
    assert_eq!(r.ok("get_now_playing", json!({}))["state"], "stopped", "filling the queue plays nothing");

    r.ok("control_playback", json!({"action": "play"}));
    r.run(20);
    assert_eq!(r.ok("get_now_playing", json!({}))["entry_id"], entries[0]);
    r.ok("add_to_queue", json!({"item_ids": [id(2), id(3)], "position": "next"}));
    assert_eq!(r.queue(), [title(0), title(2), title(3), title(1), title(0)]);
    let v = r.ok("remove_from_queue", json!({"entry_ids": [entries[2], entries[2]]}));
    assert_eq!((&v["removed"], &v["total"]), (&json!(1), &json!(4)));
    // The current entry goes, and with it the next one: play goes on behind them.
    let v = r.ok("get_queue", json!({}));
    let two = json!([v["entries"][0]["entry_id"], v["entries"][1]["entry_id"]]);
    r.ok("remove_from_queue", json!({"entry_ids": two}));
    r.run(20);
    assert_eq!(r.queue(), [title(3), title(1)]);
    let n = r.ok("get_now_playing", json!({}));
    assert_eq!((&n["item"]["title"], &n["state"]), (&json!(title(3)), &json!("playing")));

    assert_eq!(r.ok("clear_queue", json!({}))["total"], 0);
    r.run(4);
    let n = r.ok("get_now_playing", json!({}));
    assert_eq!((&n["state"], &n["entry_id"]), (&json!("playing"), &Value::Null), "what is playing plays on");
    assert_eq!(n["item"]["title"], title(3));
}

#[test]
fn a_refused_call_changes_nothing() {
    let Some(mut r) = Rig::new() else { return };
    let song = r.first("track", "polar nights");
    r.ok("add_to_queue", json!({"item_ids": [song]}));
    let before = r.ok("get_queue", json!({}));
    for (tool, args) in [
        ("add_to_queue", json!({"item_ids": [song, "t999999"]})),
        ("play_items", json!({"item_ids": [song, "a999999"]})),
        ("play_items", json!({"item_ids": [song], "start_index": 1})),
        ("remove_from_queue", json!({"entry_ids": [before["entries"][0]["entry_id"], "q999999"]})),
        ("create_playlist", json!({"name": "Mix", "item_ids": ["v999999"]})),
        ("add_to_playlist", json!({"playlist_id": "p999", "item_ids": [song]})),
        ("get_playlist", json!({"playlist_id": "p999"})),
        ("choose_output", json!({"output_id": "nope"})),
        // 11 times every track of the library's busiest artists is more than one call may add.
        ("add_to_queue", json!({"item_ids": vec![r.first("artist", "aurora"); 100]})),
    ] {
        let why = r.no(tool, args.clone());
        assert!(why.starts_with("not found: ") || why.starts_with("invalid: "), "{tool} {args}: {why}");
    }
    assert_eq!(r.ok("get_queue", json!({})), before);
    assert_eq!(r.ok("list_playlists", json!({}))["total"], 0);
    assert!(r.host.outputs.as_ref().unwrap().calls.is_empty());
}

#[test]
fn play_items_starts_at_the_item_asked_for() {
    let Some(mut r) = Rig::new() else { return };
    let (album, song) = (r.first("album", "polar nights"), r.first("track", "feedback loop"));
    // Counted in items, not in the tracks the album stands for.
    let n = r.ok("play_items", json!({"item_ids": [album, song], "start_index": 1}));
    assert_eq!(n["item"]["item_id"], json!(song));
    // Shuffle stays on, and the item asked for still comes first.
    r.ok("set_play_mode", json!({"shuffle": true}));
    let n = r.ok("play_items", json!({"item_ids": [album, song], "start_index": 1}));
    assert_eq!((&n["item"]["item_id"], &n["shuffle"]), (&json!(song), &json!(true)));
}

#[test]
fn playlists_are_made_filled_and_saved() {
    let Some(mut r) = Rig::new() else { return };
    let (album, song) = (r.first("album", "polar nights"), r.first("track", "feedback loop"));
    let made = r.ok("create_playlist", json!({"name": "From an agent", "item_ids": [song]}));
    assert_eq!((&made["name"], &made["item_count"]), (&json!("From an agent"), &json!(1)));
    let id = made["playlist_id"].clone();
    let n = r.ok("add_to_playlist", json!({"playlist_id": id, "item_ids": [album]}))["item_count"]
        .as_u64()
        .unwrap();
    assert!(n > 2);
    let v = r.ok("list_playlists", json!({}));
    assert_eq!((&v["playlists"][0]["playlist_id"], &v["playlists"][0]["item_count"]), (&id, &json!(n)));
    assert!(v["playlists"][0]["duration_s"].as_f64().unwrap() > 0.0);
    let v = r.ok("get_playlist", json!({"playlist_id": id, "offset": 1, "limit": 1}));
    assert_eq!((&v["total"], v["items"].as_array().unwrap().len()), (&json!(n), 1));
    assert_eq!(v["items"][0]["album"], "Polar Nights");
    // It is in storage already: a crash right after loses nothing.
    use rvp_host::{Host, Storage};
    let bytes = rvp_core::task::block_on(r.host.storage().load(rvp_library::PLAYLISTS_KEY)).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("From an agent"));
}

#[test]
fn files_outside_the_library_show_their_name_and_no_path() {
    let Some(mut r) = Rig::new() else { return };
    let dir = music().unwrap();
    let file =
        walk_listing("music", "music", &dir).files.into_iter().find(|f| f.path.ends_with(".mp3")).unwrap();
    let name = file.path.rsplit('/').next().unwrap().to_string();
    r.app.open_items(&mut r.host, &[(file.id, name.clone())], false);
    r.run(20);
    let v = r.ok("get_queue", json!({}));
    let item = &v["entries"][0]["item"];
    assert_eq!((&item["item_id"], &item["title"]), (&Value::Null, &json!(name)));
    assert!(!v.to_string().contains('/'), "{v}");
}

#[test]
fn what_is_in_a_folder_that_is_away_cannot_be_queued() {
    let Some(mut r) = Rig::new() else { return };
    let song = r.first("track", "polar nights");
    // The same library after a restart, before its folder is connected.
    r.run(50);
    let app = App::new(Rc::new(DefaultCodecs::default()), UiConfig { reduce_motion: true });
    r.app = app;
    r.run(4);
    assert_eq!(r.find("track", "polar nights")[0]["is_available"], false);
    let why = r.no("play_items", json!({"item_ids": [song]}));
    assert_eq!(why, "unavailable: 1 of 1 files are in a folder that is not connected");
    // A playlist only remembers it: that works.
    r.ok("create_playlist", json!({"name": "Later", "item_ids": [song]}));
}

#[test]
fn outputs_and_settings_are_read_and_changed() {
    let Some(mut r) = Rig::new() else { return };
    let v = r.ok("list_outputs", json!({}));
    assert_eq!((&v["chosen"], &v["outputs"][1]["name"]), (&Value::Null, &json!("Headphones")));
    let v = r.ok("choose_output", json!({"output_id": "b"}));
    assert_eq!(v["chosen"], json!({"output_id": "b", "name": "Headphones", "is_present": true}));
    r.host.outputs.as_mut().unwrap().unplug("b");
    r.run(2);
    let v = r.ok("list_outputs", json!({}));
    assert_eq!(v["chosen"], json!({"output_id": "b", "name": "Headphones", "is_present": false}));
    assert_eq!(r.ok("choose_output", json!({"output_id": null}))["chosen"], Value::Null);

    let before = r.ok("get_settings", json!({}));
    let mut want = before.clone();
    want["crossfade"] = json!(true);
    want["crossfade_secs"] = json!(7);
    assert_eq!(r.ok("change_settings", json!({"crossfade": true, "crossfade_secs": 7})), want);
    assert_eq!(r.app.audio_settings().crossfade_secs, 7);

    r.host.outputs = None;
    assert!(r.no("list_outputs", json!({})).starts_with("unavailable: "));
}

/// The tools work while the library is still being read.
#[test]
fn a_call_in_the_middle_of_a_scan_is_answered() {
    let Some(dir) = music() else { return };
    let mut r = Rig::new().unwrap();
    let mut listing = walk_listing("more", "more", &dir);
    let file: FileEntry = listing.files.iter().find(|f| f.path.ends_with(".mp3")).unwrap().clone();
    listing.files = (0..500).map(|i| FileEntry { path: format!("{i}.mp3"), ..file.clone() }).collect();
    r.host.library.as_mut().unwrap().listings.push_back(listing);
    r.run(3);
    assert!(r.app.scan_status().is_some());
    let song = r.first("track", "polar nights");
    r.ok("play_items", json!({"item_ids": [song]}));
    r.run(20);
    assert_eq!(r.ok("get_now_playing", json!({}))["state"], "playing");
}

#[test]
fn the_window_shows_that_an_agent_is_connected() {
    let mut host = UiHost::new();
    let mut app = App::new(Rc::new(DefaultCodecs::default()), UiConfig { reduce_motion: true });
    // What is drawn in the top right corner, above the header's controls.
    let mut corner = |app: &mut App| {
        app.tick(&mut host);
        let f = app.framebuffer();
        let (w, top) = (f.width as usize, 24);
        (0..top).flat_map(|y| f.pixels[(y * w + w - 160) * 4..(y * w + w) * 4].to_vec()).collect::<Vec<u8>>()
    };
    corner(&mut app);
    let before = corner(&mut app);
    app.set_agents(false);
    assert!(corner(&mut app) == before, "listening alone shows nothing");
    app.set_agents(true);
    assert!(corner(&mut app) != before, "connected: the sign is there");
    app.set_agents(false);
    assert!(corner(&mut app) == before, "gone with the agent");
}
