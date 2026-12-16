//! The tool table: every tool once, with its class and its input and output schemas. Our own server and the Rusty Bucket adapter both
//! use this table and [`call_tool`]; neither adds anything to it. Design: `docs/planning/mcp-server.md`, section 4.
use crate::{Player, convert, schema};
use serde_json::{Value, json};

/// What a tool does to the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// Changes nothing.
    Read,
    /// Changes something another call can put back.
    Change,
    /// Loses something.
    Destructive,
}

/// One tool.
#[derive(Debug, Clone)]
pub struct Tool {
    /// Its name, `verb_noun`.
    pub name: &'static str,
    /// What it does, for the agent; ends with its risk.
    pub description: &'static str,
    /// Its class.
    pub class: Class,
    /// JSON Schema of the arguments.
    pub input: Value,
    /// JSON Schema of the structured result.
    pub output: Value,
}

/// Largest page of a list.
const MAX_LIMIT: u64 = 200;
pub(crate) const DEFAULT_LIMIT: u64 = 25;

/// An object of these properties and no others; the ones named in `optional` may be left out.
fn obj(props: Value, optional: &[&str]) -> Value {
    let required: Vec<&String> = props
        .as_object()
        .into_iter()
        .flat_map(|o| o.keys())
        .filter(|k| !optional.contains(&k.as_str()))
        .collect();
    json!({"type": "object", "required": required, "additionalProperties": false, "properties": props})
}

fn or_null(schema: Value) -> Value {
    json!({"anyOf": [schema, {"type": "null"}]})
}

fn list(of: Value) -> Value {
    json!({"type": "array", "items": of})
}

fn count() -> Value {
    json!({"type": "integer", "minimum": 0})
}

fn id(what: &str) -> Value {
    json!({"type": "string", "minLength": 1, "maxLength": 200, "description": what})
}

fn ids(what: &str, min: u64) -> Value {
    json!({"type": "array", "items": {"type": "string"}, "minItems": min, "maxItems": 100, "description": what})
}

const ITEM_IDS: &str = "item_id values from a result. An album or artist stands for all its tracks";

/// Add the paging arguments to `props`.
fn paged(mut props: Value) -> Value {
    props["offset"] = json!({"type": "integer", "minimum": 0, "description": "Entries to skip (default 0)"});
    props["limit"] = json!({"type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "description": "Most entries to return (default 25)"});
    obj(props, &["offset", "limit"])
}

fn kinds() -> Value {
    json!({"type": "string", "enum": ["track", "album", "artist", "video"]})
}

fn item() -> Value {
    let text = json!({"type": ["string", "null"]});
    obj(
        json!({
            "item_id": {"type": ["string", "null"], "description": "null: not in the library, so no tool can take it"},
            "kind": kinds(), "title": {"type": "string"}, "artist": text, "album": text,
            "duration_s": {"type": ["number", "null"]},
            "is_available": {"type": "boolean", "description": "false: its folder is not connected"}
        }),
        &[],
    )
}

fn now_playing() -> Value {
    obj(
        json!({
            "state": {"type": "string", "enum": ["stopped", "buffering", "playing", "paused"]},
            "item": or_null(item()), "entry_id": {"type": ["string", "null"]},
            "position_s": {"type": "number"}, "duration_s": {"type": ["number", "null"]},
            "volume": {"type": "number", "minimum": 0, "maximum": 1},
            "shuffle": {"type": "boolean"}, "repeat": repeat()
        }),
        &[],
    )
}

fn repeat() -> Value {
    json!({"type": "string", "enum": ["off", "all", "one"]})
}

fn settings() -> Value {
    use rvp_core::settings::{CROSSFADE_MAX_SECS, CROSSFADE_MIN_SECS, TARGET_MAX_LUFS, TARGET_MIN_LUFS};
    json!({
        "crossfade": {"type": "boolean", "description": "Fade between songs"},
        "crossfade_secs": {"type": "integer", "minimum": CROSSFADE_MIN_SECS, "maximum": CROSSFADE_MAX_SECS},
        "auto_level": {"type": "boolean", "description": "Bring everything to the same loudness"},
        "target_lufs": {"type": "integer", "minimum": TARGET_MIN_LUFS, "maximum": TARGET_MAX_LUFS},
        "level_mode": {"type": "string", "enum": ["track", "album"]},
        "echo_skip": {"type": "boolean", "description": "A skipped song fades out in an echo"}
    })
}

fn outputs() -> Value {
    let name = json!({"type": "string"});
    let device = obj(
        json!({"output_id": name, "name": name, "is_default": {"type": "boolean"}, "in_use": {"type": "boolean"}}),
        &[],
    );
    let chosen = obj(json!({"output_id": name, "name": name, "is_present": {"type": "boolean"}}), &[]);
    obj(json!({"outputs": list(device), "chosen": or_null(chosen)}), &[])
}

fn playlist_changed() -> Value {
    obj(json!({"playlist_id": {"type": "string"}, "name": {"type": "string"}, "item_count": count()}), &[])
}

/// Every tool, in the order agents see them.
pub fn tools() -> Vec<Tool> {
    use Class::{Change, Destructive, Read};
    let t = |name, class, description, input, output| Tool { name, description, class, input, output };
    let none = || obj(json!({}), &[]);
    let name = json!({"type": "string", "minLength": 1, "maxLength": 200});
    let entry = obj(json!({"entry_id": {"type": "string"}, "item": item()}), &[]);
    let playlist = obj(
        json!({"playlist_id": {"type": "string"}, "name": {"type": "string"}, "item_count": count(), "duration_s": {"type": "number"}}),
        &[],
    );
    let mut change = obj(
        settings(),
        &["crossfade", "crossfade_secs", "auto_level", "target_lufs", "level_mode", "echo_skip"],
    );
    change["minProperties"] = json!(1);
    let mut mode = obj(json!({"shuffle": {"type": "boolean"}, "repeat": repeat()}), &["shuffle", "repeat"]);
    mode["minProperties"] = json!(1);
    vec![
        t(
            "get_now_playing",
            Read,
            "What is playing, with position, volume, shuffle and repeat. Changes nothing.",
            none(),
            now_playing(),
        ),
        t(
            "get_queue",
            Read,
            "The queue in the order it will play, starting with the current entry. Changes nothing.",
            paged(json!({})),
            obj(
                json!({"entries": list(entry), "current_entry_id": {"type": ["string", "null"]}, "total": count()}),
                &[],
            ),
        ),
        t(
            "search_library",
            Read,
            "Find tracks, albums, artists or videos that contain every word of the query. Changes nothing.",
            paged(json!({"kind": kinds(), "query": name})),
            obj(json!({"items": list(item()), "total": count()}), &[]),
        ),
        t(
            "list_playlists",
            Read,
            "The saved playlists. Changes nothing.",
            paged(json!({})),
            obj(json!({"playlists": list(playlist), "total": count()}), &[]),
        ),
        t(
            "get_playlist",
            Read,
            "The items of one saved playlist. Changes nothing.",
            paged(json!({"playlist_id": id("From list_playlists")})),
            obj(
                json!({"playlist_id": {"type": "string"}, "name": {"type": "string"}, "items": list(item()), "total": count()}),
                &[],
            ),
        ),
        t(
            "list_outputs",
            Read,
            "The sound outputs, and the one chosen (null: the system default). Changes nothing.",
            none(),
            outputs(),
        ),
        t("get_settings", Read, "The audio settings. Changes nothing.", none(), obj(settings(), &[])),
        t(
            "control_playback",
            Change,
            "Play, pause, toggle, or go to the next or previous queue entry. Changes what is heard.",
            obj(
                json!({"action": {"type": "string", "enum": ["play", "pause", "toggle", "next", "previous"]}}),
                &[],
            ),
            now_playing(),
        ),
        t(
            "seek_playback",
            Change,
            "Go to a position in the current item. Changes what is heard.",
            obj(json!({"position_s": {"type": "number", "minimum": 0}}), &[]),
            now_playing(),
        ),
        t(
            "set_volume",
            Change,
            "Set the player's volume, 0 to 1. Changes how loud it is.",
            obj(json!({"level": {"type": "number", "minimum": 0, "maximum": 1}}), &[]),
            now_playing(),
        ),
        t(
            "set_play_mode",
            Change,
            "Set shuffle, repeat or both. Changes the order of the queue.",
            mode,
            now_playing(),
        ),
        t(
            "add_to_queue",
            Change,
            "Add items to the end of the queue, or right after the current entry. Starts nothing. Changes the queue.",
            obj(
                json!({"item_ids": ids(ITEM_IDS, 1), "position": {"type": "string", "enum": ["end", "next"]}}),
                &["position"],
            ),
            obj(json!({"entry_ids": list(json!({"type": "string"})), "total": count()}), &[]),
        ),
        t(
            "remove_from_queue",
            Change,
            "Take entries out of the queue. Removing the current one goes on to the next. Changes the queue.",
            obj(json!({"entry_ids": ids("entry_id values from get_queue", 1)}), &[]),
            obj(json!({"removed": count(), "total": count()}), &[]),
        ),
        t(
            "create_playlist",
            Change,
            "Make a new saved playlist, empty or with items. Changes the library.",
            obj(json!({"name": name, "item_ids": ids(ITEM_IDS, 0)}), &["item_ids"]),
            playlist_changed(),
        ),
        t(
            "add_to_playlist",
            Change,
            "Add items to the end of a saved playlist. Changes the library.",
            obj(json!({"playlist_id": id("From list_playlists"), "item_ids": ids(ITEM_IDS, 1)}), &[]),
            playlist_changed(),
        ),
        t(
            "choose_output",
            Change,
            "Play on this sound output, or on the system default (null). Changes where sound is heard.",
            obj(json!({"output_id": or_null(id("From list_outputs"))}), &[]),
            outputs(),
        ),
        t(
            "change_settings",
            Change,
            "Change one or more audio settings. Changes how music sounds.",
            change,
            obj(settings(), &[]),
        ),
        t(
            "play_items",
            Destructive,
            "Replace the queue with these items and play. The old queue is lost.",
            obj(
                json!({
                    "item_ids": ids(ITEM_IDS, 1),
                    "start_index": {"type": "integer", "minimum": 0, "maximum": 99,
                        "description": "Which of item_ids to start with (default 0)"}
                }),
                &["start_index"],
            ),
            now_playing(),
        ),
        t(
            "clear_queue",
            Destructive,
            "Empty the queue; what is playing plays to its end. The queue is lost.",
            none(),
            obj(json!({"total": count()}), &[]),
        ),
    ]
}

/// A tool's answer: the structured result, or the reason it was refused (the agent reads it and can correct itself).
pub type ToolResult = Result<Value, String>;

/// Check the arguments against the tool's schema and run it. `None`: there is no such tool.
pub fn call_tool<P: Player>(player: &mut P, name: &str, args: &Value) -> Option<ToolResult> {
    let tool = tools().into_iter().find(|t| t.name == name)?;
    let mut run = || {
        schema::check(&tool.input, args).map_err(|e| format!("invalid arguments: {e}"))?;
        let request = convert::request(name, args).map_err(|e| format!("invalid arguments: {e}"))?;
        let reply = player.control(request).map_err(|e| e.to_string())?;
        Ok(convert::reply(name, reply))
    };
    Some(run())
}

/// `tools/list` entries.
pub(crate) fn listing() -> Vec<Value> {
    tools()
        .into_iter()
        .map(|t| {
            json!({"name": t.name, "description": t.description, "inputSchema": t.input, "outputSchema": t.output,
                "annotations": {"readOnlyHint": t.class == Class::Read, "destructiveHint": t.class == Class::Destructive,
                    "openWorldHint": false}})
        })
        .collect()
}
