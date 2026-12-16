//! Remote control: what a program (an AI agent over MCP, see `docs/planning/mcp-server.md`) can ask the running player to do, and what it
//! gets back. Plain values: no JSON, no transport and no host, so every adapter shares [`App::control`](crate::App::control).
//!
//! Nothing here carries a file path, in either direction. A request is carried out whole or refused whole.
use alloc::string::String;
use alloc::vec::Vec;
use rvp_core::{LevelMode, Timestamp};
use rvp_player::Repeat;

mod run;

/// Most tracks one request may put into the queue or a playlist (an artist can stand for many).
pub const MAX_TRACKS: usize = 1000;

/// What kind of thing an item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A song.
    Track,
    /// An album: its songs in album order.
    Album,
    /// An artist: the songs of their albums.
    Artist,
    /// A video.
    Video,
}

/// Something in the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemId {
    /// What it is.
    pub kind: Kind,
    /// Its library id.
    pub id: u32,
}

/// A part of a list: the first entry wanted and how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Entries to skip.
    pub offset: usize,
    /// Most entries to return.
    pub limit: usize,
}

impl Page {
    fn of<T, U>(self, all: &[T], f: impl FnMut(&T) -> U) -> Vec<U> {
        all.iter().skip(self.offset).take(self.limit).map(f).collect()
    }
}

/// A transport command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Play, or go on.
    Play,
    /// Pause.
    Pause,
    /// The other of the two.
    Toggle,
    /// The next queue entry.
    Next,
    /// The previous one, or the start of this one when it has played for a while.
    Previous,
}

/// Which settings to change; `None` leaves one as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SettingsChange {
    /// Fade between songs.
    pub crossfade: Option<bool>,
    /// Length of the fade, seconds.
    pub crossfade_secs: Option<u8>,
    /// Bring everything to one loudness.
    pub auto_level: Option<bool>,
    /// That loudness, LUFS.
    pub target_lufs: Option<i8>,
    /// Per track or per album.
    pub level_mode: Option<LevelMode>,
    /// Echo out on skip.
    pub echo_skip: Option<bool>,
}

/// One thing to do or to tell.
#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    /// What is playing.
    NowPlaying,
    /// The queue, from the current entry on, in the order it will play.
    Queue(Page),
    /// Library items with every word of the text.
    Search(Kind, String, Page),
    /// The saved playlists.
    Playlists(Page),
    /// The entries of one.
    Playlist(u32, Page),
    /// The sound outputs.
    Outputs,
    /// The settings a request can change.
    Settings,
    /// How much is in the library.
    LibraryStats,
    /// Transport.
    Transport(Transport),
    /// Go to this position, microseconds.
    Seek(Timestamp),
    /// The volume, 0 to 1.
    Volume(f32),
    /// Shuffle and repeat; `None` leaves one as it is.
    PlayMode(Option<bool>, Option<Repeat>),
    /// Add to the end of the queue, or (`true`) right after the current entry. Starts nothing.
    QueueAdd(Vec<ItemId>, bool),
    /// Take these entries out of the queue.
    QueueRemove(Vec<u32>),
    /// Empty the queue. What is playing plays on to its end.
    QueueClear,
    /// Replace the queue and play, from the item at this index on.
    PlayItems(Vec<ItemId>, usize),
    /// A new playlist of these items.
    PlaylistCreate(String, Vec<ItemId>),
    /// Add to the end of a playlist.
    PlaylistAdd(u32, Vec<ItemId>),
    /// Play on the output with this id (`None`: the system's default).
    ChooseOutput(Option<String>),
    /// Change settings.
    ChangeSettings(SettingsChange),
}

/// Why a request was refused. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlError {
    /// There is no such item, entry, playlist or output.
    NotFound(String),
    /// The request makes no sense as it is.
    Invalid(String),
    /// It cannot be done now, or not here.
    Unavailable(String),
}

impl core::fmt::Display for ControlError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotFound(m) => write!(f, "not found: {m}"),
            Self::Invalid(m) => write!(f, "invalid: {m}"),
            Self::Unavailable(m) => write!(f, "unavailable: {m}"),
        }
    }
}

/// One item, described.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemInfo {
    /// Its id; `None` for a file that is not in the library (opened by hand, or a playlist entry that matches nothing).
    pub id: Option<ItemId>,
    /// What it is.
    pub kind: Kind,
    /// Title or name.
    pub title: String,
    /// Artist, if known.
    pub artist: Option<String>,
    /// Album, if known.
    pub album: Option<String>,
    /// Length, if known.
    pub duration_us: Option<Timestamp>,
    /// It can be played now (its folder is connected).
    pub available: bool,
}

/// Play state, as a listener sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Nothing is loaded, or it could not be played.
    Stopped,
    /// Opening, or waiting for data.
    Buffering,
    /// Playing.
    Playing,
    /// Paused, or played to the end.
    Paused,
}

/// What is playing.
#[derive(Debug, Clone, PartialEq)]
pub struct NowPlaying {
    /// Play state.
    pub state: State,
    /// What is loaded.
    pub item: Option<ItemInfo>,
    /// Its queue entry.
    pub entry: Option<u32>,
    /// Position.
    pub position_us: Timestamp,
    /// Length, if known.
    pub duration_us: Option<Timestamp>,
    /// Volume, 0 to 1 (0 while muted).
    pub volume: f32,
    /// Shuffle is on.
    pub shuffle: bool,
    /// Repeat mode.
    pub repeat: Repeat,
}

/// A saved playlist, in short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaylistInfo {
    /// Its id.
    pub id: u32,
    /// Its name.
    pub name: String,
    /// Entries in it.
    pub items: usize,
    /// Sum of the lengths that are known.
    pub duration_us: Timestamp,
}

/// The output the listener chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenOutput {
    /// Its id.
    pub id: String,
    /// Its name.
    pub name: String,
    /// It is plugged in.
    pub present: bool,
}

/// What a request gets back. Lists carry the count before paging.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// To `NowPlaying` and everything that changes what is playing.
    NowPlaying(NowPlaying),
    /// To `Queue`: entries with their ids, the current entry, the count.
    Queue(Vec<(u32, ItemInfo)>, Option<u32>, usize),
    /// To `Search`.
    Items(Vec<ItemInfo>, usize),
    /// To `Playlists`.
    Playlists(Vec<PlaylistInfo>, usize),
    /// To `Playlist`.
    Playlist(PlaylistInfo, Vec<ItemInfo>),
    /// To `PlaylistCreate` and `PlaylistAdd`.
    PlaylistChanged(PlaylistInfo),
    /// To `Outputs` and `ChooseOutput`.
    Outputs(Vec<rvp_host::OutputDevice>, Option<ChosenOutput>),
    /// To `Settings` and `ChangeSettings`.
    Settings(rvp_core::AudioSettings),
    /// To `LibraryStats`: tracks, albums, artists, videos.
    LibraryStats([usize; 4]),
    /// To `QueueAdd`: the new entries and the length of the queue.
    Added(Vec<u32>, usize),
    /// To `QueueRemove` and `QueueClear`: how many went and the length of the queue.
    Removed(usize, usize),
}
