//! The MCP server on the desktop (`mcp` feature): the running app listens on a user-only Unix socket and serves `rvp-mcp` there;
//! `rusty-wave --mcp` is a stdio bridge to that socket (`mcp_bridge`), which is what an MCP client starts. Design: `docs/planning/mcp-server.md`.
//!
//! The app lives on the window's thread. A connection's thread sends it one request at a time and waits for the answer
//! ([`AppPlayer`]); the window carries the waiting ones out between two ticks ([`AppEnd::serve`]).

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use rvp_mcp::Player;
use rvp_mcp::control::{ControlError, Reply, Request};

type Answer = Result<Reply, ControlError>;

/// How long a connection waits for the app, which answers within a frame unless it is stuck.
const ANSWER_WITHIN: Duration = Duration::from_secs(30);

/// The app's end: the requests waiting for it, and how many agents are connected.
pub struct AppEnd(Receiver<(Request, Sender<Answer>)>, Arc<AtomicUsize>);

/// The agents' end, one per connection.
#[derive(Clone)]
pub struct AppPlayer(Sender<(Request, Sender<Answer>)>, Arc<AtomicUsize>);

/// One connected agent, counted for as long as this lives.
struct Connected(Arc<AtomicUsize>);

impl Connected {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::Relaxed);
        Self(count.clone())
    }
}

impl Drop for Connected {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A linked pair.
pub fn link() -> (AppEnd, AppPlayer) {
    let (tx, rx) = channel();
    let count = Arc::new(AtomicUsize::new(0));
    (AppEnd(rx, count.clone()), AppPlayer(tx, count))
}

impl AppEnd {
    /// An agent is connected right now.
    pub fn connected(&self) -> bool {
        self.1.load(Ordering::Relaxed) > 0
    }

    /// Carry out every request that is waiting.
    pub fn serve(&self, mut run: impl FnMut(Request) -> Answer) {
        while let Ok((request, answer)) = self.0.try_recv() {
            // The connection may have gone meanwhile: then nobody needs the answer.
            let _ = answer.send(run(request));
        }
    }
}

impl Player for AppPlayer {
    fn control(&mut self, request: Request) -> Answer {
        let gone = || ControlError::Unavailable("Rusty Wave has closed".into());
        let (tx, rx) = channel();
        self.0.send((request, tx)).map_err(|_| gone())?;
        rx.recv_timeout(ANSWER_WITHIN).map_err(|e| match e {
            std::sync::mpsc::RecvTimeoutError::Timeout => {
                ControlError::Unavailable("Rusty Wave did not answer in time; it may still do it".into())
            }
            std::sync::mpsc::RecvTimeoutError::Disconnected => gone(),
        })?
    }
}

/// The control socket path: `$XDG_RUNTIME_DIR/rusty-wave/control.sock` (the runtime dir is per user, 0700).
pub fn socket_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("rusty-wave/control.sock"))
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
                let mut reader = BufReader::new(reader);
                // Another Rusty Wave asking whether this socket is alive says nothing and leaves: not an agent.
                if !reader.fill_buf().is_ok_and(|b| !b.is_empty()) {
                    return;
                }
                let _connected = Connected::new(&player.1);
                let mut server = rvp_mcp::Server::new(player, env!("CARGO_PKG_VERSION"));
                if let Err(e) = rvp_mcp::serve_stdio(&mut server, reader, &stream) {
                    eprintln!("rusty-wave: MCP connection ended: {e}");
                }
            });
        }
    })?;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use rvp_mcp::control::Transport;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn a_player_whose_app_has_closed_says_so() {
        let (app, mut player) = link();
        drop(app);
        assert!(matches!(player.control(Request::NowPlaying), Err(ControlError::Unavailable(_))));
    }

    #[test]
    fn the_socket_is_user_only_and_passes_calls_to_the_app() {
        // Under the cargo target dir when one is set (kept off tmpfs on the dev machine); short enough for a socket path.
        let base = std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!("mcp-sock-{}", std::process::id())).join("rw/control.sock");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let (app, player) = link();
        listen(&path, player.clone()).unwrap();
        assert_eq!((mode(&path), mode(path.parent().unwrap())), (0o600, 0o700));
        // A second listener on a live socket refuses instead of stealing it.
        assert!(listen(&path, player).is_err());
        assert!(!app.connected(), "asking whether the socket is alive is not an agent");
        let client = std::thread::spawn({
            let path = path.clone();
            move || {
                let mut s = std::os::unix::net::UnixStream::connect(path).unwrap();
                writeln!(s, r#"{{"jsonrpc":"2.0","id":1,"method":"initialize","params":{{"protocolVersion":"2025-11-25"}}}}"#)
                    .unwrap();
                writeln!(
                    s,
                    r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":"control_playback","arguments":{{"action":"pause"}}}}}}"#
                )
                .unwrap();
                let lines = std::io::BufReader::new(s).lines().take(2);
                lines.collect::<Result<Vec<_>, _>>().unwrap()
            }
        });
        // The window's part, waiting for the one request instead of polling.
        let (request, answer) = app.0.recv_timeout(Duration::from_secs(20)).unwrap();
        assert_eq!(request, Request::Transport(Transport::Pause));
        assert!(app.connected());
        answer.send(Err(ControlError::Unavailable("nothing is loaded".into()))).unwrap();
        let lines = client.join().unwrap();
        assert!(lines[0].contains("rusty-wave"), "{}", lines[0]);
        assert!(
            lines[1].contains("nothing is loaded") && lines[1].contains(r#""isError":true"#),
            "{}",
            lines[1]
        );
        // The agent has hung up; its thread notices on its own time.
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while app.connected() {
            assert!(std::time::Instant::now() < deadline, "a connection that ended still counts");
            std::thread::yield_now();
        }
        std::fs::remove_file(&path).unwrap();
    }
}
