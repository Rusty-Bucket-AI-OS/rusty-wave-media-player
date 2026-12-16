# MCP server: let AI agents control Rusty Wave (plan, protocol core built)

Back to the [docs index](../README.md). Related: [host API](../reference/host-api.md) (the now-playing and library
interfaces the server reads).

Owner: Rusty Wave coder · Status: protocol core in `crates/rvp-mcp`; desktop transport tools, socket and `--mcp` bridge behind the `mcp`
feature (2026-12-03); queue, library, playlists and settings not wired ·
Last updated: 2026-12-16

## 1. What it is

A [Model Context Protocol](https://modelcontextprotocol.io) server inside the desktop app, so an AI agent (Claude Code,
Claude Desktop, any MCP client) can play, pause, seek, queue, search the library and manage playlists. Desktop only.
The crate is `rvp-mcp` (std); `rvp-core`, `rvp-ui` and `rvp-app` never depend on it. Only `rvp-host-desktop` will.

## 2. Protocol version (checked against the spec, 2026-12-03)

Read on modelcontextprotocol.io on 2026-12-03:

- The current revision is **2026-07-28** ([specification](https://modelcontextprotocol.io/specification/latest)). It
  has **no `initialize` handshake**: every request carries `_meta["io.modelcontextprotocol/protocolVersion"]`
  (plus `clientInfo` and `clientCapabilities`), and servers **must** implement `server/discover`
  ([versioning](https://modelcontextprotocol.io/specification/2026-07-28/basic/lifecycle.md),
  [discover](https://modelcontextprotocol.io/specification/2026-07-28/server/discover.md)).
- An unsupported version is answered with `UnsupportedProtocolVersionError`, code **-32022**, `data: {supported: [...],
  requested: "..."}`.
- Revisions **2025-11-25 and earlier** are "legacy": they open with `initialize`. A server may be **dual-era**.

Rusty Wave is **dual-era**: most MCP clients in use today still send `initialize`.

| Client opens with | Behavior |
| --- | --- |
| `initialize` (`protocolVersion` 2025-11-25 or 2025-06-18) | Legacy session: reply `{protocolVersion, capabilities, serverInfo, instructions}`; later requests need no `_meta`. An unknown asked version gets our newest legacy one. |
| A request with `_meta` version 2026-07-28 (or a legacy version) | Served statelessly. |
| A request with neither | -32022 with the supported list. |
| `server/discover` | `{resultType: "complete", supportedVersions, capabilities, _meta: {serverInfo}, instructions}`. |

Also checked on the [tools page](https://modelcontextprotocol.io/specification/2026-07-28/server/tools.md):
`tools/list` returns `{resultType: "complete", tools: [{name, description, inputSchema}]}`; `tools/call` returns
`{resultType: "complete", content: [{type: "text", text}], isError, structuredContent?}`. The core adds
`resultType: "complete"` to every result except `initialize` (legacy clients ignore it). Not yet checked
*(verify)*: the `resources/list` and `resources/read` pages, pagination (`cursor`, `nextCursor`) and caching hints
(`ttlMs`, `cacheScope`), which the core does not send. The spec's `schema.ts` for 2026-07-28 is the reference.

## 3. Transports

1. **stdio** (built): `rusty-wave --mcp` reads newline-delimited JSON-RPC on stdin and writes one reply per line on
   stdout (`rvp_mcp::serve_stdio`). Logs go to stderr only. The `--mcp` process is a thin bridge:
   - if a Rusty Wave instance is running, it **attaches** to it over the local control socket (below) and forwards
     each call, so the agent drives the window the user sees;
   - otherwise it **starts headless** (no window, audio out, same library and settings) and serves from that.
2. **Local control socket** (to build): the running app listens on `$XDG_RUNTIME_DIR/rusty-wave/control.sock`
   (Unix socket, directory 0700, socket 0600; the app refuses to start the listener if the directory is not owned by
   the user). Windows: a named pipe `\\.\pipe\rusty-wave-<user SID>` with a DACL for the current user only. The same
   JSON-RPC lines go over it; the app side wraps its real player in `rvp_mcp::Player`.
3. **Streamable HTTP** (optional, later, off by default): bound to `127.0.0.1` only, a random port written to
   `$XDG_RUNTIME_DIR/rusty-wave/mcp-http.json` (0600) with a 256-bit random bearer token generated per app start.
   Every request needs `Authorization: Bearer <token>`; `Origin` headers other than none/loopback are rejected (DNS
   rebinding). The header and status details follow the spec's streamable-HTTP page *(verify before building)*.

## 4. Tools (design 2, agreed with Rusty Bucket 2026-12-16)

This replaces the tool names of the first version in `crates/rvp-mcp/src/tools.rs`. Our own server is being built to it; the Rusty Bucket
adapter comes later.

**Defined once.** `rvp-mcp` holds one table (name, description, class, input schema, output schema) and one handler per tool over
the `Player` trait. Two adapters use it and add nothing of their own:

| Where | Adapter | Name the agent sees |
| --- | --- | --- |
| Rusty Bucket | The table becomes the manifest's `[[mcp.tool]]` entries (a test compares the two); the `McpCall` event runs the handler | `app.rusty_wave.<tool>` |
| Anywhere else | Our own MCP server: `rusty-wave --mcp` and the control socket (section 3) | `<tool>` |

**Style** (Rusty Bucket's shared style): `verb_noun` names; every schema has `additionalProperties: false`; each description ends
with its risk; the result is text first, and the same JSON as `structuredContent`.

**Classes.** *Read* changes nothing. *Change* can be put back by another call. *Destructive* loses something. In Rusty Bucket, *Read*
is allowed by default, and the other two need the person's grant.

| Tool | Class | Input (`?` = optional) | Output |
| --- | --- | --- | --- |
| `get_now_playing` | Read | none | `NowPlaying` |
| `get_queue` | Read | `offset?`, `limit?` | `{entries: [{entry_id, item: Item}], current_entry_id: string or null, total}` |
| `search_library` | Read | `kind`: `track`, `album`, `artist` or `video`; `query`: 1 to 200 characters; `offset?`, `limit?` | `{items: [Item], total}` |
| `list_playlists` | Read | `offset?`, `limit?` | `{playlists: [{playlist_id, name, item_count, duration_s}], total}` |
| `get_playlist` | Read | `playlist_id`, `offset?`, `limit?` | `{playlist_id, name, items: [Item], total}` |
| `list_outputs` | Read | none | `{outputs: [{output_id, name, is_default, in_use}], chosen: {output_id, name, is_present} or null}` |
| `get_settings` | Read | none | `Settings` |
| `control_playback` | Change | `action`: `play`, `pause`, `toggle`, `next` or `previous` | `NowPlaying` |
| `seek_playback` | Change | `position_s`: number, 0 or more | `NowPlaying` |
| `set_volume` | Change | `level`: number, 0 to 1 | `NowPlaying` |
| `set_play_mode` | Change | `shuffle?`: boolean; `repeat?`: `off`, `all` or `one`; at least one | `NowPlaying` |
| `add_to_queue` | Change | `item_ids`: 1 to 100; `position?`: `end` (default) or `next` | `{entry_ids: [string], total}` |
| `remove_from_queue` | Change | `entry_ids`: 1 to 100 | `{removed, total}` |
| `create_playlist` | Change | `name`: 1 to 200 characters; `item_ids?`: up to 100 | `{playlist_id, name, item_count}` |
| `add_to_playlist` | Change | `playlist_id`; `item_ids`: 1 to 100 | `{playlist_id, name, item_count}` |
| `choose_output` | Change | `output_id`: string, or `null` for the system default | Same as `list_outputs` |
| `change_settings` | Change | Any keys of `Settings`, at least one | `Settings` |
| `play_items` | Destructive: replaces the queue | `item_ids`: 1 to 100; `start_index?` | `NowPlaying` |
| `clear_queue` | Destructive: empties the queue | none | `{total}` |

Shared shapes (a field that is unknown is `null`, never left out):

```json
{
  "Item": {
    "item_id": "string", "kind": "track | album | artist | video", "title": "string",
    "artist": "string | null", "album": "string | null", "duration_s": "number | null",
    "is_available": "boolean (false: its folder is not connected)"
  },
  "NowPlaying": {
    "state": "stopped | buffering | playing | paused", "item": "Item | null",
    "entry_id": "string | null", "position_s": "number", "duration_s": "number | null",
    "volume": "number 0..1", "shuffle": "boolean", "repeat": "off | all | one"
  },
  "Settings": {
    "crossfade": "boolean", "crossfade_secs": "number 2..10", "auto_level": "boolean",
    "target_lufs": "number -23..-10", "level_mode": "track | album", "echo_skip": "boolean"
  }
}
```

Rules the schemas cannot say:

- Every id is an opaque string: take it from a result, never build one. `entry_id` names one place in the queue (the same song can
  be queued twice) and stays right when the queue moves, which an index does not.
- `item_ids` takes tracks, videos, albums and artists; an album or artist stands for all its tracks in album order. At most 1,000
  tracks come out of one call, otherwise it is refused whole. One unknown id also refuses the call whole.
- `limit` is 1 to 200, 25 by default; `total` is the count before paging.
- A command is answered once the app has taken it, so `state` may still be `buffering`.

**Left out on purpose:** file paths (in and out), so no tool needs a file power in Rusty Bucket, and a path never reaches an agent;
deleting playlists, media or library folders; tag editing; updates; anything that runs a program.

**What changes from the first version:** `play`, `pause`, `toggle`, `next` and `prev` become `control_playback`; `shuffle` and
`repeat` become `set_play_mode`; `queue_add` and `queue_play_next` become `add_to_queue`; `play_item` becomes `play_items`; the
`path` argument goes; output schemas, `list_outputs` and `choose_output` are new.

**Agreed with Rusty Bucket (2026-12-16).** RB builds its side after its Phase 10; our adapter comes after that, against what RB
publishes.

1. `[[mcp.tool]]` gets an optional `outputSchema` and three classes: read, change and destructive. `play_items` and `clear_queue`
   stay destructive.
2. The `McpCall` event carries the call id, the tool name and the arguments as JSON bytes. The app answers with
   `mcp_reply(call_id, JSON content, is_error)`: at most 256 KiB, within 30 s.
3. The manifest field `mcp.name = "rusty_wave"` names the app, so the tools are `app.rusty_wave.<tool>`.
4. A call that starts the app starts it normally, with its window shown. Nothing plays until a tool asks for it.

## 5. Resources

`resources/list` and `resources/read` (JSON text): `rusty-wave://now-playing`, `rusty-wave://queue`,
`rusty-wave://playlists`, `rusty-wave://library/stats`. Subscriptions (`resources/subscribe`, update notifications)
come with the socket bridge.

## 6. Errors

| Case | Answer |
| --- | --- |
| Not JSON | -32700 |
| Not a JSON-RPC 2.0 request object | -32600 |
| Unknown method | -32601 |
| Unknown tool, `tools/call` without `name` or with non-object `arguments`, unknown resource | -32602 |
| Version missing or unsupported (no legacy session) | -32022 with `supported` and `requested` |
| A missing, wrong-type or out-of-range argument | Tool result with `isError: true`, text `invalid arguments: ...` (the spec's "tool execution error", so the model can fix it) |
| The player refuses (not found, nothing loaded) | Tool result with `isError: true` and the reason as text, so the agent can retry |

Notifications and responses from the client get no reply.

## 7. Security model

- **Local only.** No network listener by default; the socket is user-only (0600 in a 0700 dir); HTTP is opt-in,
  loopback, token, Origin-checked.
- **No arbitrary file access.** `path` arguments must be absolute; the host must check they exist and are a regular
  file with a supported media extension before playing, and never reads or returns file contents. Resource URIs are a
  fixed set: no `file://`.
- **Small, explicit surface.** Only the tools above; settings through an allowlist; nothing deletes media or library
  folders, changes updates, or runs programs.
- **Untrusted input.** Tag strings in results are data; agents must not treat them as instructions (stated in
  `instructions`). Bounded search limits.
- **Visible.** The app shows a small "Agent connected" indicator while a client is attached *(UI change: ask the
  user first)*.

## 8. Status and what is left

Done (2026-12-03): `rvp-mcp` crate: `Player` trait, dual-era JSON-RPC dispatch (`initialize`, `ping`,
`server/discover`, `tools/list`, `tools/call`, `resources/list`, `resources/read`), argument validation, stdio loop;
protocol tests against a fake player (`crates/rvp-mcp/tests/protocol.rs`). Rate limiting: a per-connection token
bucket on `tools/call` (burst `RATE_BURST` 20, refill `RATE_PER_SEC` 10/s; over it, a tool result with `isError` and
"rate limited"). Settings allowlist set to the real audio-settings names.

Done in `rvp-host-desktop` behind the `mcp` cargo feature (off by default; Unix only so far): `src/mcp.rs`.

- `McpLink` is one more `NowPlaying` (the host's `NowFanout` feeds the media controls and the MCP link alike and
  merges their commands), so agents see what the player reports and their transport commands go through the same
  path as the media keys.
- `AppPlayer` implements `rvp_mcp::Player`: play, pause, toggle, next, prev, seek, volume and `now_playing` work;
  the rest answer `isError` "not available over MCP in this build yet".
- The window starts a listener on `$XDG_RUNTIME_DIR/rusty-wave/control.sock` (dir 0700, socket 0600; a stale socket
  is replaced, a live one or a non-socket is left alone and MCP stays off).
- `rusty-wave --mcp` bridges stdin/stdout to that socket; with no running app it exits 1 with a message.

Left:

1. Shuffle, repeat, queue, library search, play by id/path, playlists, settings in `AppPlayer`: they need a command
   channel into `rvp-app` beyond `TransportCommand` (main-thread calls on the app state).
2. `--mcp` starting headless when no app is running; the Windows named pipe.
3. Resource subscriptions; optional streamable HTTP.
4. Verify the resources shapes against `schema.ts` (section 2).
5. The feature in release builds (`cargo xtask dist`), then user docs (how to add Rusty Wave to an MCP client).
