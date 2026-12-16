//! Protocol tests against a canned player: initialize (legacy), server/discover and per-request versions (modern), tools/list,
//! tools/call, resources, and bad input. The tools on the real app: `crates/rvp-host-headless/tests/mcp_app.rs`.

use rvp_core::LevelMode;
use rvp_mcp::control::*;
use rvp_mcp::{Class, Player, Server, code, serve_stdio, tools};
use rvp_player::Repeat;
use serde_json::{Value, json};

/// Writes down what it is asked and answers with something of the right shape.
#[derive(Default)]
struct Fake {
    log: Vec<Request>,
    refuse: bool,
}

fn song(title: &str) -> ItemInfo {
    ItemInfo {
        id: Some(ItemId { kind: Kind::Track, id: 12 }),
        kind: Kind::Track,
        title: title.into(),
        artist: None,
        album: Some("Album".into()),
        duration_us: Some(2_500_000),
        available: true,
    }
}

impl Player for Fake {
    fn control(&mut self, request: Request) -> Result<Reply, ControlError> {
        self.log.push(request.clone());
        if self.refuse {
            return Err(ControlError::Unavailable("nothing is loaded".into()));
        }
        Ok(match request {
            Request::LibraryStats => Reply::LibraryStats([3, 1, 1, 0]),
            _ => Reply::NowPlaying(NowPlaying {
                state: State::Playing,
                item: Some(song(&"\u{e9}".repeat(500))),
                entry: Some(4),
                position_us: 1_500_400,
                duration_us: None,
                volume: 0.3,
                shuffle: false,
                repeat: Repeat::Off,
            }),
        })
    }
}

const META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}"#;

fn server() -> Server<Fake> {
    Server::new(Fake::default(), "1.0.0-test")
}

fn send(s: &mut Server<Fake>, line: &str) -> Value {
    serde_json::from_str(&s.handle_line(line).expect("invariant: a request gets a reply"))
        .expect("invariant: reply is JSON")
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
    assert!(r["result"]["tools"].as_array().is_some_and(|t| t.len() == 19));
}

#[test]
fn initialize_with_unknown_version_answers_newest_legacy() {
    let mut s = server();
    let r = send(
        &mut s,
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#,
    );
    assert_eq!(r["result"]["protocolVersion"], rvp_mcp::LEGACY_VERSIONS[0]);
}

#[test]
fn modern_discover_and_version_errors() {
    let mut s = server();
    let r = send(
        &mut s,
        &format!(r#"{{"jsonrpc":"2.0","id":"d","method":"server/discover","params":{{{META}}}}}"#),
    );
    assert_eq!(r["id"], "d");
    assert_eq!(r["result"]["supportedVersions"][0], "2026-07-28");
    assert_eq!(r["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"], "rusty-wave");
    // No initialize and no `_meta` version: unsupported.
    let r = send(&mut s, r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#);
    assert_eq!(r["error"]["code"], code::UNSUPPORTED_VERSION);
    let r = send(
        &mut s,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1900-01-01"}}}"#,
    );
    assert_eq!(r["error"]["data"]["requested"], "1900-01-01");
    assert!(r["error"]["data"]["supported"].as_array().is_some_and(|v| v.contains(&json!("2026-07-28"))));
}

#[test]
fn the_tool_list_is_the_agreed_one() {
    let names = |c: Class| tools().iter().filter(|t| t.class == c).map(|t| t.name).collect::<Vec<_>>();
    assert_eq!(
        names(Class::Read),
        [
            "get_now_playing",
            "get_queue",
            "search_library",
            "list_playlists",
            "get_playlist",
            "list_outputs",
            "get_settings"
        ]
    );
    assert_eq!(
        names(Class::Change),
        [
            "control_playback",
            "seek_playback",
            "set_volume",
            "set_play_mode",
            "add_to_queue",
            "remove_from_queue",
            "create_playlist",
            "add_to_playlist",
            "choose_output",
            "change_settings"
        ]
    );
    assert_eq!(names(Class::Destructive), ["play_items", "clear_queue"]);
}

#[test]
fn every_listed_tool_has_closed_schemas_and_says_what_it_risks() {
    fn closed(s: &Value, at: &str) {
        if s["type"] == "object" {
            assert_eq!(s["additionalProperties"], false, "{at}");
        }
        for (k, v) in s["properties"].as_object().into_iter().flatten() {
            assert!(k != "path", "{at}: no tool takes or gives a path");
            closed(v, &format!("{at}.{k}"));
        }
        closed_inner(s, at);
    }
    fn closed_inner(s: &Value, at: &str) {
        if s["items"].is_object() {
            closed(&s["items"], at);
        }
        s["anyOf"].as_array().into_iter().flatten().for_each(|v| closed(v, at));
    }
    let mut s = server();
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{{{META}}}}}"#));
    let listed = r["result"]["tools"].as_array().unwrap();
    assert_eq!(listed.len(), 19);
    for (t, tool) in listed.iter().zip(tools()) {
        let name = t["name"].as_str().unwrap();
        for schema in ["inputSchema", "outputSchema"] {
            assert_eq!(t[schema]["type"], "object", "{name}");
            closed(&t[schema], &format!("{name} {schema}"));
        }
        assert_eq!(t["annotations"]["readOnlyHint"], tool.class == Class::Read, "{name}");
        assert_eq!(t["annotations"]["destructiveHint"], tool.class == Class::Destructive, "{name}");
        let risk =
            t["description"].as_str().unwrap().trim_end_matches('.').rsplit(". ").next().unwrap().to_string();
        match tool.class {
            Class::Read => assert_eq!(risk, "Changes nothing", "{name}"),
            Class::Change => assert!(risk.starts_with("Changes "), "{name}: {risk}"),
            Class::Destructive => assert!(risk.ends_with("is lost"), "{name}: {risk}"),
        }
    }
}

#[test]
fn arguments_become_requests() {
    let track = |id| ItemId { kind: Kind::Track, id };
    let cases = [
        ("control_playback", json!({"action": "previous"}), Request::Transport(Transport::Previous)),
        ("seek_playback", json!({"position_s": 42.5}), Request::Seek(42_500_000)),
        ("set_volume", json!({"level": 0.25}), Request::Volume(0.25)),
        ("set_play_mode", json!({"repeat": "one"}), Request::PlayMode(None, Some(Repeat::One))),
        ("get_queue", json!({}), Request::Queue(Page { offset: 0, limit: 25 })),
        ("get_queue", json!({"offset": 5, "limit": 200.0}), Request::Queue(Page { offset: 5, limit: 200 })),
        (
            "search_library",
            json!({"kind": "album", "query": " blue ", "limit": 3}),
            Request::Search(Kind::Album, "blue".into(), Page { offset: 0, limit: 3 }),
        ),
        (
            "add_to_queue",
            json!({"item_ids": ["t1", "a2"], "position": "next"}),
            Request::QueueAdd(vec![track(1), ItemId { kind: Kind::Album, id: 2 }], true),
        ),
        (
            "add_to_queue",
            json!({"item_ids": ["r3", "v4"]}),
            Request::QueueAdd(
                vec![ItemId { kind: Kind::Artist, id: 3 }, ItemId { kind: Kind::Video, id: 4 }],
                false,
            ),
        ),
        (
            "remove_from_queue",
            json!({"entry_ids": ["q7", "q4294967295"]}),
            Request::QueueRemove(vec![7, u32::MAX]),
        ),
        ("play_items", json!({"item_ids": ["t1"]}), Request::PlayItems(vec![track(1)], 0)),
        ("create_playlist", json!({"name": " Mix "}), Request::PlaylistCreate("Mix".into(), vec![])),
        (
            "add_to_playlist",
            json!({"playlist_id": "p2", "item_ids": ["t9"]}),
            Request::PlaylistAdd(2, vec![track(9)]),
        ),
        ("choose_output", json!({"output_id": null}), Request::ChooseOutput(None)),
        ("choose_output", json!({"output_id": "x"}), Request::ChooseOutput(Some("x".into()))),
        (
            "change_settings",
            json!({"target_lufs": -20, "level_mode": "album"}),
            Request::ChangeSettings(SettingsChange {
                target_lufs: Some(-20),
                level_mode: Some(LevelMode::Album),
                ..Default::default()
            }),
        ),
        ("clear_queue", json!({}), Request::QueueClear),
    ];
    for chunk in cases.chunks(10) {
        let mut s = server(); // a fresh connection: the rate limit is not what is tested here
        for (tool, args, want) in chunk {
            let r = call(&mut s, tool, args.clone());
            assert_eq!(r["result"]["isError"], false, "{tool} {args}: {r}");
            assert_eq!(s.player().log.last(), Some(want), "{tool} {args}");
        }
    }
}

#[test]
fn results_are_text_and_the_same_json_with_long_tags_cut() {
    let mut s = server();
    let r = call(&mut s, "get_now_playing", json!({}));
    let v = &r["result"]["structuredContent"];
    assert_eq!(
        serde_json::from_str::<Value>(r["result"]["content"][0]["text"].as_str().unwrap()).unwrap(),
        *v
    );
    assert_eq!(r["result"]["resultType"], "complete");
    let title = v["item"]["title"].as_str().unwrap();
    assert!(title.chars().count() == 200 && title.ends_with('\u{2026}'));
    assert_eq!((&v["item"]["item_id"], &v["entry_id"]), (&json!("t12"), &json!("q4")));
    assert_eq!(
        (&v["item"]["artist"], &v["duration_s"]),
        (&Value::Null, &Value::Null),
        "unknown is null, not left out"
    );
    assert_eq!((&v["position_s"], &v["volume"]), (&json!(1.5), &json!(0.3)));
}

#[test]
fn refusals_are_tool_errors_not_protocol_errors() {
    let mut s = Server::new(Fake { refuse: true, ..Default::default() }, "1");
    let r = call(&mut s, "control_playback", json!({"action": "pause"}));
    assert_eq!(r["result"]["isError"], true);
    assert_eq!(r["result"]["content"][0]["text"], "unavailable: nothing is loaded");
    assert!(r["result"].get("structuredContent").is_none());
}

#[test]
fn unknown_tool_and_malformed_call_are_invalid_params() {
    let mut s = server();
    for (name, args) in
        [("nope", json!({})), ("play", json!({})), ("clear_queue", json!([1])), ("clear_queue", json!("x"))]
    {
        assert_eq!(call(&mut s, name, args.clone())["error"]["code"], code::INVALID_PARAMS, "{name} {args}");
    }
    let r = send(
        &mut s,
        &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"arguments":{{}},{META}}}}}"#),
    );
    assert_eq!(r["error"]["code"], code::INVALID_PARAMS);
    assert!(s.player().log.is_empty());
}

#[test]
fn bad_argument_values_never_reach_the_player() {
    let cases = [
        ("seek_playback", json!({"position_s": -1})),
        ("seek_playback", json!({"position_s": "10"})),
        ("set_volume", json!({"level": 1.5})),
        ("set_play_mode", json!({})),
        ("set_play_mode", json!({"repeat": "sometimes"})),
        ("add_to_queue", json!({})),
        ("add_to_queue", json!({"item_ids": []})),
        ("add_to_queue", json!({"item_ids": ["t1"], "path": "/b"})),
        ("add_to_queue", json!({"item_ids": ["/music/a.flac"]})),
        ("add_to_queue", json!({"item_ids": ["t01"]})),
        ("add_to_queue", json!({"item_ids": ["t4294967296"]})),
        ("add_to_queue", json!({"item_ids": vec!["t1"; 101]})),
        ("remove_from_queue", json!({"entry_ids": ["t1"]})),
        ("search_library", json!({"kind": "album", "query": "x", "limit": 0})),
        ("search_library", json!({"kind": "album", "query": "x", "limit": 201})),
        ("search_library", json!({"kind": "genre", "query": "x"})),
        ("search_library", json!({"kind": "album", "query": "  "})),
        ("create_playlist", json!({"name": "  "})),
        ("get_playlist", json!({"playlist_id": "2"})),
        ("choose_output", json!({})),
        ("change_settings", json!({})),
        ("change_settings", json!({"crossfade_secs": 11})),
        ("change_settings", json!({"library_roots": true})),
    ];
    for chunk in cases.chunks(12) {
        let mut s = server();
        for (name, args) in chunk {
            let r = call(&mut s, name, args.clone());
            assert_eq!(r["result"]["isError"], true, "{name} {args}");
            let text = r["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.starts_with("invalid arguments: "), "{text}");
        }
        assert!(s.player().log.is_empty(), "{:?}", s.player().log);
    }
}

#[test]
fn malformed_messages() {
    let mut s = server();
    assert_eq!(send(&mut s, "{not json")["error"]["code"], code::PARSE);
    assert_eq!(send(&mut s, "[1,2]")["error"]["code"], code::INVALID_REQUEST);
    assert_eq!(
        send(&mut s, r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#)["error"]["code"],
        code::INVALID_REQUEST
    );
    let r = send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"bogus","params":{{{META}}}}}"#));
    assert_eq!(r["error"]["code"], code::METHOD_NOT_FOUND);
    assert_eq!(
        send(&mut s, r#"{"jsonrpc":"2.0","id":5,"method":"ping"}"#)["result"],
        json!({"resultType": "complete"})
    );
    // A response from the client is ignored.
    assert!(s.handle_line(r#"{"jsonrpc":"2.0","id":5,"result":{}}"#).is_none());
}

#[test]
fn resources_list_and_read() {
    let mut s = server();
    let r =
        send(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":1,"method":"resources/list","params":{{{META}}}}}"#));
    assert_eq!(r["result"]["resources"].as_array().map(Vec::len), Some(4));
    let r = send(
        &mut s,
        &format!(
            r#"{{"jsonrpc":"2.0","id":2,"method":"resources/read","params":{{"uri":"rusty-wave://library/stats",{META}}}}}"#
        ),
    );
    let text = r["result"]["contents"][0]["text"].as_str().expect("invariant: text");
    assert_eq!(serde_json::from_str::<Value>(text).expect("invariant: json")["tracks"], 3);
    let r = send(
        &mut s,
        &format!(
            r#"{{"jsonrpc":"2.0","id":3,"method":"resources/read","params":{{"uri":"file:///etc/passwd",{META}}}}}"#
        ),
    );
    assert_eq!(r["error"]["code"], code::INVALID_PARAMS);
}

#[test]
fn tool_calls_are_rate_limited_per_connection() {
    let mut s = server();
    let t0 = std::time::Instant::now();
    let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"clear_queue","_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}}"#;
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
    assert!(
        s.handle_line_at(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#, t0)
            .is_some_and(|l| l.contains("result"))
    );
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
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"get_now_playing"}}"#,
    );
    let mut out = Vec::new();
    serve_stdio(&mut s, input.as_bytes(), &mut out).expect("invariant: in-memory io");
    let out = String::from_utf8(out).expect("invariant: utf8");
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(s.player().log, vec![Request::NowPlaying]);
}
