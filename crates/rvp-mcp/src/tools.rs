//! The tool and resource tables and their argument checking. Arguments are validated here, before the player sees
//! them; see [`call`] for which failures are protocol errors and which are tool results with `isError: true`.

use serde_json::{Value, json};

use crate::{Item, Player, PlayerError, QueueAt, Repeat, SETTINGS_ALLOWLIST, SearchKind, code};

type RpcErr = (i64, String, Option<Value>);

/// Largest search result page an agent may ask for.
const MAX_SEARCH_LIMIT: u64 = 200;
const DEFAULT_SEARCH_LIMIT: u64 = 25;

fn obj(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required, "additionalProperties": false})
}

fn item_props() -> Value {
    json!({
        "id": {"type": "string", "description": "Library id from search, queue or playlist results"},
        "path": {"type": "string", "description": "Absolute local file path"}
    })
}

/// Every tool: name, description, input schema.
pub(crate) fn list() -> Vec<Value> {
    let none = || obj(json!({}), &[]);
    let t = |name: &str, desc: &str, schema: Value| json!({"name": name, "description": desc, "inputSchema": schema});
    vec![
        t("play", "Start or resume playback", none()),
        t("pause", "Pause playback", none()),
        t("toggle", "Toggle play and pause", none()),
        t("next", "Play the next queue item", none()),
        t("prev", "Play the previous queue item", none()),
        t("seek", "Seek to a position", obj(json!({"seconds": {"type": "number", "minimum": 0}}), &["seconds"])),
        t("volume", "Set the volume", obj(json!({"level": {"type": "number", "minimum": 0, "maximum": 1}}), &["level"])),
        t("shuffle", "Turn shuffle on or off", obj(json!({"on": {"type": "boolean"}}), &["on"])),
        t("repeat", "Set repeat", obj(json!({"mode": {"type": "string", "enum": ["off", "all", "one"]}}), &["mode"])),
        t("now_playing", "The current item, position, state, volume, shuffle and repeat", none()),
        t("queue_get", "The play queue and the current index", none()),
        t("queue_add", "Add a track or file to the end of the queue", obj(item_props(), &[])),
        t("queue_play_next", "Add a track or file right after the current item", obj(item_props(), &[])),
        t("queue_remove", "Remove a queue entry", obj(json!({"index": {"type": "integer", "minimum": 0}}), &["index"])),
        t("queue_clear", "Empty the queue", none()),
        t(
            "library_search",
            "Search the library for tracks, albums, artists or videos",
            obj(
                json!({
                    "kind": {"type": "string", "enum": ["track", "album", "artist", "video"]},
                    "query": {"type": "string"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": MAX_SEARCH_LIMIT}
                }),
                &["kind", "query"],
            ),
        ),
        t("play_item", "Replace the queue with a track or file and play it", obj(item_props(), &[])),
        t("playlists_list", "All playlists", none()),
        t("playlist_get", "One playlist with its items", obj(json!({"id": {"type": "string"}}), &["id"])),
        t("playlist_create", "Create a playlist", obj(json!({"name": {"type": "string", "minLength": 1}}), &["name"])),
        t(
            "playlist_add",
            "Append a track or file to a playlist",
            obj(
                json!({"playlist": {"type": "string"}, "id": {"type": "string"}, "path": {"type": "string"}}),
                &["playlist"],
            ),
        ),
        t(
            "settings_get",
            "Read a setting from the allowlist",
            obj(json!({"key": {"type": "string", "enum": SETTINGS_ALLOWLIST}}), &["key"]),
        ),
        t(
            "settings_set",
            "Write a setting from the allowlist",
            obj(json!({"key": {"type": "string", "enum": SETTINGS_ALLOWLIST}, "value": {}}), &["key", "value"]),
        ),
    ]
}

fn bad(msg: impl Into<String>) -> RpcErr {
    (code::INVALID_PARAMS, msg.into(), None)
}

fn num(args: &Value, key: &str) -> Result<f64, RpcErr> {
    args.get(key).and_then(Value::as_f64).filter(|v| v.is_finite()).ok_or_else(|| bad(format!("`{key}` must be a number")))
}

fn text(args: &Value, key: &str) -> Result<String, RpcErr> {
    args.get(key).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| bad(format!("`{key}` must be a string")))
}

fn item(args: &Value) -> Result<Item, RpcErr> {
    match (args.get("id").and_then(Value::as_str), args.get("path").and_then(Value::as_str)) {
        (Some(id), None) if !id.is_empty() => Ok(Item::Id(id.into())),
        (None, Some(p)) if p.starts_with('/') || p.get(1..3) == Some(":\\") => Ok(Item::Path(p.into())),
        (None, Some(_)) => Err(bad("`path` must be absolute")),
        _ => Err(bad("give exactly one of `id` or `path`")),
    }
}

fn setting_key(args: &Value) -> Result<String, RpcErr> {
    let key = text(args, "key")?;
    if SETTINGS_ALLOWLIST.contains(&key.as_str()) { Ok(key) } else { Err(bad(format!("setting `{key}` is not allowed"))) }
}

fn ok_text(v: Value) -> Value {
    let text = if v.is_null() { "ok".to_string() } else { v.to_string() };
    let mut r = json!({"content": [{"type": "text", "text": text}], "isError": false});
    if v.is_object() {
        r["structuredContent"] = v;
    }
    r
}

fn tool_error(msg: &str) -> Value {
    json!({"content": [{"type": "text", "text": msg}], "isError": true})
}

/// `tools/call`. Per the 2026-07-28 tools page: an unknown tool or a malformed request (no `name`, `arguments` not an
/// object) is a protocol error (-32602); a bad argument value or a player refusal is a tool result with
/// `isError: true`, so the model can correct itself.
pub(crate) fn call<P: Player>(p: &mut P, params: &Value) -> Result<Value, RpcErr> {
    let name = params.get("name").and_then(Value::as_str).ok_or_else(|| bad("`name` must be a string"))?;
    let empty = json!({});
    let args = params.get("arguments").unwrap_or(&empty);
    if !args.is_object() {
        return Err(bad("`arguments` must be an object"));
    }
    if !list().iter().any(|t| t["name"] == name) {
        return Err(bad(format!("Unknown tool: {name}")));
    }
    Ok(match run(p, name, args) {
        Ok(Ok(v)) => ok_text(v),
        Ok(Err(e)) => tool_error(&e.to_string()),
        Err((_, m, _)) => tool_error(&format!("invalid arguments: {m}")),
    })
}

fn run<P: Player>(p: &mut P, name: &str, args: &Value) -> Result<Result<Value, PlayerError>, RpcErr> {
    let done = |r: Result<(), PlayerError>| r.map(|()| Value::Null);
    let out: Result<Value, PlayerError> = match name {
        "play" => done(p.play()),
        "pause" => done(p.pause()),
        "toggle" => done(p.toggle()),
        "next" => done(p.next()),
        "prev" => done(p.prev()),
        "seek" => {
            let s = num(args, "seconds")?;
            if s < 0.0 {
                return Err(bad("`seconds` must be >= 0"));
            }
            done(p.seek(s))
        }
        "volume" => {
            let v = num(args, "level")?;
            if !(0.0..=1.0).contains(&v) {
                return Err(bad("`level` must be 0..=1"));
            }
            done(p.set_volume(v))
        }
        "shuffle" => done(p.set_shuffle(args.get("on").and_then(Value::as_bool).ok_or_else(|| bad("`on` must be a boolean"))?)),
        "repeat" => {
            let mode = match text(args, "mode")?.as_str() {
                "off" => Repeat::Off,
                "all" => Repeat::All,
                "one" => Repeat::One,
                _ => return Err(bad("`mode` must be off, all or one")),
            };
            done(p.set_repeat(mode))
        }
        "now_playing" => p.now_playing(),
        "queue_get" => p.queue(),
        "queue_add" => done(p.queue_add(item(args)?, QueueAt::End)),
        "queue_play_next" => done(p.queue_add(item(args)?, QueueAt::Next)),
        "queue_remove" => {
            let i = args.get("index").and_then(Value::as_u64).ok_or_else(|| bad("`index` must be a non-negative integer"))?;
            done(p.queue_remove(usize::try_from(i).map_err(|_| bad("`index` too large"))?))
        }
        "queue_clear" => done(p.queue_clear()),
        "library_search" => {
            let kind = match text(args, "kind")?.as_str() {
                "track" => SearchKind::Track,
                "album" => SearchKind::Album,
                "artist" => SearchKind::Artist,
                "video" => SearchKind::Video,
                _ => return Err(bad("`kind` must be track, album, artist or video")),
            };
            let limit = match args.get("limit") {
                None => DEFAULT_SEARCH_LIMIT,
                Some(l) => l.as_u64().filter(|l| (1..=MAX_SEARCH_LIMIT).contains(l)).ok_or_else(|| bad("`limit` must be 1..=200"))?,
            };
            p.search(kind, &text(args, "query")?, limit as usize)
        }
        "play_item" => done(p.play_item(item(args)?)),
        "playlists_list" => p.playlists(),
        "playlist_get" => p.playlist(&text(args, "id")?),
        "playlist_create" => {
            let n = text(args, "name")?;
            if n.trim().is_empty() {
                return Err(bad("`name` must not be empty"));
            }
            p.playlist_create(n.trim()).map(|id| json!({"id": id}))
        }
        "playlist_add" => {
            let pl = text(args, "playlist")?;
            done(p.playlist_add(&pl, item(args)?))
        }
        "settings_get" => p.setting(&setting_key(args)?).map(|v| json!({"value": v})),
        "settings_set" => {
            let key = setting_key(args)?;
            let v = args.get("value").cloned().ok_or_else(|| bad("`value` is required"))?;
            done(p.set_setting(&key, v))
        }
        _ => return Err(bad(format!("Unknown tool: {name}"))),
    };
    Ok(out)
}

const RESOURCES: &[(&str, &str, &str)] = &[
    ("rusty-wave://now-playing", "Now playing", "The current item, position and state"),
    ("rusty-wave://queue", "Queue", "The play queue"),
    ("rusty-wave://playlists", "Playlists", "All playlists"),
    ("rusty-wave://library/stats", "Library stats", "Track, album, artist and video counts"),
];

/// `resources/list` entries.
pub(crate) fn resources() -> Vec<Value> {
    RESOURCES
        .iter()
        .map(|(uri, name, desc)| json!({"uri": uri, "name": name, "description": desc, "mimeType": "application/json"}))
        .collect()
}

/// `resources/read`.
pub(crate) fn read_resource<P: Player>(p: &P, params: &Value) -> Result<Value, RpcErr> {
    let uri = params.get("uri").and_then(Value::as_str).ok_or_else(|| bad("`uri` must be a string"))?;
    let v = match uri {
        "rusty-wave://now-playing" => p.now_playing(),
        "rusty-wave://queue" => p.queue(),
        "rusty-wave://playlists" => p.playlists(),
        "rusty-wave://library/stats" => p.library_stats(),
        _ => return Err(bad(format!("unknown resource: {uri}"))),
    }
    .map_err(|e| (code::INVALID_PARAMS, e.to_string(), None))?;
    Ok(json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": v.to_string()}]}))
}
