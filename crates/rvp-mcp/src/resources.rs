//! The resources: four fixed JSON documents, read through the same requests as the tools.
use crate::{Player, RpcErr, code, convert};
use rvp_app::control::{Page, Request};
use serde_json::{Value, json};

const ALL: &[(&str, &str, &str)] = &[
    ("rusty-wave://now-playing", "Now playing", "The current item, position and state"),
    ("rusty-wave://queue", "Queue", "The first 200 entries of the play queue"),
    ("rusty-wave://playlists", "Playlists", "The first 200 saved playlists"),
    ("rusty-wave://library/stats", "Library stats", "Track, album, artist and video counts"),
];
const PAGE: Page = Page { offset: 0, limit: 200 };

/// `resources/list` entries.
pub(crate) fn listing() -> Vec<Value> {
    ALL.iter()
        .map(|(uri, name, desc)| json!({"uri": uri, "name": name, "description": desc, "mimeType": "application/json"}))
        .collect()
}

/// `resources/read`.
pub(crate) fn read<P: Player>(p: &mut P, params: &Value) -> Result<Value, RpcErr> {
    let bad = |m: String| (code::INVALID_PARAMS, m, None);
    let uri = params["uri"].as_str().ok_or_else(|| bad("`uri` must be a string".into()))?;
    let request = match uri {
        "rusty-wave://now-playing" => Request::NowPlaying,
        "rusty-wave://queue" => Request::Queue(PAGE),
        "rusty-wave://playlists" => Request::Playlists(PAGE),
        "rusty-wave://library/stats" => Request::LibraryStats,
        _ => return Err(bad(format!("unknown resource: {uri}"))),
    };
    let reply = p.control(request).map_err(|e| (code::INTERNAL, e.to_string(), None))?;
    let text = convert::reply("", reply).to_string();
    Ok(json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": text}]}))
}
