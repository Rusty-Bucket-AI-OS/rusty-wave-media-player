# MCP server: let AI agents control Rusty Wave (plan, protocol core built)

Back to the [docs index](../README.md). Related: [host API](../reference/host-api.md) (the now-playing and library
interfaces the server reads).

Owner: Rusty Wave coder · Status: all 19 tools work on the Linux desktop behind the `mcp` build feature (2026-12-16), which release builds
do not have yet; the Rusty Bucket adapter waits for Rusty Bucket ·
Last updated: 2026-12-16

## 1. What it is

A [Model Context Protocol](https://modelcontextprotocol.io) server inside the desktop app, so an AI agent (Claude Code,
Claude Desktop, any MCP client) can play, pause, seek, queue, search the library and manage playlists. Desktop only.
The crate is `rvp-mcp` (std). It builds on `rvp_app::control`, the typed requests and replies of the running app; `rvp-core`, `rvp-ui`
and `rvp-app` never depend on it. `rvp-host-desktop` does (feature `mcp`).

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

1. **stdio** (built): `rusty-wave --mcp` is a thin bridge: it attaches to the running app over the local control socket (below) and passes
   newline-delimited JSON-RPC both ways, so the agent drives the window the user sees. Logs go to stderr only. With no
   running app it answers the handshake, the lists and bad requests itself, and starts the app at the first valid `tools/call` (the
   user's decision, 2026-12-16: many clients start their servers with every session, so connecting must not open a window). It then
   repeats the handshake to the app, drops that answer and passes everything on. A `resources/read` uses a running app but does not
   start one. The app gets the options after `--mcp`, runs in its own process group and outlives the bridge; from an AppImage the bridge
   starts the AppImage file itself. If the app does not start, the call is a tool error with the reason and the next call tries again.
   When the app closes, the bridge ends. Two agents whose first calls come at the same moment can each start an app.
2. **Local control socket** (built, Unix): the running app listens on `$XDG_RUNTIME_DIR/rusty-wave/control.sock` (directory 0700, socket
   0600). Each connection has its own thread and MCP session; it hands one request at a time to the app's thread, which carries it out
   between two ticks. Left: a named pipe on Windows, `\\.\pipe\rusty-wave-<user SID>`, with a DACL for the current user only.
3. **Streamable HTTP** (optional, later, off by default): bound to `127.0.0.1` only, a random port written to
   `$XDG_RUNTIME_DIR/rusty-wave/mcp-http.json` (0600) with a 256-bit random bearer token generated per app start.
   Every request needs `Authorization: Bearer <token>`; `Origin` headers other than none/loopback are rejected (DNS
   rebinding). The header and status details follow the spec's streamable-HTTP page *(verify before building)*.

## 4. Tools (design 2, agreed with Rusty Bucket 2026-12-16)

The table is `rvp_mcp::tools()` in `crates/rvp-mcp/src/tools.rs`. Our own server is built to it; the Rusty Bucket adapter comes later.

**Defined once.** `rvp-mcp` holds one table (name, description, class, input schema, output schema) and one handler, `call_tool`, over
the `Player` trait (one method: carry out a `control::Request`). Two adapters use it and add nothing of their own:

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
| `get_playlist` | Read | `playlist_id`; `offset?`, `limit?` | `{playlist_id, name, items: [Item], total}` |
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
    "item_id": "string | null (a file outside the library)", "kind": "track | album | artist | video", "title": "string",
    "artist": "string | null", "album": "string | null", "duration_s": "number | null",
    "is_available": "boolean (false: its folder is not connected)"
  },
  "NowPlaying": {
    "state": "stopped | buffering | playing | paused", "item": "Item | null",
    "entry_id": "string | null", "position_s": "number", "duration_s": "number | null",
    "volume": "number 0..1", "shuffle": "boolean", "repeat": "off | all | one"
  },
  "Settings": {
    "crossfade": "boolean", "crossfade_secs": "integer 2..10", "auto_level": "boolean",
    "target_lufs": "integer -23..-10", "level_mode": "track | album", "echo_skip": "boolean"
  }
}
```

Rules the schemas cannot say:

- Every id is an opaque string: take it from a result, never build one. `entry_id` names one place in the queue (the same song can
  be queued twice) and stays right when the queue moves, which an index does not.
- `item_ids` takes tracks, videos, albums and artists; an album or artist stands for all its tracks in album order. At most 1,000
  tracks come out of one call, otherwise it is refused whole. One unknown id also refuses the call whole.
- `get_queue` starts with the current entry and lists what will play, as the queue view does; `total` counts the same list.
- `add_to_queue` starts nothing, also when the queue was empty: `control_playback` with `play` begins it. `clear_queue` lets what is
  playing play to its end.
- `start_index` counts in `item_ids`, not in the tracks an album stands for.
- The queue takes only files that can be played now: one in a folder that is not connected refuses the call. Playlists take them.
- Text from tags is cut at 200 characters.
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
- **No file access.** No tool takes or returns a path, and none reads a file's contents. A file outside the library shows only its name.
  Resource URIs are a fixed set: no `file://`.
- **Small, explicit surface.** Only the tools above; settings through an allowlist; nothing deletes media or library
  folders, changes updates, or runs programs.
- **Untrusted input.** Tag strings in results are data; agents must not treat them as instructions (stated in
  `instructions`). Bounded search limits.
- **Visible.** The window shows a small "Agent connected" sign at the top right (under the header in a narrow window) while a client is attached (the user's decision,
  2026-12-16). It fades with the controls over a video or the visualizer and is always there otherwise. A bridge attaches to a running
  app at once, so the sign means "can control", not "is doing something". The help page explains it.

## 8. Status and what is left

Done:

- `rvp_app::control` (2026-12-16): requests and replies as plain values, for every adapter. A request is carried out whole or refused whole.
- `rvp-mcp`: dual-era JSON-RPC dispatch (2026-12-03); the tool table with classes, input and output schemas, arguments checked against
  the same schema agents see, and the JSON mapping (2026-12-16). Rate limit: a token bucket per connection on `tools/call` (burst
  `RATE_BURST` 20, refill `RATE_PER_SEC` 10/s; over it, a tool result with `isError` and "rate limited").
- `rvp-host-desktop`, feature `mcp` (off by default, Unix): the socket, the `--mcp` bridge, and all 19 tools on the running app. `list_outputs`
  and `choose_output` need a sound server; without one (or with `--no-audio`) they answer "unavailable".

Tests: the protocol against a canned player (`crates/rvp-mcp/tests/protocol.rs`); every tool on the real app, each answer held to its
output schema (`crates/rvp-host-headless/tests/mcp_app.rs`); the real app, bridge and socket on a virtual display
(`crates/rvp-host-desktop/tests/mcp.rs`, run with `--features mcp`), attached to a running app and starting one.

Left:

1. The feature in release builds: the user decides for a release after rc9.5. Then user docs: how to add Rusty Wave to an MCP client.
   The Flatpak needs work first *(verify)*: a sandbox has its own runtime folder, and an app started by the bridge may end with it.
2. The Rusty Bucket adapter, against what Rusty Bucket publishes after its Phase 10.
3. The Windows named pipe; resource subscriptions; optional streamable HTTP.
4. Verify the resources shapes against `schema.ts` (section 2).
