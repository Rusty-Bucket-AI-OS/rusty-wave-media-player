# MCP server: let AI agents control Rusty Wave (plan, protocol core built)

Back to the [docs index](../README.md). Related: [host API](../reference/host-api.md) (the now-playing and library
interfaces the server reads).

Owner: Rusty Wave coder · Status: protocol core in `crates/rvp-mcp`; desktop transport tools, socket and `--mcp` bridge behind the `mcp`
feature (2026-12-03); queue, library, playlists and settings not wired ·
Last updated: 2026-12-03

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

## 4. Tools

All arguments are validated in `rvp-mcp` before the player sees them (a bad value never reaches the player); seconds are numbers, volume is 0..=1.

| Tool | Arguments | Does |
| --- | --- | --- |
| `play`, `pause`, `toggle`, `next`, `prev` | none | Transport |
| `seek` | `seconds` >= 0 | Absolute seek |
| `volume` | `level` 0..=1 | Set the volume |
| `shuffle` | `on` bool | Shuffle |
| `repeat` | `mode` off/all/one | Repeat |
| `now_playing` | none | Item, position, duration, state, volume, shuffle, repeat |
| `queue_get` | none | Queue and current index |
| `queue_add`, `queue_play_next` | `id` or `path` | Enqueue at the end or next |
| `queue_remove` | `index` | Remove one entry |
| `queue_clear` | none | Empty the queue |
| `library_search` | `kind` track/album/artist/video, `query`, `limit` 1..=200 (25) | Search |
| `play_item` | `id` or `path` | Replace the queue and play |
| `playlists_list` | none | All playlists |
| `playlist_get` | `id` | One playlist |
| `playlist_create` | `name` | New playlist, returns `{id}` |
| `playlist_add` | `playlist`, `id` or `path` | Append |
| `settings_get`, `settings_set` | `key` (allowlist), `value` | Read/write a safe setting |

Settings allowlist: the app's audio settings, with their own field names (`rvp_core::settings::AudioSettings`, stored
under `settings/audio`): `crossfade` (bool), `crossfade_secs` (2..=10), `auto_level` (bool), `target_lufs`
(-23..=-10), `level_mode` (`track` or `album`), `echo_skip` (bool). Never exposed: library folders, update channel, signing keys, file associations, anything
that writes outside the app's data dir.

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
