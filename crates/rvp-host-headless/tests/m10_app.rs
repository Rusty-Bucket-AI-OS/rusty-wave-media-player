//! M10 end to end on the headless host, in virtual time: the app scans a generated library through the host's directory
//! capability, plays whole albums gapless through the queue (right now-playing metadata per track), switches between the Library
//! and the Player faces, runs the visualizer view (moving with the music, still when paused), makes, saves, exports and imports
//! playlists, and comes back after a restart with its index, covers and playlists.
use rvp_app::{App, Effect};
use rvp_host::{HostClock, InputEvent, Key, Modifiers, PointerButton, RecordingNowPlaying, ScriptedLibrary};
use rvp_host_headless::{DefaultCodecs, FileSource, PlayOptions, UiHost, play_file, walk_listing};
use rvp_ui::{Action, Detail, Enqueue, LibAction, MediaState, Mode, Scope, UiConfig, View};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::Once;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixtures_dir() -> PathBuf {
    std::env::var_os("RVP_FIXTURES").map(PathBuf::from).unwrap_or_else(|| root().join("target/fixtures"))
}

fn skip() -> bool {
    std::env::var_os("RVP_SKIP_FIXTURES").is_some()
}

fn music() -> PathBuf {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        for set in ["library", "core"] {
            let st = Command::new("bash")
                .arg(root().join("tools/gen-fixtures.sh"))
                .arg(fixtures_dir())
                .env("RVP_FIXTURE_SET", set)
                .status()
                .expect("run tools/gen-fixtures.sh");
            assert!(
                st.success(),
                "fixture generation failed (ffmpeg and python3 needed; RVP_SKIP_FIXTURES=1 skips)"
            );
        }
    });
    fixtures_dir().join("library/music")
}

struct Rig {
    host: UiHost,
    app: App,
    effects: Vec<Effect>,
}

impl Rig {
    fn new() -> Self {
        let mut host = UiHost::new();
        host.library = Some(ScriptedLibrary::default());
        host.now_playing = Some(RecordingNowPlaying::default());
        Self::with(host)
    }

    fn with(host: UiHost) -> Self {
        Self::with_motion(host, true)
    }

    fn with_motion(host: UiHost, reduce_motion: bool) -> Self {
        let app = App::new(Rc::new(DefaultCodecs::default()), UiConfig { reduce_motion });
        Rig { host, app, effects: Vec::new() }
    }

    /// A rig whose app has scanned the whole library.
    fn scanned() -> Self {
        let mut r = Rig::new();
        r.add_folder();
        r
    }

    /// The same, with full motion (the visualizer on).
    fn scanned_with_motion() -> Self {
        let mut host = UiHost::new();
        host.library = Some(ScriptedLibrary::default());
        host.now_playing = Some(RecordingNowPlaying::default());
        let mut r = Rig::with_motion(host, false);
        r.add_folder();
        r
    }

    fn add_folder(&mut self) {
        let listing = walk_listing("music", "music", &music());
        self.host.library.as_mut().unwrap().listings.push_back(listing);
        for _ in 0..4000 {
            self.step();
            if self.app.library().track_count() >= 201 && self.app.scan_status().is_none() {
                break;
            }
        }
        // A few more ticks let the thumbnails finish and the index be saved.
        self.run(200);
        assert_eq!(self.app.library().track_count(), 201);
    }

    fn step(&mut self) {
        self.app.tick(&mut self.host);
        self.effects.extend(self.app.take_effects());
        self.host.virtual_clock().advance(16_000);
    }

    fn run(&mut self, ms: i64) {
        let clock = self.host.virtual_clock();
        let end = clock.now_us() + ms * 1000;
        while clock.now_us() < end {
            self.step();
        }
    }

    fn now(&self) -> i64 {
        self.host.virtual_clock().now_us()
    }

    fn act(&mut self, a: Action) {
        let now = self.now();
        self.app.apply(&mut self.host, a, now);
        self.effects.extend(self.app.take_effects());
    }

    fn key(&mut self, k: Key) {
        self.host.input.0.push_back(InputEvent::KeyDown {
            key: k,
            mods: Modifiers::default(),
            repeat: false,
        });
        self.app.pump(&mut self.host);
        self.effects.extend(self.app.take_effects());
    }

    fn album(&self, artist: &str, title: &str) -> rvp_library::Album {
        self.app
            .library()
            .albums()
            .iter()
            .find(|a| a.artist == artist && a.title == title)
            .unwrap_or_else(|| panic!("{artist} / {title}"))
            .clone()
    }

    fn metas(&mut self) -> Vec<(String, String, String)> {
        self.host
            .now_playing
            .as_ref()
            .unwrap()
            .metadata
            .iter()
            .map(|m| (m.title.clone(), m.artist.clone(), m.album.clone()))
            .collect()
    }

    fn surface_hash(&self) -> u64 {
        self.host
            .surface
            .rgba
            .iter()
            .fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
    }
}

/// The audio of one file played alone (interleaved stereo f32).
fn alone(path: &str) -> Vec<f32> {
    let r = play_file(path, &PlayOptions::default()).unwrap();
    r.audio
}

/// The longest run of exactly-zero frames in `audio` (stereo) within `radius` frames of `at`.
fn zero_run_near(audio: &[f32], at: usize, radius: usize) -> usize {
    let (lo, hi) = (at.saturating_sub(radius), (at + radius).min(audio.len() / 2));
    let (mut best, mut cur) = (0, 0);
    for f in lo..hi {
        if audio[f * 2] == 0.0 && audio[f * 2 + 1] == 0.0 {
            cur += 1;
            best = best.max(cur);
        } else {
            cur = 0;
        }
    }
    best
}

/// A big scan files something on every tick. The screen follows a few times a second, not on every file, and a tick with time left
/// goes on reading.
#[test]
fn a_big_scan_does_not_redraw_for_every_file() {
    if skip() {
        return;
    }
    const FILES: usize = 3000;
    let mut listing = walk_listing("music", "music", &music());
    let song = listing.files.iter().find(|f| f.path.ends_with(".mp3")).unwrap().clone();
    listing.files = (0..FILES)
        .map(|i| {
            let mut f = song.clone();
            f.path = format!("{:03}/{i:04}.mp3", i / 10);
            f
        })
        .collect();
    let mut r = Rig::new();
    r.run(1000);
    r.host.library.as_mut().unwrap().listings.push_back(listing);
    let (drawn, t0, mut ticks) = (r.app.frames_drawn(), r.now(), 0);
    while r.app.library().track_count() < FILES || r.app.scan_status().is_some() {
        r.step();
        ticks += 1;
        assert!(ticks < 4 * FILES, "the scan did not finish");
    }
    let (drawn, ms) = (r.app.frames_drawn() - drawn, (r.now() - t0) / 1000);
    // Four a second for the count and up to three for the regrouped views, and a few for the start and the end.
    assert!(drawn as i64 <= ms * 7 / 1000 + 5, "{drawn} frames in {ms} ms ({ticks} ticks)");
    assert!(ticks < FILES / 8, "{ticks} ticks for {FILES} files");
}

#[test]
fn the_app_scans_a_folder_it_is_handed_and_persists_it() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    assert_eq!(r.app.library().albums().len(), 20);
    assert!(r.app.scan_status().is_none());
    assert!(r.app.library().all_tracks().iter().all(|t| !t.src.is_empty()), "every file can be opened");
    assert!(r.app.library().wanted_art().is_empty(), "thumbnails are in memory");
    // The index and the covers were saved.
    assert!(r.host.storage.0.contains_key(rvp_library::INDEX_KEY));
    assert!(
        r.host.storage.0.keys().filter(|k| k.starts_with("library/art/")).count() == 14,
        "{:?}",
        r.host.storage.0.keys().collect::<Vec<_>>()
    );

    // A restart: a new app on the same storage has the library before anything is scanned, and the covers follow.
    let storage = std::mem::take(&mut r.host.storage.0);
    let mut host = UiHost::new();
    host.library = Some(ScriptedLibrary::default());
    host.storage.0 = storage;
    let mut r2 = Rig::with(host);
    r2.run(300);
    assert_eq!(r2.app.library().track_count(), 201);
    assert_eq!(r2.app.library().albums().len(), 20);
    assert!(r2.app.library().wanted_art().is_empty(), "covers loaded from storage");
    assert!(
        r2.app.library().all_tracks().iter().all(|t| t.src.is_empty()),
        "nothing can play until the folder is listed again"
    );
    // Listing the folder again makes the files reachable and reads nothing.
    r2.add_folder();
    assert_eq!(r2.app.library().all_tracks().iter().filter(|t| t.src.is_empty()).count(), 0);
}

#[test]
fn a_lossless_album_plays_gapless_with_the_right_metadata_for_every_track() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let album = r.album("Aurora Vale", "Daybreak");
    assert_eq!(album.tracks.len(), 10);
    r.host.audio.capture = Some(Vec::new());
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    assert_eq!(r.app.playlist().len(), 10);
    // Run until the queue has played out (about five seconds of virtual time) and a little more.
    for _ in 0..20 {
        r.run(500);
        if r.app.model().state == MediaState::Ended {
            break;
        }
    }
    assert_eq!(r.app.model().state, MediaState::Ended);
    // Metadata: one update per track, in album order, with the tags the files carry.
    let want: Vec<(String, String, String)> = album
        .tracks
        .iter()
        .map(|&id| {
            let t = r.app.library().track(id).unwrap();
            (t.display_title().to_string(), t.display_artist().to_string(), t.display_album().to_string())
        })
        .collect();
    assert_eq!(r.metas(), want);
    // The sound: exactly the concatenation of the ten files played alone, no gap and nothing lost at the joins.
    let tracks: Vec<_> =
        album.tracks.iter().map(|&id| r.app.library().track(id).unwrap().src.clone()).collect();
    let mut expect: Vec<f32> = Vec::new();
    for p in &tracks {
        expect.extend(alone(p));
    }
    let got = r.host.audio.capture.take().unwrap();
    // Tracks are 24 kHz and come out at the device's 48 kHz, so each join may differ from playing the files alone by the
    // resampler's edge (a few dozen frames); the whole is the files joined end to end, nothing more and nothing less.
    let lens: Vec<usize> = tracks.iter().map(|p| alone(p).len() / 2).collect();
    let (played, total) = (got.len() / 2, lens.iter().sum::<usize>());
    assert!(played.abs_diff(total) <= 10 * 48, "frames: {played} played, {total} in the files");
    // The first track is untouched by any join and the last one ends the stream: both match what they are alone, sample for sample.
    let first = &expect[..(lens[0] - 600) * 2];
    assert!(got[..first.len()] == *first, "the first track differs from the file");
    let last_len = (lens[lens.len() - 1] - 600) * 2;
    assert!(
        got[got.len() - last_len..] == expect[expect.len() - last_len..],
        "the last track differs from the file"
    );
    // No silence at any join: not even a millisecond of exact zeros.
    let mut at = 0;
    for l in &lens[..lens.len() - 1] {
        at += l;
        let zeros = zero_run_near(&got, at, 2400);
        assert!(zeros < 48, "a gap of {zeros} frames near the join at frame {at}");
    }
    // The model followed along: now playing is the last track.
    assert_eq!(r.app.model().now_track, Some(*album.tracks.last().unwrap()));
}

#[test]
fn a_mixed_format_album_joins_across_containers_without_gaps() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let album = r.album("Various Artists", "Neon Mixtape Vol. 1");
    assert_eq!(album.tracks.len(), 16);
    r.host.audio.capture = Some(Vec::new());
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    for _ in 0..30 {
        r.run(500);
        if r.app.model().state == MediaState::Ended {
            break;
        }
    }
    assert_eq!(r.app.model().state, MediaState::Ended);
    let want: Vec<String> = album
        .tracks
        .iter()
        .map(|&id| r.app.library().track(id).unwrap().display_title().to_string())
        .collect();
    let got_titles: Vec<String> = r.metas().into_iter().map(|m| m.0).collect();
    assert_eq!(got_titles, want, "metadata follows the tracks across mp3, flac, opus, aac and vorbis");
    let tracks: Vec<_> =
        album.tracks.iter().map(|&id| r.app.library().track(id).unwrap().src.clone()).collect();
    let lens: Vec<usize> = tracks.iter().map(|p| alone(p).len() / 2).collect();
    let got = r.host.audio.capture.take().unwrap();
    let total: usize = lens.iter().sum();
    let played = got.len() / 2;
    assert!(played.abs_diff(total) <= 16 * 96, "{played} frames played, {total} in the files");
    // No silence at a join: at most a hundredth of a second... in fact not even a millisecond of exact zeros.
    let mut at = 0;
    for l in &lens[..lens.len() - 1] {
        at += l;
        let zeros = zero_run_near(&got, at, 2400);
        assert!(zeros < 48, "a gap of {zeros} frames near the join at frame {at}");
    }
}

#[test]
fn queue_operations_through_actions() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let a = r.album("The Midnight Owls", "Hoot & Holler");
    let b = r.album("Delta Hiss", "Feedback Loop");
    r.act(Action::Lib(LibAction::Play(Scope::Album(a.id), Enqueue::Now)));
    r.run(300);
    assert_eq!(r.app.playlist().len(), 8);
    let cur = r.app.playlist().current().unwrap().track;
    assert_eq!(cur, Some(a.tracks[0]));
    // Play next: two tracks of another album go right after the current one, in the order they were added.
    r.act(Action::Lib(LibAction::Play(Scope::Track(b.tracks[2]), Enqueue::Next)));
    r.act(Action::Lib(LibAction::Play(Scope::Track(b.tracks[3]), Enqueue::Next)));
    let order: Vec<Option<u32>> = r.app.playlist().items().iter().map(|i| i.track).collect();
    assert_eq!(order[0], Some(a.tracks[0]));
    assert_eq!(order[1], Some(b.tracks[2]), "the first 'play next' plays first");
    assert_eq!(order[2], Some(b.tracks[3]), "and the next one stacks behind it");
    // Add to queue appends.
    r.act(Action::Lib(LibAction::Play(Scope::Album(b.id), Enqueue::Append)));
    assert_eq!(r.app.playlist().len(), 8 + 2 + 12);
    assert_eq!(r.app.playlist().items().last().unwrap().track, Some(*b.tracks.last().unwrap()));
    // The model's queue lists them with tags.
    r.run(50);
    let q = r.app.model().playlist.clone();
    assert_eq!(q.len(), 22);
    assert!(q[1].subtitle.contains("Delta Hiss"), "{:?}", q[1]);
    assert!(q[0].current && !q[1].current);
    // Move one item to play next, remove another, clear.
    let last = r.app.playlist().items().last().unwrap().id;
    r.act(Action::Lib(LibAction::QueueToNext(last)));
    assert_eq!(r.app.playlist().items()[3].id, last, "it joins the end of the play-next block");
    r.act(Action::RemoveItem(last));
    assert_eq!(r.app.playlist().len(), 21);
    // Replace with a shuffled album: every track once, shuffle on.
    r.act(Action::Lib(LibAction::Play(Scope::Album(b.id), Enqueue::ShuffleNow)));
    assert!(r.app.playlist().shuffle());
    assert_eq!(r.app.playlist().len(), 12);
    r.act(Action::ClearPlaylist);
    assert_eq!(r.app.playlist().len(), 0);
}

#[test]
fn playlists_are_made_saved_exported_and_imported() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let album = r.album("Mono Mimi", "Lofi Sketches");
    // Make one from an album through the prompt: the UI collects the name, the app makes the playlist.
    r.act(Action::ShowView(View::Albums));
    r.act(Action::Lib(LibAction::NewPlaylistFrom(Scope::Album(album.id))));
    assert!(r.app.ui().lib_state().typing());
    for c in "Chill".chars() {
        r.key(Key::Char(c));
    }
    r.key(Key::Enter);
    r.run(50);
    let pl = r.app.library().playlists()[0].clone();
    assert_eq!(pl.name, "Chill");
    assert_eq!(pl.track_ids(), album.tracks);
    assert!(r.host.storage.0.contains_key(rvp_library::PLAYLISTS_KEY), "playlists are saved right away");
    // Add one more track from elsewhere.
    let extra = r.album("Delta Hiss", "Feedback Loop").tracks[0];
    r.act(Action::Lib(LibAction::AddToPlaylist(pl.id, Scope::Track(extra))));
    assert_eq!(r.app.library().playlist(pl.id).unwrap().entries.len(), 12);
    // Play it.
    r.act(Action::Lib(LibAction::Play(Scope::Playlist(pl.id), Enqueue::Now)));
    r.run(200);
    assert_eq!(r.app.playlist().len(), 12);
    // Export both formats: the effect carries the file.
    r.effects.clear();
    r.act(Action::Lib(LibAction::ExportPlaylist(pl.id, false)));
    r.act(Action::Lib(LibAction::ExportPlaylist(pl.id, true)));
    let files: Vec<(String, String)> = r
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::Download { name, data, .. } => {
                Some((name.clone(), String::from_utf8(data.clone()).unwrap()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].0, "Chill.m3u8");
    assert!(files[0].1.starts_with("#EXTM3U\n") && files[0].1.contains("#EXTINF:"));
    assert_eq!(files[1].0, "Chill.pls");
    assert!(files[1].1.starts_with("[playlist]"));
    // Import them again by opening the files (what a drop or the picker does): equal lists come out.
    let dir = fixtures_dir().join("m10-playlists");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in &files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let items: Vec<(String, String)> =
        files.iter().map(|(n, _)| (dir.join(n).to_string_lossy().into_owned(), n.clone())).collect();
    r.app.open_items(&mut r.host, &items, true);
    r.run(300);
    let lists = r.app.library().playlists();
    assert_eq!(lists.len(), 3, "{:?}", lists.iter().map(|p| &p.name).collect::<Vec<_>>());
    assert_eq!(lists[1].entries, lists[0].entries);
    assert_eq!(lists[2].entries, lists[0].entries);
    // The app opened the last import for the user to look at.
    assert_eq!(r.app.ui().lib_state().detail(), Some(Detail::Playlist(lists[2].id)));
    // Delete one.
    r.act(Action::Lib(LibAction::DeletePlaylist(lists[2].id)));
    assert_eq!(r.app.library().playlists().len(), 2);
}

#[test]
fn a_playlist_with_a_missing_file_keeps_it_flagged() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let dir = fixtures_dir().join("m10-playlists");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mixed.m3u");
    std::fs::write(&path, "\u{feff}#EXTM3U\r\n#EXTINF:1,Gone\r\nNowhere/Gone/01 Gone.mp3\r\nAurora Vale/Polar Nights/01 Glass Meadow.mp3\r\nAurora Vale/Polar Nights/02 Static Orbit.mp3\r\n").unwrap();
    r.app.open_items(&mut r.host, &[(path.to_string_lossy().into_owned(), "mixed.m3u".into())], true);
    r.run(300);
    let p = r.app.library().playlists().last().unwrap();
    assert_eq!(p.entries.len(), 3);
    assert_eq!(p.entries[0].track, None);
    assert!(p.missing() >= 1);
    // Playing it skips what is missing and plays what is there.
    let id = p.id;
    let have = p.track_ids().len();
    r.act(Action::Lib(LibAction::Play(Scope::Playlist(id), Enqueue::Now)));
    assert_eq!(r.app.playlist().len(), have);
}

/// Type a name into the playlist prompt and confirm it; the newest playlist.
fn save_queue_as(r: &mut Rig, name: &str) -> rvp_library::SavedPlaylist {
    r.act(Action::SetMode(Mode::Library));
    r.act(Action::ShowView(View::Queue));
    r.act(Action::Lib(LibAction::NewPlaylistFrom(Scope::Queue)));
    assert!(r.app.ui().lib_state().typing());
    for c in name.chars() {
        r.key(Key::Char(c));
    }
    r.key(Key::Enter);
    r.run(50);
    let pl = r.app.library().playlists().last().unwrap().clone();
    assert_eq!(pl.name, name);
    pl
}

/// "Save queue as playlist" keeps every item of the queue, in the order it plays: also items that were opened by hand (they carry no library
/// id; the playlist used to come out empty) and, shuffled, in the shuffled order.
#[test]
fn saving_the_queue_as_a_playlist_keeps_every_item_in_play_order() {
    if skip() {
        return;
    }
    // A shuffled album: the playlist is the queue as shown.
    let mut r = Rig::scanned();
    let album = r.album("Delta Hiss", "Feedback Loop");
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    r.run(300);
    r.act(Action::ToggleShuffle);
    r.run(100);
    let shown: Vec<Option<u32>> = r.app.model().playlist.iter().map(|e| e.track).collect();
    assert_eq!(shown.len(), album.tracks.len());
    let pl = save_queue_as(&mut r, "Shuffled");
    assert_eq!(pl.entries.iter().map(|e| e.track).collect::<Vec<_>>(), shown);
    // A library song opened by hand has no library id in the queue: it is found by its name.
    let mut r = Rig::scanned();
    let audio =
        music().join("Aurora Vale/Daybreak").read_dir().unwrap().map(|e| e.unwrap().path()).min().unwrap();
    r.app.open(&mut r.host, FileSource::open(&audio.to_string_lossy()).unwrap());
    r.run(600);
    assert_eq!(r.app.playlist().len(), 1);
    assert_eq!(r.app.playlist().items()[0].track, None);
    let pl = save_queue_as(&mut r, "By hand");
    assert_eq!(pl.entries.len(), 1, "the item is saved");
    assert!(pl.entries[0].track.is_some(), "and matched to its library track");
    // A file the library does not have is kept by its name, never dropped.
    let video = fixtures_dir().join("av1_opus.webm");
    r.app.open(&mut r.host, FileSource::open(&video.to_string_lossy()).unwrap());
    r.run(600);
    let n = r.app.playlist().len();
    let pl = save_queue_as(&mut r, "With a film");
    assert_eq!(pl.entries.len(), n);
    assert!(pl.entries.iter().any(|e| e.track.is_none() && e.path.ends_with("av1_opus.webm")));
}

/// A queue of videos saved as a playlist: the playlist holds them (it used to be songs only and showed 0 tracks), still has them after a
/// restart, and playing its first entry starts a video.
#[test]
fn a_queue_of_videos_is_saved_as_a_playlist_that_survives_a_restart_and_plays() {
    if skip() {
        return;
    }
    let dir = fixtures_dir().join("playlist-films");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["one.mp4", "two.mp4", "three.mp4"] {
        std::fs::copy(fixtures_dir().join("h264_aac.mp4"), dir.join(name)).unwrap();
    }
    let list_films = |r: &mut Rig| {
        r.host.library.as_mut().unwrap().listings.push_back(walk_listing("films", "films", &dir));
        for _ in 0..4000 {
            r.step();
            let lib = r.app.library();
            if lib.video_count() >= 3
                && lib.all_videos().iter().all(|v| !v.src.is_empty())
                && r.app.scan_status().is_none()
            {
                break;
            }
        }
        r.run(200);
        assert_eq!(r.app.library().video_count(), 3);
    };
    let mut r = Rig::new();
    list_films(&mut r);
    let ids: Vec<u32> = r.app.library().all_videos().iter().map(|v| v.id).collect();
    r.act(Action::Lib(LibAction::Play(Scope::Video(ids[0]), Enqueue::Now)));
    r.run(300);
    r.act(Action::Lib(LibAction::Play(Scope::Video(ids[1]), Enqueue::Append)));
    r.act(Action::Lib(LibAction::Play(Scope::Video(ids[2]), Enqueue::Append)));
    r.run(100);
    assert_eq!(r.app.playlist().len(), 3);
    let pl = save_queue_as(&mut r, "Films");
    assert_eq!(
        pl.entries.iter().map(|e| e.track).collect::<Vec<_>>(),
        ids.iter().map(|i| Some(*i)).collect::<Vec<_>>()
    );
    assert_eq!(pl.missing(), 0);
    // A playlist saved by the earlier build held such items by their full path: those find their videos too.
    let v0 = r.app.library().video(ids[0]).unwrap().clone();
    assert_eq!(r.app.library().resolve_path(&dir.join(&v0.path).to_string_lossy()), Some(ids[0]));
    // A restart on the same storage.
    let storage = std::mem::take(&mut r.host.storage.0);
    let mut host = UiHost::new();
    host.library = Some(ScriptedLibrary::default());
    host.storage.0 = storage;
    let mut r2 = Rig::with(host);
    r2.run(300);
    let pl2 = r2.app.library().playlists()[0].clone();
    assert_eq!(pl2.name, "Films");
    assert_eq!(pl2.entries.len(), 3);
    assert_eq!(pl2.track_ids(), ids, "the three videos are found again");
    let (known, unknown) = r2.app.library().playlist_duration(&pl2);
    assert!(
        known > 3 * 5_000_000 && unknown == 0,
        "the top counts three items and their time: {known} {unknown}"
    );
    list_films(&mut r2);
    r2.act(Action::Lib(LibAction::Play(Scope::Playlist(pl2.id), Enqueue::Now)));
    r2.run(1500);
    assert_eq!(r2.app.playlist().len(), 3);
    assert_eq!(r2.app.model().state, MediaState::Playing);
    assert!(r2.app.model().has_video, "entry 1 is a video and it plays");
}

#[test]
fn audio_opened_from_outside_goes_to_the_library_face_and_video_to_the_player() {
    if skip() {
        return;
    }
    let mut r = Rig::new();
    r.run(100);
    assert_eq!(r.app.ui().mode(), Mode::Library, "the first run opens on the Library");
    r.act(Action::SetMode(Mode::Player));
    assert_eq!(r.app.ui().mode(), Mode::Player);
    let audio =
        music().join("Aurora Vale/Daybreak").read_dir().unwrap().map(|e| e.unwrap().path()).min().unwrap();
    r.app.open(&mut r.host, FileSource::open(&audio.to_string_lossy()).unwrap());
    r.run(600);
    assert_eq!(r.app.ui().mode(), Mode::Library, "a song opens the Library face");
    assert_eq!(r.app.ui().lib_state().view(), View::NowPlaying);
    // Its tags and cover are what the screen shows.
    let m = r.app.model();
    assert_eq!(m.artist, "Aurora Vale");
    assert_eq!(m.album, "Daybreak");
    assert!(!m.title.is_empty() && !m.title.ends_with(".flac"));
    // A video switches to the Player face.
    let video = fixtures_dir().join("av1_opus.webm");
    r.app.open(&mut r.host, FileSource::open(&video.to_string_lossy()).unwrap());
    r.run(800);
    assert_eq!(r.app.ui().mode(), Mode::Player);
    // And the switch is one key: B goes to the library, B again back, with playback undisturbed.
    r.key(Key::Char('b'));
    assert_eq!(r.app.ui().mode(), Mode::Library);
    assert_eq!(r.app.model().state, MediaState::Playing);
    r.key(Key::Char('b'));
    assert_eq!(r.app.ui().mode(), Mode::Player);
}

#[test]
fn the_visualizer_view_moves_with_the_music_and_stops_when_paused() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned_with_motion();
    let album = r.album("Delta Hiss", "Feedback Loop");
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    r.act(Action::ShowView(View::Visualizer));
    r.run(600);
    assert_eq!(r.app.ui().mode(), Mode::Library);
    assert!(r.app.viz().frames() > 5, "the visualizer draws while playing");
    let mut hashes = Vec::new();
    for _ in 0..8 {
        r.run(100);
        hashes.push(r.surface_hash());
    }
    hashes.sort();
    hashes.dedup();
    assert!(hashes.len() >= 6, "the picture moves: {} different frames in 8", hashes.len());
    // Paused: the picture settles and stays exactly the same.
    r.act(Action::PlayPause);
    r.run(2500); // the controls settle and the toasts are gone
    let still = r.surface_hash();
    let snap = r.host.surface.rgba.clone();
    for _ in 0..6 {
        r.run(150);
        if r.surface_hash() != still {
            let (w, mut x0, mut y0, mut x1, mut y1, mut n) =
                (1280usize, usize::MAX, usize::MAX, 0usize, 0usize, 0usize);
            for (i, (a, b)) in snap.chunks_exact(4).zip(r.host.surface.rgba.chunks_exact(4)).enumerate() {
                if a != b {
                    let (x, y) = (i % w, i / w);
                    x0 = x0.min(x);
                    y0 = y0.min(y);
                    x1 = x1.max(x);
                    y1 = y1.max(y);
                    n += 1;
                }
            }
            eprintln!(
                "DIFF {n} pixels in ({x0},{y0})-({x1},{y1}); state {:?} viz frames {}",
                r.app.model().state,
                r.app.viz().frames()
            );
        }
        assert_eq!(r.surface_hash(), still, "the visualizer moved while paused");
    }
    // Playing again moves it.
    r.act(Action::PlayPause);
    r.run(400);
    assert_ne!(r.surface_hash(), still);
    // All five effects draw; stepping through them changes the picture.
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..5 {
        r.act(Action::Lib(LibAction::VizStep(1)));
        r.run(300);
        seen.insert(r.app.viz().effect);
    }
    assert_eq!(seen.len(), 5);
}

#[test]
fn the_visualizer_is_off_by_default_with_reduced_motion_and_the_view_says_so() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    // The rig runs with reduced motion on: the animation starts off.
    assert!(!r.app.ui().lib_state().viz_on());
    let album = r.album("Delta Hiss", "Feedback Loop");
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    r.act(Action::ShowView(View::Visualizer));
    r.run(500);
    assert_eq!(r.app.viz().frames(), 0, "no frames are made while it is off");
    r.run(500);
    assert_eq!(r.app.viz().frames(), 0);
    // Turning it on starts a calm version.
    r.key(Key::Enter);
    r.run(600);
    assert!(r.app.ui().lib_state().viz_on());
    assert!(r.app.viz().frames() > 3);
}

#[test]
fn keys_and_the_context_of_the_library_work_through_the_app() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    r.act(Action::SetMode(Mode::Library));
    r.key(Key::Char('3'));
    assert_eq!(r.app.ui().lib_state().view(), View::Tracks);
    r.run(50);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Enter); // plays the list from the second row
    r.run(300);
    assert_eq!(r.app.model().state, MediaState::Playing);
    assert_eq!(r.app.playlist().len(), 201, "the whole list is the queue");
    assert_eq!(
        r.app.playlist().current().unwrap().track,
        r.app.library().sorted_tracks(rvp_library::TrackSort::Title, true).get(1).copied()
    );
    // The now-playing view names it; the bar's title is the track's.
    r.key(Key::Char('6'));
    assert_eq!(
        r.app.model().title,
        r.app.library().track(r.app.model().now_track.unwrap()).unwrap().display_title()
    );
    // Search, then Escape back.
    r.key(Key::Char('/'));
    for c in "tidal".chars() {
        r.key(Key::Char(c));
    }
    assert_eq!(r.app.ui().lib_state().view(), View::Search);
    r.run(50);
    r.key(Key::Escape);
    assert_eq!(r.app.ui().lib_state().view(), View::NowPlaying);
}

#[test]
fn the_players_music_button_goes_to_the_music_library_and_the_music_keeps_playing() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    r.act(Action::SetMode(Mode::Library));
    r.key(Key::Char('3'));
    r.run(50);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Enter);
    r.run(300);
    assert_eq!(r.app.model().state, MediaState::Playing);
    // From the Player face, on the Videos view: the button lands on Albums, in the Library face, and playback goes on.
    r.act(Action::ShowView(View::Videos));
    r.act(Action::SetMode(Mode::Player));
    r.act(Action::ShowMusic);
    r.run(300);
    assert_eq!(r.app.ui().mode(), Mode::Library);
    assert_eq!(r.app.ui().lib_state().view(), View::Albums);
    assert_eq!(r.app.model().state, MediaState::Playing, "it keeps playing");
    // On a music view already it keeps the view.
    r.act(Action::ShowView(View::Tracks));
    r.act(Action::SetMode(Mode::Player));
    r.act(Action::ShowMusic);
    assert_eq!(r.app.ui().lib_state().view(), View::Tracks);
}

// ---- echo out on skip -------------------------------------------------------------------------------------------------------------

/// What the sink was given after the moment of `how` (the new item's audio), with the setting `echo`.
fn after_trigger(echo: bool, how: &str) -> Vec<f32> {
    let mut r = Rig::scanned();
    r.act(Action::SetMode(Mode::Library));
    r.act(Action::SetEchoSkip(echo));
    r.key(Key::Char('3'));
    r.run(50);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Enter);
    r.run(if how == "prev" {
        1_500
    } else if how == "natural" {
        100
    } else {
        4_000
    });
    assert_eq!(r.app.model().state, MediaState::Playing, "{how}");
    r.host.audio.capture = Some(Vec::new());
    match how {
        "next" => r.act(Action::Next),
        "play_item" => {
            let id = r.app.playlist().items()[5].id;
            r.act(Action::PlayItem(id));
        }
        "prev" => r.act(Action::Prev),
        "paused_next" => {
            r.act(Action::PlayPause);
            r.run(300);
            r.host.audio.capture = Some(Vec::new());
            r.act(Action::Next);
        }
        "seek" => r.act(Action::SeekBy(10_000)),
        "natural" => {
            // Let the song play to its end: the next one follows by itself.
            let first = r.app.playlist().current().map(|i| i.id);
            for _ in 0..600 {
                r.run(1_000);
                if r.app.playlist().current().map(|i| i.id) != first {
                    break;
                }
            }
            assert_ne!(r.app.playlist().current().map(|i| i.id), first, "the song ended by itself");
            r.host.audio.capture = Some(Vec::new());
        }
        other => panic!("{other}"),
    }
    r.run(3_000);
    r.host.audio.capture.take().unwrap()
}

#[test]
fn skipping_a_song_echoes_it_out_but_other_changes_do_not() {
    if skip() {
        return;
    }
    let first_two_seconds = |v: &[f32]| v[..(2 * 48_000 * 2).min(v.len())].to_vec();
    for how in ["next", "play_item"] {
        let (on, off) = (after_trigger(true, how), after_trigger(false, how));
        assert!(
            on.len() > 2 * 48_000 * 2 && off.len() > 2 * 48_000 * 2,
            "{how}: {} / {}",
            on.len(),
            off.len()
        );
        assert_ne!(
            first_two_seconds(&on),
            first_two_seconds(&off),
            "{how}: the skip is echoed with the setting on"
        );
        assert!(on.iter().all(|v| v.is_finite() && v.abs() <= 1.0), "{how}: nothing clips");
        // After the tail (2 s) the new song is exactly what it would have been (it starts a little later or earlier, so find where).
        let from = 3 * 48_000 * 2;
        if on.len() > from + 48_000 * 2 && off.len() > from + 48_000 * 2 {
            let probe = &off[from..from + 4_800 * 2];
            let at = (0..on.len() - probe.len()).step_by(2).find(|&i| on[i..i + probe.len()] == *probe);
            assert!(
                at.is_some_and(|i| i.abs_diff(from) < 48_000),
                "{how}: the song is untouched after the echo ({at:?})"
            );
        }
    }
    // A seek, Back and a skip while paused are not echoed: the output is the same with the setting on and off.
    for how in ["prev", "seek", "paused_next", "natural"] {
        let (on, off) = (after_trigger(true, how), after_trigger(false, how));
        assert_eq!(on.len(), off.len(), "{how}");
        assert!(on == off, "{how}: no echo");
    }
}

/// The skip on the sink as the ear gets it: no hole (a run of exact zeros) and no step at the cut, even when the next song is slow to start.
#[test]
fn a_skip_is_seamless_at_the_sink_even_with_a_slow_next_song() {
    if skip() {
        return;
    }
    const RATE: usize = 48_000;
    let rms = |v: &[f32]| (v.iter().map(|x| x * x).sum::<f32>() / v.len().max(1) as f32).sqrt();
    for echo in [true, false] {
        let mut host = UiHost::new();
        host.library = Some(ScriptedLibrary::default());
        host.now_playing = Some(RecordingNowPlaying::default());
        let slow = Rc::new(std::cell::Cell::new(0));
        let codecs = DefaultCodecs {
            clock: Some(host.virtual_clock()),
            audio_start_us: slow.clone(),
            ..Default::default()
        };
        let app = App::new(Rc::new(codecs), UiConfig { reduce_motion: true });
        let mut r = Rig { host, app, effects: Vec::new() };
        r.add_folder();
        r.act(Action::SetMode(Mode::Library));
        r.act(Action::SetEchoSkip(echo));
        r.key(Key::Char('3'));
        r.run(50);
        r.key(Key::Down);
        r.key(Key::Down);
        r.key(Key::Enter);
        r.run(4_000);
        assert_eq!(r.app.model().state, MediaState::Playing);
        r.host.audio.record_played();
        r.run(1_000);
        r.host.audio.settle();
        let before = r.host.audio.played.as_ref().unwrap().len();
        slow.set(15_000);
        r.act(Action::Next);
        r.run(3_000);
        r.host.audio.settle();
        let played = r.host.audio.played.take().unwrap();
        let mono: Vec<f32> = played.chunks_exact(2).map(|f| (f[0] + f[1]) * 0.5).collect();
        let cut = before / 2;
        // The longest hole from a little before the cut to a second after it.
        let (mut run, mut worst) = (0usize, 0usize);
        for &v in &mono[cut - 2_000..cut + RATE] {
            run = if v == 0.0 { run + 1 } else { 0 };
            worst = worst.max(run);
        }
        // With the echo off the song stops (after a short fade) and the next one comes when it is ready; the echo fills that time.
        assert!(!echo || worst <= RATE * 5 / 1000, "echo {echo}: a hole of {worst} frames at the skip");
        // No step bigger than the song itself makes.
        let step = |a: &[f32]| a.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        let normal = step(&mono[cut - RATE..cut - 2_000]);
        let around = step(&mono[cut - 2_000..cut + RATE]);
        assert!(
            around <= normal * 1.5 + 0.02,
            "echo {echo}: a step of {around} at the skip (the song makes {normal})"
        );
        if echo {
            let (song, tail) = (rms(&mono[cut - 4_800..cut]), rms(&mono[cut + 480..cut + 480 + 2_400]));
            assert!(tail >= song * 0.5, "the tail starts near the song's level: {tail} against {song}");
        }
    }
}

// ---- the queue as it plays, and play next -----------------------------------------------------------------------------------------

fn queue_ids(r: &Rig) -> Vec<u32> {
    r.app.model().playlist.iter().map(|e| e.id).collect()
}

#[test]
fn the_queue_lists_what_next_will_play_shuffled_or_not() {
    if skip() {
        return;
    }
    for shuffle in [false, true] {
        let mut r = Rig::scanned();
        let album = r.album("Delta Hiss", "Feedback Loop");
        r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
        r.run(300);
        if shuffle {
            r.act(Action::ToggleShuffle);
            r.run(100);
        }
        let first = queue_ids(&r);
        assert!(first.len() >= 3, "{first:?}");
        assert!(r.app.model().playlist[0].current, "now playing is on top");
        // Walk Next: each press lands on the next row of what was shown, and the list then starts from there.
        for k in 1..first.len().min(5) {
            let shown = queue_ids(&r);
            r.act(Action::Next);
            r.run(200);
            assert_eq!(r.app.playlist().current_id(), Some(shown[1]), "shuffle {shuffle}: step {k}");
            assert_eq!(queue_ids(&r)[0], shown[1], "the new song is on top");
            assert_eq!(queue_ids(&r)[..], shown[1..], "the rest is what was shown");
        }
    }
}

#[test]
fn play_next_stacks_in_order_ahead_of_the_queue_and_says_what_it_did() {
    if skip() {
        return;
    }
    for shuffle in [false, true] {
        let mut r = Rig::scanned();
        let album = r.album("Delta Hiss", "Feedback Loop");
        r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
        r.run(300);
        if shuffle {
            r.act(Action::ToggleShuffle);
            r.step();
        }
        let other = r.album(
            "Aurora Vale",
            &r.app.library().albums().iter().find(|a| a.artist == "Aurora Vale").unwrap().title.clone(),
        );
        let tracks: Vec<u32> = other.tracks.iter().copied().take(2).collect();
        // Two separate "play next" actions: the first plays first.
        r.act(Action::Lib(LibAction::Play(Scope::Track(tracks[0]), Enqueue::Next)));
        let toast = r.app.ui().toast_text().map(str::to_string).unwrap_or_default();
        assert!(toast.starts_with("Playing next: "), "{toast}");
        r.act(Action::Lib(LibAction::Play(Scope::Track(tracks[1]), Enqueue::Next)));
        r.step();
        let q = r.app.model().playlist.clone();
        assert_eq!(q[1].track, Some(tracks[0]), "shuffle {shuffle}");
        assert_eq!(q[2].track, Some(tracks[1]), "shuffle {shuffle}");
        // "Add to queue" still goes to the end.
        let before = q.len();
        r.act(Action::Lib(LibAction::Play(Scope::Track(tracks[0]), Enqueue::Append)));
        r.step();
        let q = r.app.model().playlist.clone();
        assert_eq!(q.len(), before + 1);
        assert_eq!(q[1].track, Some(tracks[0]));
        if shuffle {
            // Shuffled, an added song lands somewhere in the rest, never in front of the play-next block.
            assert!(q.iter().skip(3).any(|e| e.track == Some(tracks[0])), "behind the block");
        } else {
            assert_eq!(q.last().unwrap().track, Some(tracks[0]));
        }
        // The block resets once its songs have played: after two Nexts a new play-next goes right behind the current song.
        r.act(Action::Next);
        r.act(Action::Next);
        r.run(200);
        let third = album.tracks[0];
        r.act(Action::Lib(LibAction::Play(Scope::Track(third), Enqueue::Next)));
        r.step();
        assert_eq!(r.app.model().playlist[1].track, Some(third), "shuffle {shuffle}");
    }
}

// ---- sorting the queue and playlists by dragging, and adding to playlists --------------------------------------------------------

/// Send one input event and let the application draw.
fn input(r: &mut Rig, ev: InputEvent) {
    r.host.input.0.push_back(ev);
    r.run(32);
}

/// The middle of row `i` of the list on screen, as drawn.
fn row_at(r: &mut Rig, i: u64) -> (f32, f32) {
    let s: serde_json::Value = serde_json::from_str(r.app.snapshot().json()).unwrap();
    let ents = s["lib"]["ents"].as_array().unwrap();
    let e = ents.iter().find(|e| e["i"].as_u64() == Some(i)).unwrap_or_else(|| panic!("row {i}: {ents:?}"));
    let f = |k: &str| e["rect"][k].as_f64().unwrap() as f32;
    (f("x") + f("w") * 0.5, f("y") + f("h") * 0.5)
}

/// The picked rows.
fn picked(r: &mut Rig) -> Vec<u64> {
    let s: serde_json::Value = serde_json::from_str(r.app.snapshot().json()).unwrap();
    s["lib"]["picked"].as_array().unwrap().iter().map(|i| i.as_u64().unwrap()).collect()
}

/// Drag row `from` to just below the middle of row `to` with the mouse.
fn drag_row(r: &mut Rig, from: u64, to: u64) {
    let (x, y) = row_at(r, from);
    let (_, y2) = row_at(r, to);
    input(r, InputEvent::PointerMove { x, y });
    input(r, InputEvent::PointerDown { x, y, button: PointerButton::Primary });
    input(r, InputEvent::PointerMove { x, y: y2 + 6.0 });
    input(r, InputEvent::PointerUp { x, y: y2 + 6.0, button: PointerButton::Primary });
}

/// Pick row `i` in addition to what is picked.
fn ctrl_click(r: &mut Rig, i: u64) {
    let (x, y) = row_at(r, i);
    input(r, InputEvent::Modifiers(Modifiers { ctrl: true, ..Modifiers::default() }));
    input(r, InputEvent::PointerMove { x, y });
    input(r, InputEvent::PointerDown { x, y, button: PointerButton::Primary });
    input(r, InputEvent::PointerUp { x, y, button: PointerButton::Primary });
    input(r, InputEvent::Modifiers(Modifiers::default()));
}

/// Rows dragged in the queue change what Next plays, shuffled or not; what plays goes on undisturbed, and a "play next" made after the
/// drag still lands behind the block it belongs to.
#[test]
fn dragging_queue_rows_changes_what_plays_next_and_not_what_plays() {
    if skip() {
        return;
    }
    for shuffle in [false, true] {
        let mut r = Rig::scanned();
        let album = r.album("Delta Hiss", "Feedback Loop");
        r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
        r.run(300);
        if shuffle {
            r.act(Action::ToggleShuffle);
        }
        // Read and drag while paused: the generated songs are short.
        r.act(Action::PlayPause);
        r.act(Action::SetMode(Mode::Library));
        r.act(Action::ShowView(View::Queue));
        r.run(100);
        let q = queue_ids(&r);
        let at = r.app.model().position_us;
        // One row down by two.
        drag_row(&mut r, 1, 3);
        assert_eq!(queue_ids(&r)[..5], [q[0], q[2], q[3], q[1], q[4]], "shuffle {shuffle}");
        // Two picked rows, not next to each other, to the top: behind what plays.
        ctrl_click(&mut r, 2);
        ctrl_click(&mut r, 4);
        drag_row(&mut r, 4, 0);
        let want = [q[0], q[3], q[4], q[2], q[1]];
        assert_eq!(queue_ids(&r)[..5], want, "shuffle {shuffle}");
        assert_eq!(queue_ids(&r).len(), q.len(), "nothing is lost or doubled");
        assert_eq!(picked(&mut r), [1, 2]);
        assert_eq!(r.app.playlist().current_id(), Some(q[0]), "the same song is on");
        assert_eq!(r.app.model().position_us, at, "where it was");
        // Next walks the new order.
        for id in &want[1..4] {
            r.act(Action::Next);
            r.run(100);
            assert_eq!(r.app.playlist().current_id(), Some(*id), "shuffle {shuffle}");
        }
    }
}

#[test]
fn a_play_next_after_a_drag_goes_behind_the_play_next_block() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let album = r.album("Delta Hiss", "Feedback Loop");
    let other = r.album("The Midnight Owls", "Hoot & Holler");
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    r.run(300);
    r.act(Action::PlayPause);
    for &t in &other.tracks[..2] {
        r.act(Action::Lib(LibAction::Play(Scope::Track(t), Enqueue::Next)));
    }
    r.act(Action::SetMode(Mode::Library));
    r.act(Action::ShowView(View::Queue));
    r.run(100);
    // Swap the two, then add a third.
    drag_row(&mut r, 1, 2);
    r.act(Action::Lib(LibAction::Play(Scope::Track(other.tracks[2]), Enqueue::Next)));
    r.run(50);
    let q: Vec<Option<u32>> = r.app.model().playlist.iter().map(|e| e.track).collect();
    assert_eq!(q[1..4], [Some(other.tracks[1]), Some(other.tracks[0]), Some(other.tracks[2])]);
}

/// Adding to a playlist from the queue (one row, all of it, also what the library does not know), from a selection in the library, and
/// from another playlist; and sorting the result by dragging, which is still there after a restart.
#[test]
fn rows_of_the_queue_selections_and_playlists_are_added_to_a_playlist() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let album = r.album("Delta Hiss", "Feedback Loop");
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    r.run(300);
    r.act(Action::PlayPause);
    let pl = save_queue_as(&mut r, "Mix").id;
    let tracks = |r: &Rig, pl: u32| -> Vec<Option<u32>> {
        r.app.library().playlist(pl).unwrap().entries.iter().map(|e| e.track).collect()
    };
    let n = album.tracks.len();
    assert_eq!(tracks(&r, pl).len(), n);
    // A film opened by hand: it is in the queue and not in the library.
    let film = fixtures_dir().join("av1_opus.webm");
    r.app.open_items(&mut r.host, &[(film.to_string_lossy().into_owned(), "av1_opus.webm".into())], true);
    r.run(100);
    let film_id = r.app.playlist().items().last().unwrap().id;
    r.act(Action::Lib(LibAction::AddToPlaylist(pl, Scope::QueueItem(film_id))));
    let last = r.app.library().playlist(pl).unwrap().entries.last().unwrap().clone();
    assert!(last.track.is_none() && last.path.ends_with("av1_opus.webm"), "{last:?}");
    assert_eq!(r.app.ui().toast_text(), Some("Added 1 item to Mix"));
    // Two rows picked in Tracks.
    r.act(Action::SetMode(Mode::Library));
    r.act(Action::ShowView(View::Tracks));
    r.run(100);
    ctrl_click(&mut r, 0);
    ctrl_click(&mut r, 2);
    let listed = r.app.library().sorted_tracks(rvp_library::TrackSort::Title, true);
    r.act(Action::Lib(LibAction::AddToPlaylist(pl, Scope::Selection)));
    assert_eq!(tracks(&r, pl)[n + 1..], [Some(listed[0]), Some(listed[2])]);
    assert_eq!(r.app.ui().toast_text(), Some("Added 2 songs to Mix"));
    // Picked rows of the queue become a new playlist.
    r.act(Action::ShowView(View::Queue));
    r.run(100);
    ctrl_click(&mut r, 1);
    ctrl_click(&mut r, 3);
    r.act(Action::Lib(LibAction::NewPlaylistFrom(Scope::Selection)));
    for c in "Two".chars() {
        r.key(Key::Char(c));
    }
    r.key(Key::Enter);
    r.run(50);
    let two = r.app.library().playlists().last().unwrap().id;
    assert_eq!(tracks(&r, two), [Some(album.tracks[1]), Some(album.tracks[3])]);
    // A whole playlist, with the entry that is not in the library.
    let before = tracks(&r, pl);
    r.act(Action::Lib(LibAction::AddToPlaylist(two, Scope::Playlist(pl))));
    assert_eq!(tracks(&r, two)[2..], before[..]);
    // Sort it by dragging: the first two to behind the fourth.
    r.act(Action::ShowView(View::Playlists));
    r.run(100);
    r.key(Key::Down);
    r.key(Key::Down);
    r.key(Key::Enter);
    assert_eq!(r.app.ui().lib_state().detail(), Some(Detail::Playlist(two)));
    r.run(100);
    let was = tracks(&r, two);
    ctrl_click(&mut r, 0);
    ctrl_click(&mut r, 1);
    drag_row(&mut r, 0, 3);
    let now = tracks(&r, two);
    assert_eq!(now[..4], [was[2], was[3], was[0], was[1]]);
    assert_eq!(now[4..], was[4..]);
    r.run(200);
    let mut host = UiHost::new();
    host.library = Some(ScriptedLibrary::default());
    host.storage.0 = std::mem::take(&mut r.host.storage.0);
    let mut r2 = Rig::with(host);
    r2.run(300);
    assert_eq!(tracks(&r2, two), now, "and it is saved");
}

// ---- what Now playing shows for a song --------------------------------------------------------------------------------------------

/// `viz.shown` and `viz.songs` of the snapshot.
fn viz_state(r: &mut Rig) -> (bool, String) {
    let s: serde_json::Value = serde_json::from_str(r.app.snapshot().json()).unwrap();
    (s["viz"]["shown"].as_bool().unwrap(), s["viz"]["songs"].as_str().unwrap().to_string())
}

/// Open Settings and switch what Now playing shows for songs.
fn switch_songs(r: &mut Rig) {
    r.act(Action::ShowSettings);
    let s: serde_json::Value = serde_json::from_str(r.app.snapshot().json()).unwrap();
    let labels: Vec<String> = s["dialog"]["buttons"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["label"].as_str().unwrap().to_string())
        .collect();
    let i = labels.iter().position(|l| l.starts_with("Now Playing for songs")).expect("the setting");
    r.act(Action::DialogButton(i as u8));
    r.act(Action::DialogClose);
    r.run(100);
}

/// A picture moves by itself: `n` frames apart, what is on screen differs.
fn moves(r: &mut Rig) -> bool {
    let a = r.surface_hash();
    r.run(200);
    a != r.surface_hash()
}

/// In a mixed playlist the Player face stays up when a song follows a video: the song shows the visualizer there, a video its own picture.
#[test]
fn a_song_on_the_player_face_shows_the_visualizer_or_its_art_and_a_video_its_picture() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned_with_motion();
    let album = r.album("Delta Hiss", "Feedback Loop");
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    r.run(100);
    r.act(Action::SetMode(Mode::Player));
    r.run(300);
    assert!(!r.app.model().has_video);
    assert_eq!(viz_state(&mut r), (true, "visualizer".into()), "without being asked");
    let frames = r.app.viz().frames();
    assert!(moves(&mut r));
    assert!(r.app.viz().frames() > frames);
    // Album art: nothing is rendered for the visualizer any more, here and behind the cover in the library.
    switch_songs(&mut r);
    assert_eq!(viz_state(&mut r), (false, "art".into()));
    let frames = r.app.viz().frames();
    r.run(200);
    r.act(Action::SetMode(Mode::Library));
    r.act(Action::ShowView(View::NowPlaying));
    r.run(200);
    assert!(!viz_state(&mut r).0);
    assert_eq!(r.app.viz().frames(), frames);
    // The visualizer's own view is not affected.
    r.act(Action::ShowView(View::Visualizer));
    r.run(100);
    assert!(viz_state(&mut r).0);
    // Back on: the library's Now playing has it too.
    switch_songs(&mut r);
    r.act(Action::ShowView(View::NowPlaying));
    r.run(100);
    assert_eq!(viz_state(&mut r), (true, "visualizer".into()));
    // A video on the Player face never does.
    let film = fixtures_dir().join("h264_aac.mp4");
    r.app.open(&mut r.host, FileSource::open(&film.to_string_lossy()).unwrap());
    r.run(800);
    assert!(r.app.model().has_video && r.app.ui().mode() == Mode::Player);
    assert!(!viz_state(&mut r).0);
}

/// With album art chosen the Player face shows the song's cover; a song that has none keeps the round badge.
#[test]
fn album_art_on_the_player_face_is_the_cover_or_the_badge() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    switch_songs(&mut r);
    let with_art = |r: &Rig, art: bool| {
        let lib = r.app.library();
        lib.all_tracks().iter().find(|t| (t.art != 0) == art).map(|t| t.id).expect("such a song")
    };
    let mut colors = Vec::new();
    for art in [true, false] {
        let id = with_art(&r, art);
        r.act(Action::Lib(LibAction::Play(Scope::Track(id), Enqueue::Now)));
        r.act(Action::SetMode(Mode::Player));
        r.run(300);
        assert!(!viz_state(&mut r).0);
        // Off the middle, where the badge (112 px) does not reach and a cover does.
        let fb = r.app.framebuffer();
        let at = ((fb.height / 2 - 100) * fb.width + fb.width / 2 - 100) as usize * 4;
        colors.push(fb.pixels[at..at + 3].iter().map(|c| *c as u32).sum::<u32>());
    }
    assert!(colors[0] > colors[1] + 60, "a cover, then the night sky: {colors:?}");
}

/// Reduced motion starts with the visualizer off: a song does not start it by itself.
#[test]
fn reduced_motion_keeps_songs_on_their_art() {
    if skip() {
        return;
    }
    let mut r = Rig::scanned();
    let album = r.album("Delta Hiss", "Feedback Loop");
    r.act(Action::Lib(LibAction::Play(Scope::Album(album.id), Enqueue::Now)));
    r.act(Action::SetMode(Mode::Player));
    r.run(300);
    assert_eq!(viz_state(&mut r), (false, "visualizer".into()));
}
