//! The MCP server on the desktop (`mcp` feature): the running app listens on a user-only Unix socket and serves
//! `rvp-mcp` there over its now-playing state; `rusty-wave --mcp` is a stdio bridge to that socket, which is what an
//! MCP client starts. Design: `docs/planning/mcp-server.md`.
//!
//! The app side plugs in as one more [`NowPlaying`] (see [`crate::host::NowFanout`]): it mirrors what the player
//! reports into a shared snapshot and hands the player the transport commands agents send. Queue, library, playlists
//! and settings are not wired yet and answer `unavailable`.

use std::io::{BufReader, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use rvp_host::{NowPlaying, NowPlayingMeta, PlayState, Playback, TransportCommand};
use rvp_mcp::{Item, PResult, Player, PlayerError, QueueAt, Repeat, SearchKind};
use serde_json::{Value, json};

/// What agents can read about playback, as the player last reported it.
#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    /// Tags of the current item.
    pub title: String,
    /// Artist.
    pub artist: String,
    /// Album.
    pub album: String,
    /// Duration, microseconds.
    pub duration_us: Option<i64>,
    /// Whether the item has video.
    pub has_video: bool,
    /// "playing", "paused" or "stopped".
    pub state: &'static str,
    /// Position, microseconds.
    pub position_us: i64,
    /// Volume 0.0..=1.0.
    pub volume: f32,
}

/// The app's end: a [`NowPlaying`] that feeds the snapshot and yields agents' commands.
pub struct McpLink {
    snap: Arc<Mutex<Snapshot>>,
    rx: Receiver<TransportCommand>,
}

/// The agents' end, one per connection.
#[derive(Clone)]
pub struct AppPlayer {
    snap: Arc<Mutex<Snapshot>>,
    tx: Sender<TransportCommand>,
}

/// A linked pair.
pub fn link() -> (McpLink, AppPlayer) {
    let snap = Arc::new(Mutex::new(Snapshot { state: "stopped", ..Snapshot::default() }));
    let (tx, rx) = channel();
    (McpLink { snap: snap.clone(), rx }, AppPlayer { snap, tx })
}

impl McpLink {
    fn with(&self, f: impl FnOnce(&mut Snapshot)) {
        // A poisoned lock only means a connection thread panicked mid-read; the data is still a plain snapshot.
        let mut g = self.snap.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut g);
    }
}

impl NowPlaying for McpLink {
    fn set_metadata(&mut self, meta: &NowPlayingMeta) {
        self.with(|s| {
            s.title.clone_from(&meta.title);
            s.artist.clone_from(&meta.artist);
            s.album.clone_from(&meta.album);
            s.duration_us = meta.duration_us;
            s.has_video = meta.has_video;
        });
    }
    fn set_playback(&mut self, p: &Playback) {
        self.with(|s| {
            s.state = match p.state {
                PlayState::Playing => "playing",
                PlayState::Paused => "paused",
                _ => "stopped",
            };
            s.position_us = p.position_us;
        });
    }
    fn set_volume(&mut self, volume: f32) {
        self.with(|s| s.volume = volume);
    }
    fn poll_command(&mut self) -> Option<TransportCommand> {
        self.rx.try_recv().ok()
    }
}

const NOT_WIRED: &str = "not available over MCP in this build yet";

impl AppPlayer {
    fn send(&self, c: TransportCommand) -> PResult<()> {
        self.tx.send(c).map_err(|_| PlayerError::Unavailable("the player has closed".into()))
    }
    fn not_wired<T>(&self) -> PResult<T> {
        Err(PlayerError::Unavailable(NOT_WIRED.into()))
    }
}

impl Player for AppPlayer {
    fn play(&mut self) -> PResult<()> {
        self.send(TransportCommand::Play)
    }
    fn pause(&mut self) -> PResult<()> {
        self.send(TransportCommand::Pause)
    }
    fn toggle(&mut self) -> PResult<()> {
        self.send(TransportCommand::Toggle)
    }
    fn next(&mut self) -> PResult<()> {
        self.send(TransportCommand::Next)
    }
    fn prev(&mut self) -> PResult<()> {
        self.send(TransportCommand::Prev)
    }
    fn seek(&mut self, seconds: f64) -> PResult<()> {
        self.send(TransportCommand::SeekTo((seconds * 1e6) as i64))
    }
    fn set_volume(&mut self, volume: f64) -> PResult<()> {
        self.send(TransportCommand::SetVolume(volume as f32))
    }
    fn set_shuffle(&mut self, _on: bool) -> PResult<()> {
        self.not_wired()
    }
    fn set_repeat(&mut self, _mode: Repeat) -> PResult<()> {
        self.not_wired()
    }
    fn now_playing(&self) -> PResult<Value> {
        let s = self.snap.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        Ok(json!({
            "title": s.title, "artist": s.artist, "album": s.album, "has_video": s.has_video,
            "state": s.state, "position": s.position_us as f64 / 1e6,
            "duration": s.duration_us.map(|d| d as f64 / 1e6), "volume": s.volume,
        }))
    }
    fn queue(&self) -> PResult<Value> {
        self.not_wired()
    }
    fn queue_add(&mut self, _item: Item, _at: QueueAt) -> PResult<()> {
        self.not_wired()
    }
    fn queue_remove(&mut self, _index: usize) -> PResult<()> {
        self.not_wired()
    }
    fn queue_clear(&mut self) -> PResult<()> {
        self.not_wired()
    }
    fn play_item(&mut self, _item: Item) -> PResult<()> {
        self.not_wired()
    }
    fn search(&self, _kind: SearchKind, _query: &str, _limit: usize) -> PResult<Value> {
        self.not_wired()
    }
    fn library_stats(&self) -> PResult<Value> {
        self.not_wired()
    }
    fn playlists(&self) -> PResult<Value> {
        self.not_wired()
    }
    fn playlist(&self, _id: &str) -> PResult<Value> {
        self.not_wired()
    }
    fn playlist_create(&mut self, _name: &str) -> PResult<String> {
        self.not_wired()
    }
    fn playlist_add(&mut self, _id: &str, _item: Item) -> PResult<()> {
        self.not_wired()
    }
    fn setting(&self, _key: &str) -> PResult<Value> {
        self.not_wired()
    }
    fn set_setting(&mut self, _key: &str, _value: Value) -> PResult<()> {
        self.not_wired()
    }
}

/// The control socket path: `$XDG_RUNTIME_DIR/rusty-wave/control.sock` (the runtime dir is per user, 0700).
pub fn socket_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(|d| PathBuf::from(d).join("rusty-wave/control.sock"))
}

/// Start listening on `path` in a background thread; each connection gets its own MCP server over `player`.
#[cfg(unix)]
pub fn listen(path: &std::path::Path, player: AppPlayer) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, FileTypeExt, PermissionsExt};
    use std::os::unix::net::UnixListener;
    let dir = path.parent().ok_or_else(|| std::io::Error::other("socket path has no parent"))?;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    // A socket left by an instance that crashed: replace it. Anything else at that path is left alone.
    if let Ok(m) = std::fs::symlink_metadata(path) {
        if !m.file_type().is_socket() {
            return Err(std::io::Error::other(format!("{} exists and is not a socket", path.display())));
        }
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            return Err(std::io::Error::other("another Rusty Wave already serves MCP"));
        }
        std::fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    std::thread::Builder::new().name("mcp-listen".into()).spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { continue };
            let player = player.clone();
            let _ = std::thread::Builder::new().name("mcp-conn".into()).spawn(move || {
                let Ok(reader) = stream.try_clone() else { return };
                let mut server = rvp_mcp::Server::new(player, env!("CARGO_PKG_VERSION"));
                if let Err(e) = rvp_mcp::serve_stdio(&mut server, BufReader::new(reader), &stream) {
                    eprintln!("rusty-wave: MCP connection ended: {e}");
                }
            });
        }
    })?;
    Ok(())
}

/// `rusty-wave --mcp`: copy stdin to the running app's control socket and its replies to stdout. Returns the exit code.
#[cfg(unix)]
pub fn bridge(path: &std::path::Path) -> i32 {
    let stream = match std::os::unix::net::UnixStream::connect(path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("rusty-wave: no running Rusty Wave to attach to at {} ({e}); start the app first", path.display());
            return 1;
        }
    };
    let Ok(mut to_app) = stream.try_clone() else { return 1 };
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut std::io::stdin().lock(), &mut to_app);
        let _ = to_app.shutdown(std::net::Shutdown::Write);
    });
    let mut out = std::io::stdout().lock();
    let mut from_app = stream;
    match std::io::copy(&mut from_app, &mut out).and_then(|_| out.flush()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("rusty-wave: MCP bridge: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_mirrors_state_and_passes_commands() {
        let (mut l, mut p) = link();
        l.set_metadata(&NowPlayingMeta { title: "T".into(), duration_us: Some(2_000_000), ..Default::default() });
        l.set_volume(0.5);
        assert_eq!(p.now_playing().ok().map(|v| v["title"].clone()), Some(json!("T")));
        p.seek(1.5).expect("invariant: link alive");
        p.toggle().expect("invariant: link alive");
        assert_eq!(l.poll_command(), Some(TransportCommand::SeekTo(1_500_000)));
        assert_eq!(l.poll_command(), Some(TransportCommand::Toggle));
        assert_eq!(l.poll_command(), None);
        assert!(matches!(p.queue(), Err(PlayerError::Unavailable(_))));
    }

    #[cfg(unix)]
    #[test]
    fn socket_is_user_only_and_serves_mcp() {
        use std::io::{BufRead, Write as _};
        use std::os::unix::fs::PermissionsExt;
        // Under the cargo target dir when one is set (kept off tmpfs on the dev machine); short enough for a socket path.
        let base = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("mcp-sock-{}", std::process::id()));
        let path = dir.join("rw/control.sock");
        let (mut l, p) = link();
        listen(&path, p.clone()).expect("invariant: listen in a fresh dir");
        assert_eq!(std::fs::metadata(&path).map(|m| m.permissions().mode() & 0o777).ok(), Some(0o600));
        assert_eq!(std::fs::metadata(path.parent().expect("parent")).map(|m| m.permissions().mode() & 0o777).ok(), Some(0o700));
        // A second listener on a live socket refuses instead of stealing it.
        assert!(listen(&path, p).is_err());
        let mut s = std::os::unix::net::UnixStream::connect(&path).expect("invariant: connect");
        writeln!(s, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-11-25"}}}}"#).ok();
        writeln!(s, r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"pause"}}}}"#).ok();
        let mut r = std::io::BufReader::new(s);
        let mut line = String::new();
        r.read_line(&mut line).ok();
        assert!(line.contains("rusty-wave"), "{line}");
        line.clear();
        r.read_line(&mut line).ok();
        assert!(line.contains(r#""isError":false"#), "{line}");
        assert_eq!(l.poll_command(), Some(TransportCommand::Pause));
        let _ = std::fs::remove_file(&path);
    }
}
