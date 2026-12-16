#![cfg(unix)]
//! The whole way an MCP client goes: the real app on a virtual display, the real `rusty-wave --mcp` bridge, and its socket in a private
//! runtime folder (so a Rusty Wave the developer has open is never reached). Needs `xvfb-run`; without it the test says so and passes,
//! and `RVP_REQUIRE_DESKTOP_TESTS=1` turns that into a failure, as in `smoke.rs`.
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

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

#[test]
fn an_mcp_client_drives_the_running_app() {
    let found = Command::new("xvfb-run").arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).status();
    if found.is_err() {
        assert!(std::env::var_os("RVP_REQUIRE_DESKTOP_TESTS").is_none(), "needs xvfb-run");
        eprintln!("skipped: xvfb-run is not installed");
        return;
    }
    // Short: a socket path has room for 107 bytes.
    let target =
        PathBuf::from(env!("CARGO_BIN_EXE_rusty-wave")).parent().unwrap().parent().unwrap().to_path_buf();
    let dir = target.join(format!("mcp-e2e-{}", std::process::id()));
    let (run, config) = (dir.join("run"), dir.join("config"));
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&run).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let exe = env!("CARGO_BIN_EXE_rusty-wave");

    // Nothing to attach to: the bridge says so and ends.
    let alone =
        Command::new(exe).arg("--mcp").env("XDG_RUNTIME_DIR", &run).stdin(Stdio::null()).output().unwrap();
    assert_eq!(alone.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&alone.stderr).contains("no running Rusty Wave"));

    let app = Reaper(
        Command::new("xvfb-run")
            .args([
                "-a",
                "-s",
                "-screen 0 1280x720x24",
                exe,
                "--no-audio",
                "--no-media-keys",
                "--exit-after",
                "60",
            ])
            .arg("--data-dir")
            .arg(dir.join("data"))
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("XDG_SESSION_TYPE")
            .env("XDG_RUNTIME_DIR", &run)
            .env("XDG_CONFIG_HOME", &config)
            .env("RVP_NO_OFFERS", "1")
            .process_group(0)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let socket = run.join("rusty-wave/control.sock");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !socket.exists() {
        assert!(Instant::now() < deadline, "the app never opened its socket");
        std::thread::sleep(Duration::from_millis(50));
    }
    let mut bridge = Command::new(exe)
        .arg("--mcp")
        .env("XDG_RUNTIME_DIR", &run)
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
