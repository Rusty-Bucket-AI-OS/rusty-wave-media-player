//! Between a tool's JSON and the app's [`Request`] and [`Reply`]. Ids become opaque strings here and nowhere else.
use crate::tools::DEFAULT_LIMIT;
use rvp_app::control::*;
use rvp_core::{AudioSettings, LevelMode};
use rvp_player::Repeat;
use serde_json::{Value, json};

/// Longest text taken from a tag, characters: a file can claim any length.
const MAX_TEXT: usize = 200;

fn kind_tag(k: Kind) -> (&'static str, &'static str) {
    match k {
        Kind::Track => ("t", "track"),
        Kind::Album => ("a", "album"),
        Kind::Artist => ("r", "artist"),
        Kind::Video => ("v", "video"),
    }
}

const KINDS: [Kind; 4] = [Kind::Track, Kind::Album, Kind::Artist, Kind::Video];

fn number(prefix: &str, s: &str) -> Option<u32> {
    let n = s.strip_prefix(prefix)?;
    // Only the form we write: no sign, no leading zeros.
    n.parse().ok().filter(|v: &u32| v.to_string() == n)
}

fn item_id(s: &str) -> Result<ItemId, String> {
    KINDS
        .into_iter()
        .find_map(|kind| number(kind_tag(kind).0, s).map(|id| ItemId { kind, id }))
        .ok_or_else(|| format!("`{s}` is not an item_id from a result"))
}

fn texts(v: &Value) -> impl Iterator<Item = &str> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str)
}

fn items(args: &Value) -> Result<Vec<ItemId>, String> {
    texts(&args["item_ids"]).map(item_id).collect()
}

fn count(v: &Value, default: u64) -> usize {
    // 25.0 is an integer too; the schema has checked the range.
    v.as_f64().map_or(default, |f| f as u64) as usize
}

fn playlist_id(args: &Value) -> Result<u32, String> {
    let s = args["playlist_id"].as_str().unwrap_or_default();
    number("p", s).ok_or_else(|| format!("`{s}` is not a playlist_id from a result"))
}

/// The request behind a tool call whose arguments fit the tool's schema.
pub(crate) fn request(tool: &str, args: &Value) -> Result<Request, String> {
    let page = Page { offset: count(&args["offset"], 0), limit: count(&args["limit"], DEFAULT_LIMIT) };
    let text = |k: &str| args[k].as_str().unwrap_or_default().trim().to_string();
    let flag = |k: &str| args[k].as_bool();
    Ok(match tool {
        "get_now_playing" => Request::NowPlaying,
        "get_queue" => Request::Queue(page),
        "search_library" => {
            let kind =
                KINDS.into_iter().find(|k| args["kind"] == kind_tag(*k).1).ok_or("`kind` is not known")?;
            match text("query") {
                q if q.is_empty() => return Err("`query` must not be blank".into()),
                q => Request::Search(kind, q, page),
            }
        }
        "list_playlists" => Request::Playlists(page),
        "get_playlist" => Request::Playlist(playlist_id(args)?, page),
        "list_outputs" => Request::Outputs,
        "get_settings" => Request::Settings,
        "control_playback" => Request::Transport(match text("action").as_str() {
            "play" => Transport::Play,
            "pause" => Transport::Pause,
            "toggle" => Transport::Toggle,
            "next" => Transport::Next,
            _ => Transport::Previous,
        }),
        "seek_playback" => Request::Seek((args["position_s"].as_f64().unwrap_or(0.0) * 1e6) as i64),
        "set_volume" => Request::Volume(args["level"].as_f64().unwrap_or(0.0) as f32),
        "set_play_mode" => Request::PlayMode(
            flag("shuffle"),
            args["repeat"].as_str().map(|r| match r {
                "all" => Repeat::All,
                "one" => Repeat::One,
                _ => Repeat::Off,
            }),
        ),
        "add_to_queue" => Request::QueueAdd(items(args)?, args["position"] == "next"),
        "remove_from_queue" => Request::QueueRemove(
            texts(&args["entry_ids"])
                .map(|s| number("q", s).ok_or_else(|| format!("`{s}` is not an entry_id from a result")))
                .collect::<Result<_, _>>()?,
        ),
        "create_playlist" => match text("name") {
            n if n.is_empty() => return Err("`name` must not be blank".into()),
            n => Request::PlaylistCreate(n, items(args)?),
        },
        "add_to_playlist" => Request::PlaylistAdd(playlist_id(args)?, items(args)?),
        "choose_output" => Request::ChooseOutput(args["output_id"].as_str().map(str::to_string)),
        "change_settings" => Request::ChangeSettings(SettingsChange {
            crossfade: flag("crossfade"),
            crossfade_secs: args["crossfade_secs"].as_f64().map(|n| n as u8),
            auto_level: flag("auto_level"),
            target_lufs: args["target_lufs"].as_f64().map(|n| n as i8),
            level_mode: args["level_mode"].as_str().map(|m| match m {
                "album" => LevelMode::Album,
                _ => LevelMode::Track,
            }),
            echo_skip: flag("echo_skip"),
        }),
        "play_items" => Request::PlayItems(items(args)?, count(&args["start_index"], 0)),
        "clear_queue" => Request::QueueClear,
        _ => return Err(format!("no request for `{tool}`")),
    })
}

fn cut(s: &str) -> String {
    if s.chars().count() <= MAX_TEXT {
        return s.to_string();
    }
    s.chars().take(MAX_TEXT - 1).chain(['\u{2026}']).collect()
}

/// Microseconds as seconds, to the millisecond.
fn secs(us: i64) -> f64 {
    (us / 1000) as f64 / 1000.0
}

fn item(i: &ItemInfo) -> Value {
    json!({
        "item_id": i.id.map(|i| format!("{}{}", kind_tag(i.kind).0, i.id)), "kind": kind_tag(i.kind).1,
        "title": cut(&i.title), "artist": i.artist.as_deref().map(cut), "album": i.album.as_deref().map(cut),
        "duration_s": i.duration_us.map(secs), "is_available": i.available,
    })
}

fn items_json(all: &[ItemInfo]) -> Vec<Value> {
    all.iter().map(item).collect()
}

fn entry(id: u32) -> String {
    format!("q{id}")
}

fn now_playing(n: &NowPlaying) -> Value {
    let state = match n.state {
        State::Stopped => "stopped",
        State::Buffering => "buffering",
        State::Playing => "playing",
        State::Paused => "paused",
    };
    let repeat = match n.repeat {
        Repeat::Off => "off",
        Repeat::All => "all",
        Repeat::One => "one",
    };
    json!({
        "state": state, "item": n.item.as_ref().map(item), "entry_id": n.entry.map(entry),
        "position_s": secs(n.position_us), "duration_s": n.duration_us.map(secs),
        // f32 to the nearest thousandth: 0.3, not 0.30000001192092896.
        "volume": (f64::from(n.volume) * 1000.0).round() / 1000.0, "shuffle": n.shuffle, "repeat": repeat,
    })
}

fn settings(s: &AudioSettings) -> Value {
    let mode = match s.level_mode {
        LevelMode::Track => "track",
        LevelMode::Album => "album",
    };
    json!({"crossfade": s.crossfade, "crossfade_secs": s.crossfade_secs, "auto_level": s.auto_level,
        "target_lufs": s.target_lufs, "level_mode": mode, "echo_skip": s.echo_skip})
}

/// The structured result of a tool.
pub(crate) fn reply(tool: &str, r: Reply) -> Value {
    let list = |p: &PlaylistInfo| json!({"playlist_id": format!("p{}", p.id), "name": cut(&p.name)});
    match r {
        Reply::NowPlaying(n) => now_playing(&n),
        Reply::Queue(entries, current, total) => {
            let all: Vec<Value> =
                entries.iter().map(|(id, i)| json!({"entry_id": entry(*id), "item": item(i)})).collect();
            json!({"entries": all, "current_entry_id": current.map(entry), "total": total})
        }
        Reply::Items(all, total) => json!({"items": items_json(&all), "total": total}),
        Reply::Playlists(all, total) => {
            let all: Vec<Value> = all
                .iter()
                .map(|p| {
                    let mut v = list(p);
                    v["item_count"] = json!(p.items);
                    v["duration_s"] = json!(secs(p.duration_us));
                    v
                })
                .collect();
            json!({"playlists": all, "total": total})
        }
        Reply::Playlist(p, items) => {
            let mut v = list(&p);
            v["items"] = json!(items_json(&items));
            v["total"] = json!(p.items);
            v
        }
        Reply::PlaylistChanged(p) => {
            let mut v = list(&p);
            v["item_count"] = json!(p.items);
            v
        }
        Reply::Outputs(devices, chosen) => {
            let all: Vec<Value> = devices
                .iter()
                .map(|d| json!({"output_id": d.id, "name": cut(&d.name), "is_default": d.is_default, "in_use": d.in_use}))
                .collect();
            let chosen =
                chosen.map(|c| json!({"output_id": c.id, "name": cut(&c.name), "is_present": c.present}));
            json!({"outputs": all, "chosen": chosen})
        }
        Reply::Settings(s) => settings(&s),
        Reply::LibraryStats([t, a, r, v]) => json!({"tracks": t, "albums": a, "artists": r, "videos": v}),
        Reply::Added(ids, total) => {
            json!({"entry_ids": ids.into_iter().map(entry).collect::<Vec<_>>(), "total": total})
        }
        Reply::Removed(_, total) if tool == "clear_queue" => json!({"total": total}),
        Reply::Removed(removed, total) => json!({"removed": removed, "total": total}),
    }
}
