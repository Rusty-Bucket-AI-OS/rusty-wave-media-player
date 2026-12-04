//! Rusty Wave's Model Context Protocol server: JSON-RPC 2.0 dispatch for the MCP methods an agent needs to control the
//! desktop player. Transport-free: [`Server::handle_line`] takes one JSON-RPC message and returns the reply line (or
//! `None` for a notification); [`serve_stdio`] wraps it as the newline-delimited stdio transport.
//!
//! Dual-era (see `docs/planning/mcp-server.md`): legacy clients open with `initialize` (2025-11-25 and earlier),
//! modern clients send `io.modelcontextprotocol/protocolVersion` in every request's `_meta` (2026-07-28) and may call
//! `server/discover`. Desktop-only, std; the core and UI crates never depend on it.

#![forbid(unsafe_code)]

mod player;
mod tools;

pub use player::{Item, PResult, Player, PlayerError, QueueAt, Repeat, SearchKind};

use serde_json::{Value, json};

/// The modern revision this server speaks per request.
pub const MODERN_VERSION: &str = "2026-07-28";
/// Legacy (handshake) revisions accepted in `initialize`, newest first.
pub const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18"];
/// Settings an agent may read and write: the fields of the app's audio settings (`rvp_core::settings::AudioSettings`,
/// stored under `settings/audio`), with the same names. Values: `crossfade`, `auto_level`, `echo_skip` booleans;
/// `crossfade_secs` 2..=10; `target_lufs` -23..=-10; `level_mode` "track" or "album".
pub const SETTINGS_ALLOWLIST: &[&str] =
    &["crossfade", "crossfade_secs", "auto_level", "target_lufs", "level_mode", "echo_skip"];

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const SERVER_NAME: &str = "rusty-wave";
const INSTRUCTIONS: &str = "Controls the Rusty Wave media player: transport, queue, library search, playlists.";

/// JSON-RPC error codes used here.
pub mod code {
    /// Invalid JSON.
    pub const PARSE: i64 = -32700;
    /// Not a valid JSON-RPC request.
    pub const INVALID_REQUEST: i64 = -32600;
    /// Unknown method.
    pub const METHOD_NOT_FOUND: i64 = -32601;
    /// Bad parameters (unknown tool, schema violation).
    pub const INVALID_PARAMS: i64 = -32602;
    /// MCP `UnsupportedProtocolVersionError`.
    pub const UNSUPPORTED_VERSION: i64 = -32022;
}

/// Tool calls allowed in a burst per connection.
pub const RATE_BURST: f64 = 20.0;
/// Tool calls refilled per second per connection (sustained rate).
pub const RATE_PER_SEC: f64 = 10.0;

/// One MCP connection's state over a [`Player`].
pub struct Server<P: Player> {
    player: P,
    version: String,
    legacy: Option<String>,
    tokens: f64,
    last: Option<std::time::Instant>,
}

impl<P: Player> Server<P> {
    /// A server for one connection. `version` is the app version reported as `serverInfo.version`.
    pub fn new(player: P, version: &str) -> Self {
        Self { player, version: version.into(), legacy: None, tokens: RATE_BURST, last: None }
    }

    /// Like [`Self::handle_line`] at a given time (the rate limiter's clock; tests pass their own instants).
    pub fn handle_line_at(&mut self, line: &str, now: std::time::Instant) -> Option<String> {
        if let Some(last) = self.last {
            let dt = now.saturating_duration_since(last).as_secs_f64();
            self.tokens = (self.tokens + dt * RATE_PER_SEC).min(RATE_BURST);
        }
        self.last = Some(now);
        self.process(line)
    }

    /// Spend one tool-call token; false when the connection is over its rate.
    fn take_token(&mut self) -> bool {
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// The player, for the host and for tests.
    pub fn player(&self) -> &P {
        &self.player
    }

    /// Handle one JSON-RPC message (one line); returns the reply, or `None` for notifications and responses.
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        self.handle_line_at(line, std::time::Instant::now())
    }

    fn process(&mut self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => return Some(error(Value::Null, code::PARSE, &format!("parse error: {e}"), None)),
        };
        let reply = self.handle(msg)?;
        Some(reply)
    }

    fn handle(&mut self, msg: Value) -> Option<String> {
        let Some(obj) = msg.as_object() else {
            return Some(error(Value::Null, code::INVALID_REQUEST, "expected a JSON-RPC object", None));
        };
        let id = obj.get("id").cloned();
        let method = obj.get("method").and_then(Value::as_str);
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || method.is_none() {
            // A response to us (we send no requests) or garbage: ignore responses, reject the rest.
            if id.is_some() && method.is_none() && (obj.contains_key("result") || obj.contains_key("error")) {
                return None;
            }
            return Some(error(id.unwrap_or(Value::Null), code::INVALID_REQUEST, "not a JSON-RPC 2.0 request", None));
        }
        let method = method.unwrap_or_default();
        let params = obj.get("params").cloned().unwrap_or_else(|| json!({}));
        let Some(id) = id else {
            // Notifications (`notifications/initialized`, cancellations) need no reply.
            return None;
        };
        Some(match self.dispatch(method, &params) {
            Ok(mut result) => {
                // 2026-07-28 results carry `resultType`; legacy clients ignore the extra field. `initialize` is
                // legacy-only, so it keeps its exact legacy shape.
                if method != "initialize"
                    && let Some(o) = result.as_object_mut()
                {
                    o.entry("resultType").or_insert_with(|| json!("complete"));
                }
                serde_json::to_string(&json!({"jsonrpc": "2.0", "id": id, "result": result})).unwrap_or_default()
            }
            Err((c, m, data)) => error(id, c, &m, data),
        })
    }

    fn dispatch(&mut self, method: &str, params: &Value) -> Result<Value, (i64, String, Option<Value>)> {
        if method == "initialize" {
            return self.initialize(params);
        }
        if method != "ping" {
            self.check_version(params)?;
        }
        match method {
            "ping" => Ok(json!({})),
            "server/discover" => Ok(json!({
                "resultType": "complete",
                "supportedVersions": supported(),
                "capabilities": capabilities(),
                "_meta": {"io.modelcontextprotocol/serverInfo": self.server_info()},
                "instructions": INSTRUCTIONS,
            })),
            "tools/list" => Ok(json!({"tools": tools::list()})),
            "tools/call" if !self.take_token() => Ok(json!({
                "content": [{"type": "text", "text": "rate limited: too many tool calls, retry in a moment"}],
                "isError": true,
            })),
            "tools/call" => tools::call(&mut self.player, params),
            "resources/list" => Ok(json!({"resources": tools::resources()})),
            "resources/read" => tools::read_resource(&self.player, params),
            _ => Err((code::METHOD_NOT_FOUND, format!("method not found: {method}"), None)),
        }
    }

    fn initialize(&mut self, params: &Value) -> Result<Value, (i64, String, Option<Value>)> {
        let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
        // Legacy negotiation: answer with the asked version when supported, else our newest legacy one.
        let chosen = LEGACY_VERSIONS.iter().find(|v| **v == asked).unwrap_or(&LEGACY_VERSIONS[0]);
        self.legacy = Some((*chosen).to_string());
        Ok(json!({
            "protocolVersion": chosen,
            "capabilities": capabilities(),
            "serverInfo": self.server_info(),
            "instructions": INSTRUCTIONS,
        }))
    }

    /// Modern requests must name a supported version in `_meta`; a legacy session (after `initialize`) needs none.
    fn check_version(&self, params: &Value) -> Result<(), (i64, String, Option<Value>)> {
        let asked = params.get("_meta").and_then(|m| m.get(META_VERSION)).and_then(Value::as_str);
        match asked {
            Some(v) if v == MODERN_VERSION || LEGACY_VERSIONS.contains(&v) => Ok(()),
            None if self.legacy.is_some() => Ok(()),
            other => Err((
                code::UNSUPPORTED_VERSION,
                "Unsupported protocol version".into(),
                Some(json!({"supported": supported(), "requested": other.unwrap_or("")})),
            )),
        }
    }

    fn server_info(&self) -> Value {
        json!({"name": SERVER_NAME, "version": self.version})
    }
}

fn supported() -> Vec<&'static str> {
    let mut v = vec![MODERN_VERSION];
    v.extend_from_slice(LEGACY_VERSIONS);
    v
}

fn capabilities() -> Value {
    json!({"tools": {}, "resources": {}})
}

fn error(id: Value, code: i64, message: &str, data: Option<Value>) -> String {
    let mut err = json!({"code": code, "message": message});
    if let Some(d) = data {
        err["data"] = d;
    }
    serde_json::to_string(&json!({"jsonrpc": "2.0", "id": id, "error": err})).unwrap_or_default()
}

/// Serve newline-delimited JSON-RPC over the given reader and writer (stdin and stdout for `rusty-wave --mcp`) until
/// end of input. Each reply is one line, flushed.
pub fn serve_stdio<P: Player>(
    server: &mut Server<P>,
    input: impl std::io::BufRead,
    mut output: impl std::io::Write,
) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(reply) = server.handle_line(&line) {
            writeln!(output, "{reply}")?;
            output.flush()?;
        }
    }
    Ok(())
}
