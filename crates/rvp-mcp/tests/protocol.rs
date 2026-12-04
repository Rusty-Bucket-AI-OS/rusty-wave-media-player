//! Protocol tests against a fake player: initialize (legacy), server/discover and per-request versions (modern),
//! tools/list, tools/call, resources, and bad input.

use rvp_mcp::{Item, PResult, Player, PlayerError, QueueAt, Repeat, SearchKind, Server, code, serve_stdio};
use serde_json::{Value, json};

#[derive(Default)]
struct Fake {
    log: Vec<String>,
    volume: f64,
}

impl Player for Fake {
    fn play(&mut self) -> PResult<()> {
        self.log.push("play".into());
        Ok(())
    }
    fn pause(&mut self) -> PResult<()> {
        self.log.push("pause".into());
        Ok(())
    }
    fn toggle(&mut self) -> PResult<()> {
        Err(PlayerError::Unavailable("nothing loaded".into()))
    }
    fn next(&mut self) -> PResult<()> {
        Ok(())
    }
    fn prev(&mut self) -> PResult<()> {
        Ok(())
    }
    fn seek(&mut self, s: f64) -> PResult<()> {
        self.log.push(format!("seek {s}"));
        Ok(())
    }
    fn set_volume(&mut self, v: f64) -> PResult<()> {
        self.volume = v;
        Ok(())
    }
    fn set_shuffle(&mut self, on: bool) -> PResult<()> {
        self.log.push(format!("shuffle {on}"));
        Ok(())
    }
    fn set_repeat(&mut self, m: Repeat) -> PResult<()> {
        self.log.push(format!("repeat {m:?}"));
        Ok(())
    }
    fn now_playing(&self) -> PResult<Value> {
        Ok(json!({"title": "Song", "position": 1.5, "state": "playing", "volume": self.volume}))
    }
    fn queue(&self) -> PResult<Value> {
        Ok(json!({"items": [], "current": null}))
    }
    fn queue_add(&mut self, item: Item, at: QueueAt) -> PResult<()> {
        self.log.push(format!("add {item:?} {at:?}"));
        Ok(())
    }
    fn queue_remove(&mut self, i: usize) -> PResult<()> {
        if i > 2 { Err(PlayerError::NotFound(format!("queue index {i}"))) } else { Ok(()) }
    }
    fn queue_clear(&mut self) -> PResult<()> {
        Ok(())
    }
    fn play_item(&mut self, item: Item) -> PResult<()> {
        self.log.push(format!("play_item {item:?}"));
        Ok(())
    }
    fn search(&self, kind: SearchKind, q: &str, limit: usize) -> PResult<Value> {
        Ok(json!({"kind": kind, "query": q, "limit": limit, "results": []}))
    }
    fn library_stats(&self) -> PResult<Value> {
        Ok(json!({"tracks": 3, "albums": 1, "artists": 1, "videos": 0}))
    }
    fn playlists(&self) -> PResult<Value> {
        Ok(json!({"playlists": []}))
    }
    fn playlist(&self, id: &str) -> PResult<Value> {
        Err(PlayerError::NotFound(id.into()))
    }
    fn playlist_create(&mut self, name: &str) -> PResult<String> {
        Ok(format!("pl-{name}"))
    }
    fn playlist_add(&mut self, _id: &str, _item: Item) -> PResult<()> {
        Ok(())
    }
    fn setting(&self, _key: &str) -> PResult<Value> {
        Ok(json!(true))
    }
    fn set_setting(&mut self, key: &str, v: Value) -> PResult<()> {
        self.log.push(format!("set {key}={v}"));
        Ok(())
    }
}

const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}"#;

fn server() -> Server<Fake> {
    Server::new(Fake::default(), "1.0.0-test")
}

fn send(s: &mut Server<Fake>, line: &str) -> Value {
    serde_json::from_str(&s.handle_line(line).expect("invariant: a request gets a reply")).expect("invariant: reply is JSON")
}

fn call(s: &mut Server<Fake>, name: &str, args: Value) -> Value {
    let req = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
        "params": {"name": name, "arguments": args, "_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}});
    send(s, &req.to_string())
}

#[test]
fn legacy_initialize_then_tools_without_meta() {
    let mut s = server();
    let r = send(
        &mut s,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#,
    );
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r["result"]["serverInfo"]["name"], "rusty-wave");
    assert_eq!(r["result"]["serverInfo"]["version"], "1.0.0-test");
    assert!(r["result"]["capabilities"]["tools"].is_object());
    assert!(s.handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).is_none());
    let r = send(&mut s, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
    assert!(r["result"]["tools"].as_array().is_some_and(|t| t.len() > 20));
}

#[test]
fn initialize_with_unknown_version_answers_newest_legacy() {
    let mut s = server();
    let r = send(&mut s, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#);
    assert_eq!(r["result"]["protocolVersion"], rvp_mcp::LEGACY_VERSIONS[0]);
}

#[test]
fn modern_discover_and_version_errors() {
    let mut s = server();
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":"d","method":"server/discover","params":{{{META}}}}}"#));
    assert_eq!(r["id"], "d");
    assert_eq!(r["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(r["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "rusty-wave");
    // No initialize and no `_meta` version: unsupported.
    let r = send(&mut s, r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#);
    assert_eq!(r["error"]["code"], code::UNSUPPORTED_VERSION);
    let r = send(&mut s, r#"{"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1900-01-01"}}}"#);
    assert_eq!(r["error"]["data"]["requested"], "1900-01-01");
    assert!(r["error"]["data"]["supported"].as_array().is_some_and(|v| v.contains(&json!("2026-07-28"))));
}

#[test]
fn tool_names_are_unique_and_schemas_are_objects() {
    let mut s = server();
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{{{META}}}}}"#));
    let tools = r["result"]["tools"].as_array().expect("invariant: tools array").clone();
    let mut names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().expect("invariant: name")).collect();
    for t in &tools {
        assert_eq!(t["inputSchema"]["type"], "object", "{}", t["name"]);
        assert!(!t["description"].as_str().unwrap_or("").is_empty());
    }
    names.sort_unstable();
    let n = names.len();
    names.dedup();
    assert_eq!(names.len(), n, "duplicate tool names");
}

#[test]
fn tools_call_drives_the_player() {
    let mut s = server();
    let r = call(&mut s, "play", json!({}));
    assert_eq!(r["result"]["isError"], false);
    assert_eq!(r["result"]["resultType"], "complete");
    call(&mut s, "seek", json!({"seconds": 42.5}));
    call(&mut s, "volume", json!({"level": 0.25}));
    call(&mut s, "repeat", json!({"mode": "one"}));
    call(&mut s, "queue_play_next", json!({"path": "/music/a.flac"}));
    call(&mut s, "play_item", json!({"id": "t1"}));
    call(&mut s, "settings_set", json!({"key": "echo_skip", "value": false}));
    let log = &s.player().log;
    assert_eq!(log[0], "play");
    assert_eq!(log[1], "seek 42.5");
    assert_eq!(log[2], "repeat One");
    assert_eq!(log[3], r#"add Path("/music/a.flac") Next"#);
    assert_eq!(log[4], r#"play_item Id("t1")"#);
    assert_eq!(log[5], "set echo_skip=false");
    assert_eq!(s.player().volume, 0.25);
    let np = call(&mut s, "now_playing", json!({}));
    assert_eq!(np["result"]["structuredContent"]["title"], "Song");
    let pl = call(&mut s, "playlist_create", json!({"name": " Mix "}));
    assert_eq!(pl["result"]["structuredContent"]["id"], "pl-Mix");
    let sr = call(&mut s, "library_search", json!({"kind": "album", "query": "x"}));
    assert_eq!(sr["result"]["structuredContent"]["limit"], 25);
}

#[test]
fn player_refusals_are_tool_errors_not_protocol_errors() {
    let mut s = server();
    let r = call(&mut s, "toggle", json!({}));
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["content"][0]["text"].as_str().is_some_and(|t| t.contains("nothing loaded")));
    let r = call(&mut s, "queue_remove", json!({"index": 9}));
    assert_eq!(r["result"]["isError"], true);
}

#[test]
fn unknown_tool_and_malformed_call_are_invalid_params() {
    let mut s = server();
    for (name, args) in [("nope", json!({})), ("play", json!([1])), ("play", json!("x"))] {
        assert_eq!(call(&mut s, name, args.clone())["error"]["code"], code::INVALID_PARAMS, "{name} {args}");
    }
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"arguments":{{}},{META}}}}}"#));
    assert_eq!(r["error"]["code"], code::INVALID_PARAMS);
    assert!(s.player().log.is_empty());
}

#[test]
fn bad_argument_values_are_tool_errors() {
    let mut s = server();
    for (name, args) in [
        ("seek", json!({"seconds": -1})),
        ("seek", json!({"seconds": "10"})),
        ("volume", json!({"level": 1.5})),
        ("repeat", json!({"mode": "sometimes"})),
        ("queue_add", json!({})),
        ("queue_add", json!({"id": "a", "path": "/b"})),
        ("queue_add", json!({"path": "relative/x.mp3"})),
        ("queue_remove", json!({"index": -1})),
        ("library_search", json!({"kind": "album", "query": "x", "limit": 0})),
        ("library_search", json!({"kind": "genre", "query": "x"})),
        ("playlist_create", json!({"name": "  "})),
        ("settings_get", json!({"key": "library_roots"})),
        ("settings_set", json!({"key": "echo_skip"})),
    ] {
        let r = call(&mut s, name, args.clone());
        assert_eq!(r["result"]["isError"], true, "{name} {args}");
        assert!(r["result"]["content"][0]["text"].as_str().is_some_and(|t| t.starts_with("invalid arguments:")));
    }
    assert!(s.player().log.is_empty(), "no bad call reached the player");
}

#[test]
fn malformed_messages() {
    let mut s = server();
    assert_eq!(send(&mut s, "{not json")["error"]["code"], code::PARSE);
    assert_eq!(send(&mut s, "[1,2]")["error"]["code"], code::INVALID_REQUEST);
    assert_eq!(send(&mut s, r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#)["error"]["code"], code::INVALID_REQUEST);
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"bogus","params":{{{META}}}}}"#));
    assert_eq!(r["error"]["code"], code::METHOD_NOT_FOUND);
    assert_eq!(send(&mut s, r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#)["result"], json!({"resultType": "complete"}));
    // A response from the client is ignored.
    assert!(s.handle_line(r#"{"jsonrpc":"2.0","id":5,"result":{}}"#).is_none());
}

#[test]
fn resources_list_and_read() {
    let mut s = server();
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"resources/list","params":{{{META}}}}}"#));
    assert_eq!(r["result"]["resources"].as_array().map(Vec::len), Some(4));
    let r = send(
        &mut s,
        &format!(r#"{{"jsonrpc":"2.0","id":2,"method":"resources/read","params":{{"uri":"rusty-wave://library/stats",{META}}}}}"#),
    );
    let text = r["result"]["contents"][0]["text"].as_str().expect("invariant: text");
    assert_eq!(serde_json::from_str::<Value>(text).expect("invariant: json")["tracks"], 3);
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{{"uri":"file:///etc/passwd",{META}}}}}"#));
    assert_eq!(r["error"]["code"], code::INVALID_PARAMS);
}

#[test]
fn tool_calls_are_rate_limited_per_connection() {
    let mut s = server();
    let t0 = std::time::Instant::now();
    let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"play","_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#;
    let at = |s: &mut Server<Fake>, t| -> Value {
        serde_json::from_str(&s.handle_line_at(req, t).expect("invariant: reply")).expect("invariant: json")
    };
    for _ in 0..rvp_mcp::RATE_BURST as usize {
        assert_eq!(at(&mut s, t0)["result"]["isError"], false);
    }
    let r = at(&mut s, t0);
    assert_eq!(r["result"]["isError"], true);
    assert!(r["result"]["content"][0]["text"].as_str().is_some_and(|t| t.starts_with("rate limited")));
    // Non-tool requests are not limited.
    assert!(s.handle_line_at(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#, t0).is_some_and(|l| l.contains("result")));
    // One token back after 1 / RATE_PER_SEC seconds.
    let t1 = t0 + std::time::Duration::from_secs_f64(1.0 / rvp_mcp::RATE_PER_SEC);
    assert_eq!(at(&mut s, t1)["result"]["isError"], false);
    assert_eq!(at(&mut s, t1)["result"]["isError"], true);
    assert_eq!(s.player().log.len(), rvp_mcp::RATE_BURST as usize + 1);
}

#[test]
fn stdio_loop_writes_one_line_per_request() {
    let mut s = server();
    let input = format!(
        "{}\n\n{}\n{}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"pause"}}"#,
    );
    let mut out = Vec::new();
    serve_stdio(&mut s, input.as_bytes(), &mut out).expect("invariant: in-memory io");
    let out = String::from_utf8(out).expect("invariant: utf8");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(s.player().log, vec!["pause".to_string()]);
}
