//! The player surface the MCP server drives. The desktop host implements [`Player`] over its running instance (or an
//! IPC client to it); tests implement it with a fake. Nothing here depends on the core or the UI crates, so they never
//! depend on this crate either.

use serde::Serialize;
use serde_json::Value;

/// Why a player operation failed. Mapped to an MCP tool result with `isError: true`, never to a protocol error, so the
/// agent sees the message and can correct itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerError {
    /// No track, album, playlist or setting with that id or name.
    NotFound(String),
    /// The value is out of range or not allowed (for example a setting outside the allowlist).
    Invalid(String),
    /// The player cannot do it right now (nothing loaded, instance gone).
    Unavailable(String),
}

impl core::fmt::Display for PlayerError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotFound(m) => write!(f, "not found: {m}"),
            Self::Invalid(m) => write!(f, "invalid: {m}"),
            Self::Unavailable(m) => write!(f, "unavailable: {m}"),
        }
    }
}

/// Repeat mode, as the agent names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    /// Stop at the end of the queue.
    Off,
    /// Repeat the whole queue.
    All,
    /// Repeat the current item.
    One,
}

/// What a library search looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchKind {
    /// Audio tracks.
    Track,
    /// Albums.
    Album,
    /// Artists.
    Artist,
    /// Videos.
    Video,
}

/// Where a queue addition goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueueAt {
    /// At the end of the queue.
    End,
    /// Right after the current item.
    Next,
}

/// Something to play or enqueue: a library id or a local file path. Paths are checked by the implementation (they
/// must exist and be a regular media file the user could open from the app).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    /// A library id as returned by search, queue or playlist results.
    Id(String),
    /// An absolute local file path.
    Path(String),
}

/// Result type of every player call.
pub type PResult<T> = Result<T, PlayerError>;

/// The controllable player. Query methods return JSON so the host decides the exact fields; the shapes are documented
/// in `docs/planning/mcp-server.md`. Positions and durations are seconds; volume is 0.0..=1.0.
pub trait Player {
    /// Start or resume playback.
    fn play(&mut self) -> PResult<()>;
    /// Pause playback.
    fn pause(&mut self) -> PResult<()>;
    /// Toggle play and pause.
    fn toggle(&mut self) -> PResult<()>;
    /// Next queue item.
    fn next(&mut self) -> PResult<()>;
    /// Previous queue item (or restart, as the app's own Previous does).
    fn prev(&mut self) -> PResult<()>;
    /// Seek to an absolute position in seconds.
    fn seek(&mut self, seconds: f64) -> PResult<()>;
    /// Set the volume, 0.0..=1.0 (already range-checked by the server).
    fn set_volume(&mut self, volume: f64) -> PResult<()>;
    /// Shuffle on or off.
    fn set_shuffle(&mut self, on: bool) -> PResult<()>;
    /// Set the repeat mode.
    fn set_repeat(&mut self, mode: Repeat) -> PResult<()>;
    /// The current item, position, duration, state, volume, shuffle and repeat.
    fn now_playing(&self) -> PResult<Value>;
    /// The queue, in order, with the current index.
    fn queue(&self) -> PResult<Value>;
    /// Add an item to the queue.
    fn queue_add(&mut self, item: Item, at: QueueAt) -> PResult<()>;
    /// Remove the queue entry at `index` (0-based).
    fn queue_remove(&mut self, index: usize) -> PResult<()>;
    /// Empty the queue.
    fn queue_clear(&mut self) -> PResult<()>;
    /// Replace the queue with this item and play it.
    fn play_item(&mut self, item: Item) -> PResult<()>;
    /// Search the library; at most `limit` results.
    fn search(&self, kind: SearchKind, query: &str, limit: usize) -> PResult<Value>;
    /// Library counts (tracks, albums, artists, videos).
    fn library_stats(&self) -> PResult<Value>;
    /// All playlists (id, name, item count).
    fn playlists(&self) -> PResult<Value>;
    /// One playlist with its items.
    fn playlist(&self, id: &str) -> PResult<Value>;
    /// Create a playlist; returns its id.
    fn playlist_create(&mut self, name: &str) -> PResult<String>;
    /// Append an item to a playlist.
    fn playlist_add(&mut self, id: &str, item: Item) -> PResult<()>;
    /// Read a setting. The server only passes keys from [`crate::SETTINGS_ALLOWLIST`].
    fn setting(&self, key: &str) -> PResult<Value>;
    /// Write a setting. The server only passes keys from [`crate::SETTINGS_ALLOWLIST`].
    fn set_setting(&mut self, key: &str, value: Value) -> PResult<()>;
}
