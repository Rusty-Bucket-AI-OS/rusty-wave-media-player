#![cfg(unix)]
//! The whole way an MCP client goes: the real app on a virtual display, the real `rusty-wave --mcp` bridge, and its socket in a private
//! runtime folder (so a Rusty Wave the developer has open is never reached). Needs `xvfb-run`; without it the test says so and passes,
//! and `RVP_REQUIRE_DESKTOP_TESTS=1` turns that into a failure, as in `smoke.rs`.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const EXE: &str = env!("CARGO_BIN_EXE_rusty-wave");

/// One test at a time: two `xvfb-run -a` started together can pick the same display, and the first to end takes it from the other.
static ONE: Mutex<()> = Mutex::new(());

/// Ends the app and the display it was started with, whatever the test does.
struct Reaper(Child);

impl Drop for Reaper {
    fn drop(&mut self) {
        // Its own process group: xvfb-run, Xvfb and the app.
        let _ = Command::new("kill").args(["--", &format!("-{}", self.0.id())]).status();
        let _ = self.0.wait();
    }
}

struct Client(ChildStdin, BufReader<ChildStdout>);

impl Client {
    fn ask(&mut self, method: &str, params: Value) -> Value {
        writeln!(self.0, "{}", json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}))
            .unwrap();
        let mut line = String::new();
        self.1.read_line(&mut line).unwrap();
        serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
    }
    fn tool(&mut self, name: &str, args: Value) -> Value {
        self.ask("tools/call", json!({"name": name, "arguments": args}))
    }
}

/// The cargo target folder, where the runs here take place.
fn target() -> PathBuf {
    PathBuf::from(EXE).parent().unwrap().parent().unwrap().to_path_buf()
}

/// The private runtime folder of `dir`, relative to [`target`]: a socket path has room for 107 bytes, which the whole path of a checkout
/// can use up (it does on GitHub's runners).
fn run_dir(dir: &Path) -> PathBuf {
    PathBuf::from(dir.file_name().unwrap()).join("run")
}

/// A private runtime and data folder for one test; `None` (or a failure where desktop tests are required) without `xvfb-run`.
fn folder(name: &str) -> Option<PathBuf> {
    let found = Command::new("xvfb-run").arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).status();
    if found.is_err() {
        assert!(std::env::var_os("RVP_REQUIRE_DESKTOP_TESTS").is_none(), "needs xvfb-run");
        eprintln!("skipped: xvfb-run is not installed");
        return None;
    }
    let dir = target().join(format!("mcp-{name}-{}", std::process::id()));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join("run")).unwrap();
    std::fs::create_dir_all(dir.join("config")).unwrap();
    Some(dir)
}

/// `rusty-wave` with `args` and the options every run here needs, on its own virtual display and in its own process group.
fn on_a_display(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("xvfb-run");
    c.args(["-a", "-s", "-screen 0 1280x720x24", EXE])
        .args(args)
        .args(["--no-audio", "--no-media-keys", "--exit-after", "60", "--data-dir"])
        .arg(dir.join("data"))
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("XDG_SESSION_TYPE")
        .current_dir(target())
        .env("XDG_RUNTIME_DIR", run_dir(dir))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("RVP_NO_OFFERS", "1")
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    c
}

#[test]
fn connecting_opens_no_window_and_the_first_tool_call_starts_the_app() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(dir) = folder("lazy") else { return };
    let socket = dir.join("run/rusty-wave/control.sock");
    // The bridge's options after `--mcp` are the app's.
    let mut bridge =
        Reaper(on_a_display(&dir, &["--mcp"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap());
    let mut c = Client(bridge.0.stdin.take().unwrap(), BufReader::new(bridge.0.stdout.take().unwrap()));
    let hello = c.ask("initialize", json!({"protocolVersion": "2025-11-25", "capabilities": {}}));
    assert_eq!(hello["serverInfo"]["name"], "rusty-wave");
    assert_eq!(c.ask("tools/list", json!({}))["tools"].as_array().unwrap().len(), 19);
    assert_eq!(c.tool("set_volume", json!({"level": 7}))["isError"], true);
    assert!(!socket.exists(), "nothing so far needed the app");
    // This does, and gets its answer from it; the session goes on there.
    assert_eq!(c.tool("set_volume", json!({"level": 0.3}))["structuredContent"]["volume"], 0.3);
    assert_eq!(c.tool("get_now_playing", json!({}))["structuredContent"]["volume"], 0.3);
    assert!(socket.exists(), "the app listens");
    drop(c);
    drop(bridge);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_mcp_client_drives_the_running_app() {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(dir) = folder("e2e") else { return };
    let app = Reaper(on_a_display(&dir, &[]).spawn().unwrap());
    let socket = dir.join("run/rusty-wave/control.sock");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "the app never opened its socket");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut bridge = Command::new(EXE)
        .arg("--mcp")
        .current_dir(target())
        .env("XDG_RUNTIME_DIR", run_dir(&dir))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut c = Client(bridge.stdin.take().unwrap(), BufReader::new(bridge.stdout.take().unwrap()));
    let hello = c.ask("initialize", json!({"protocolVersion": "2025-11-25", "capabilities": {}}));
    assert_eq!(hello["serverInfo"]["name"], "rusty-wave");
    assert_eq!(c.ask("tools/list", json!({}))["tools"].as_array().unwrap().len(), 19);
    // The app itself answers, and keeps what it was told.
    assert_eq!(c.tool("get_now_playing", json!({}))["structuredContent"]["state"], "stopped");
    assert_eq!(c.tool("set_volume", json!({"level": 0.3}))["structuredContent"]["volume"], 0.3);
    assert_eq!(c.tool("get_now_playing", json!({}))["structuredContent"]["volume"], 0.3);
    let made = c.tool("create_playlist", json!({"name": "Agent's"}));
    assert_eq!(made["structuredContent"]["item_count"], 0);
    assert_eq!(c.tool("list_playlists", json!({}))["structuredContent"]["total"], 1);
    let refused = c.tool("control_playback", json!({"action": "play"}));
    assert_eq!(
        (&refused["isError"], &refused["content"][0]["text"]),
        (&json!(true), &json!("unavailable: the queue is empty"))
    );
    // The client hangs up: the bridge ends by itself.
    drop(c);
    assert_eq!(bridge.wait().unwrap().code(), Some(0));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}
