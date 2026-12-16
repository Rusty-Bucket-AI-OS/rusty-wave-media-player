//! Carrying out [`Request`]s on the running app, mostly with the same actions the keys and the buttons use.
use super::*;
use crate::App;
use alloc::format;
use alloc::string::ToString;
use rvp_core::settings::{CROSSFADE_MAX_SECS, CROSSFADE_MIN_SECS, TARGET_MAX_LUFS, TARGET_MIN_LUFS};
use rvp_host::{FrameSink, Host, TransportCommand};
use rvp_library::{Library, PlEntry, SavedPlaylist};
use rvp_player::playlist::Item;
use rvp_ui::{Action, Enqueue, MediaState};

type Result<T> = core::result::Result<T, ControlError>;

fn not_found(what: &str) -> ControlError {
    ControlError::NotFound(what.to_string())
}

fn unavailable(why: &str) -> ControlError {
    ControlError::Unavailable(why.to_string())
}

fn text(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

fn length(us: Timestamp) -> Option<Timestamp> {
    (us > 0).then_some(us)
}

/// The last part of a path: the rest never leaves the app.
fn base(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The songs an item stands for.
fn tracks_of(lib: &Library, i: ItemId) -> Option<Vec<u32>> {
    match i.kind {
        Kind::Track => lib.track(i.id).map(|t| alloc::vec![t.id]),
        Kind::Video => lib.video(i.id).map(|v| alloc::vec![v.id]),
        Kind::Album => lib.album(i.id).map(|a| a.tracks.clone()),
        Kind::Artist => {
            lib.artist(i.id).map(|a| a.albums.iter().flat_map(|&n| lib.albums()[n].tracks.clone()).collect())
        }
    }
}

/// What the host opens a track or video with (empty while its folder is away).
fn source_of(lib: &Library, id: u32) -> &str {
    lib.track(id).map(|t| t.src.as_str()).or_else(|| lib.video(id).map(|v| v.src.as_str())).unwrap_or("")
}

fn media_info(lib: &Library, id: u32) -> Option<ItemInfo> {
    if let Some(t) = lib.track(id) {
        return Some(ItemInfo {
            id: Some(ItemId { kind: Kind::Track, id }),
            kind: Kind::Track,
            title: t.display_title().to_string(),
            artist: text(&t.artist),
            album: text(&t.album),
            duration_us: length(t.duration_us),
            available: !t.src.is_empty(),
        });
    }
    lib.video(id).map(|v| ItemInfo {
        id: Some(ItemId { kind: Kind::Video, id }),
        kind: Kind::Video,
        title: v.display_title().to_string(),
        artist: None,
        album: None,
        duration_us: length(v.duration_us),
        available: !v.src.is_empty(),
    })
}

/// Something that is not in the library, by its display name (never a path).
fn stranger(name: &str, available: bool) -> ItemInfo {
    let kind = if rvp_library::is_video_name(name) { Kind::Video } else { Kind::Track };
    ItemInfo {
        id: None,
        kind,
        title: name.to_string(),
        artist: None,
        album: None,
        duration_us: None,
        available,
    }
}

fn queue_info(lib: &Library, i: &Item) -> ItemInfo {
    i.track.and_then(|t| media_info(lib, t)).unwrap_or_else(|| stranger(&i.name, !i.source.is_empty()))
}

fn entry_info(lib: &Library, e: &PlEntry) -> ItemInfo {
    e.track.and_then(|t| media_info(lib, t)).unwrap_or_else(|| {
        let mut i = stranger(base(&e.path), false);
        if let Some(t) = &e.title {
            i.title = t.clone();
        }
        i.duration_us = e.seconds.filter(|s| *s > 0.0).map(|s| (s * 1e6) as Timestamp);
        i
    })
}

fn group_info(lib: &Library, id: ItemId) -> Option<ItemInfo> {
    let tracks = tracks_of(lib, id)?;
    let us = tracks.iter().filter_map(|&t| lib.track(t)).map(|t| t.duration_us).sum();
    let (title, artist) = match id.kind {
        Kind::Album => lib.album(id.id).map(|a| (a.title.clone(), text(&a.artist)))?,
        _ => lib.artist(id.id).map(|a| (a.name.clone(), None))?,
    };
    Some(ItemInfo {
        id: Some(id),
        kind: id.kind,
        title,
        artist,
        album: None,
        duration_us: length(us),
        available: tracks.iter().any(|&t| !source_of(lib, t).is_empty()),
    })
}

fn search(lib: &Library, kind: Kind, query: &str, page: Page) -> Reply {
    let r = lib.search(query);
    let (total, items) = match kind {
        Kind::Track => (r.tracks.len(), page.of(&r.tracks, |&t| media_info(lib, t))),
        Kind::Video => (r.videos.len(), page.of(&r.videos, |&v| media_info(lib, v))),
        Kind::Album => (
            r.albums.len(),
            page.of(&r.albums, |&n| group_info(lib, ItemId { kind, id: lib.albums()[n].id })),
        ),
        Kind::Artist => (
            r.artists.len(),
            page.of(&r.artists, |&n| group_info(lib, ItemId { kind, id: lib.artists()[n].id })),
        ),
    };
    Reply::Items(items.into_iter().flatten().collect(), total)
}

fn playlist_info(lib: &Library, p: &SavedPlaylist) -> PlaylistInfo {
    PlaylistInfo {
        id: p.id,
        name: p.name.clone(),
        items: p.entries.len(),
        duration_us: lib.playlist_duration(p).0,
    }
}

impl App {
    /// Carry out one request, between two ticks. A refused one has changed nothing.
    pub fn control<H>(&mut self, host: &mut H, request: Request) -> Result<Reply>
    where
        H: Host<Video = FrameSink>,
        H::Source: 'static,
    {
        let now = host.clock().now_us();
        self.refresh_model(now);
        let lib = &self.lib.lib;
        match request {
            Request::NowPlaying => Ok(self.now_playing_info()),
            Request::Queue(page) => {
                let view = self.playlist.play_view();
                let items = page.of(&view, |&id| self.playlist.get(id).map(|i| (id, queue_info(lib, i))));
                Ok(Reply::Queue(
                    items.into_iter().flatten().collect(),
                    self.playlist.current_id(),
                    view.len(),
                ))
            }
            Request::Search(kind, query, page) => Ok(search(lib, kind, &query, page)),
            Request::Playlists(page) => {
                let all = lib.playlists();
                Ok(Reply::Playlists(page.of(all, |p| playlist_info(lib, p)), all.len()))
            }
            Request::Playlist(id, page) => {
                let p = lib.playlist(id).ok_or_else(|| not_found("that playlist"))?;
                Ok(Reply::Playlist(playlist_info(lib, p), page.of(&p.entries, |e| entry_info(lib, e))))
            }
            Request::Settings => Ok(Reply::Settings(self.settings)),
            Request::LibraryStats => {
                let videos = lib.all_videos().iter().filter(|v| !v.unreadable).count();
                let tracks = lib.all_tracks().iter().filter(|t| !t.unreadable).count();
                Ok(Reply::LibraryStats([tracks, lib.albums().len(), lib.artists().len(), videos]))
            }
            Request::Outputs => self.outputs_info(host),
            Request::ChooseOutput(id) => {
                self.output_by_id(host, id.as_deref())?;
                self.outputs_info(host)
            }
            Request::ChangeSettings(c) => self.change_settings(host, c),
            Request::QueueAdd(items, next) => self.queue_add(&items, next),
            Request::QueueRemove(ids) => self.queue_remove(host, &ids, now),
            Request::QueueClear => {
                let n = self.playlist.len();
                self.apply(host, Action::ClearPlaylist, now);
                Ok(Reply::Removed(n, self.playlist.len()))
            }
            Request::PlaylistCreate(name, items) => {
                let tracks = self.expand(&items)?;
                let id = self.lib.lib.create_playlist(&name);
                self.add_to(host, id, &tracks)
            }
            Request::PlaylistAdd(id, items) => {
                lib.playlist(id).ok_or_else(|| not_found("that playlist"))?;
                let tracks = self.expand(&items)?;
                self.add_to(host, id, &tracks)
            }
            Request::Transport(_)
            | Request::Seek(_)
            | Request::Volume(_)
            | Request::PlayMode(..)
            | Request::PlayItems(..) => {
                let target = if let Request::Seek(us) = request { Some(us) } else { None };
                self.playback(host, request, now)?;
                self.refresh_model(now);
                if let Some(us) = target {
                    // The session gets there on its next tick: say where it is going.
                    self.model.position_us = Self::clamp_pos(us, self.model.duration_us);
                }
                Ok(self.now_playing_info())
            }
        }
    }

    /// The requests that are answered with what is playing afterwards.
    fn playback<H>(&mut self, host: &mut H, request: Request, now: Timestamp) -> Result<()>
    where
        H: Host<Video = FrameSink>,
        H::Source: 'static,
    {
        match request {
            Request::Transport(t) => return self.transport(host, t, now),
            Request::Seek(us) => {
                if self.session.is_none() || self.model.duration_us.is_none() {
                    return Err(unavailable("nothing is loaded that can be sought in"));
                }
                self.run_command(host, TransportCommand::SeekTo(us), now);
            }
            Request::Volume(v) => self.apply(host, Action::SetVolume(v), now),
            Request::PlayMode(shuffle, repeat) => {
                if shuffle.is_some_and(|on| on != self.playlist.shuffle()) {
                    self.apply(host, Action::ToggleShuffle, now);
                }
                if let Some(r) = repeat.filter(|r| *r != self.playlist.repeat()) {
                    self.playlist.set_repeat(r);
                    self.requeue();
                }
            }
            Request::PlayItems(items, first) => {
                if first >= items.len() {
                    return Err(ControlError::Invalid("start_index is past the last item".into()));
                }
                let tracks = self.expand_playable(&items)?;
                let skip = self.expand(&items[..first])?.len();
                self.queue_tracks(host, &tracks, Enqueue::Now, skip, now);
            }
            _ => {}
        }
        Ok(())
    }

    fn transport<H>(&mut self, host: &mut H, t: Transport, now: Timestamp) -> Result<()>
    where
        H: Host<Video = FrameSink>,
        H::Source: 'static,
    {
        let loaded = self.session.is_some() && self.model.state != MediaState::Failed;
        let command = match t {
            // A queue that was only filled so far: begin it.
            Transport::Play | Transport::Toggle if !loaded => {
                let first = self.playlist.current_id().or_else(|| self.playlist.play_view().first().copied());
                let id = first.ok_or_else(|| unavailable("the queue is empty"))?;
                self.play_item(host, id, true);
                return Ok(());
            }
            Transport::Next if !self.playlist.can_next() => {
                return Err(unavailable("this is the end of the queue"));
            }
            _ if !loaded => return Err(unavailable("nothing is loaded")),
            Transport::Play => TransportCommand::Play,
            Transport::Pause => TransportCommand::Pause,
            Transport::Toggle => TransportCommand::Toggle,
            Transport::Next => TransportCommand::Next,
            Transport::Previous => TransportCommand::Prev,
        };
        self.run_command(host, command, now);
        Ok(())
    }

    fn now_playing_info(&self) -> Reply {
        let m = &self.model;
        let state = match m.state {
            MediaState::Idle | MediaState::Failed => State::Stopped,
            MediaState::Opening | MediaState::Buffering => State::Buffering,
            MediaState::Playing => State::Playing,
            MediaState::Paused | MediaState::Ended => State::Paused,
        };
        let current = self.playlist.current();
        let item = match current {
            Some(i) => Some(queue_info(&self.lib.lib, i)),
            // The queue was cleared under what still plays.
            None => self.session.as_ref().map(|s| {
                let tags = s.metadata();
                let mut i = stranger(&self.title, true);
                i.title = tags.title.unwrap_or(i.title);
                (i.artist, i.album) = (tags.artist, tags.album);
                i.duration_us = m.duration_us;
                i
            }),
        };
        Reply::NowPlaying(NowPlaying {
            state,
            item,
            entry: current.map(|i| i.id),
            position_us: m.position_us,
            duration_us: m.duration_us,
            volume: if self.muted { 0.0 } else { self.volume },
            shuffle: self.playlist.shuffle(),
            repeat: self.playlist.repeat(),
        })
    }

    /// The tracks and videos the items stand for, in order; all of them, or an error.
    fn expand(&self, items: &[ItemId]) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        for (n, i) in items.iter().enumerate() {
            let t = tracks_of(&self.lib.lib, *i).ok_or_else(|| not_found(&format!("item {}", n + 1)))?;
            out.extend(t);
            if out.len() > MAX_TRACKS {
                return Err(ControlError::Invalid(format!("more than {MAX_TRACKS} tracks at once")));
            }
        }
        Ok(out)
    }

    /// The same for the queue, where every one has to be reachable.
    fn expand_playable(&self, items: &[ItemId]) -> Result<Vec<u32>> {
        let ids = self.expand(items)?;
        match ids.iter().filter(|&&t| source_of(&self.lib.lib, t).is_empty()).count() {
            0 => Ok(ids),
            n => {
                Err(unavailable(&format!("{n} of {} files are in a folder that is not connected", ids.len())))
            }
        }
    }

    fn queue_add(&mut self, items: &[ItemId], next: bool) -> Result<Reply> {
        let ids = self.expand_playable(items)?;
        let mut entries = Vec::with_capacity(ids.len());
        for id in ids {
            let title = media_info(&self.lib.lib, id).map(|i| i.title).unwrap_or_default();
            let src = source_of(&self.lib.lib, id);
            entries.push(if next {
                self.playlist.insert_next(&title, src, Some(id))
            } else {
                self.playlist.add_track(&title, src, Some(id))
            });
        }
        self.requeue();
        Ok(Reply::Added(entries, self.playlist.len()))
    }

    fn queue_remove<H>(&mut self, host: &mut H, ids: &[u32], now: Timestamp) -> Result<Reply>
    where
        H: Host<Video = FrameSink>,
        H::Source: 'static,
    {
        if ids.iter().any(|&i| self.playlist.get(i).is_none()) {
            return Err(not_found("one of the queue entries"));
        }
        let before = self.playlist.len();
        // The current one last: the player moves on once, to something that stays.
        let current = self.playlist.current_id();
        for &id in ids.iter().filter(|i| Some(**i) != current) {
            self.apply(host, Action::RemoveItem(id), now);
        }
        if let Some(c) = current.filter(|c| ids.contains(c)) {
            self.apply(host, Action::RemoveItem(c), now);
        }
        Ok(Reply::Removed(before - self.playlist.len(), self.playlist.len()))
    }

    fn add_to<H>(&mut self, host: &mut H, id: u32, tracks: &[u32]) -> Result<Reply>
    where
        H: Host<Video = FrameSink>,
    {
        self.lib.lib.playlist_add(id, tracks);
        self.lib_save_playlists(host);
        let lib = &self.lib.lib;
        let p = lib.playlist(id).ok_or_else(|| not_found("that playlist"))?;
        Ok(Reply::PlaylistChanged(playlist_info(lib, p)))
    }

    fn change_settings<H>(&mut self, host: &mut H, c: SettingsChange) -> Result<Reply>
    where
        H: Host<Video = FrameSink>,
    {
        if c.crossfade_secs.is_some_and(|s| !(CROSSFADE_MIN_SECS..=CROSSFADE_MAX_SECS).contains(&s))
            || c.target_lufs.is_some_and(|t| !(TARGET_MIN_LUFS..=TARGET_MAX_LUFS).contains(&t))
        {
            return Err(ControlError::Invalid("a number is out of its range".into()));
        }
        self.update_settings(host, |s| {
            s.crossfade = c.crossfade.unwrap_or(s.crossfade);
            s.crossfade_secs = c.crossfade_secs.unwrap_or(s.crossfade_secs);
            s.auto_level = c.auto_level.unwrap_or(s.auto_level);
            s.target_lufs = c.target_lufs.unwrap_or(s.target_lufs);
            s.level_mode = c.level_mode.unwrap_or(s.level_mode);
            s.echo_skip = c.echo_skip.unwrap_or(s.echo_skip);
        });
        Ok(Reply::Settings(self.settings))
    }

    fn outputs_info<H>(&mut self, host: &mut H) -> Result<Reply>
    where
        H: Host<Video = FrameSink>,
    {
        let none = || unavailable("this version of the app cannot choose an output: it follows the system's");
        let o = host.outputs().ok_or_else(none)?;
        let devices = o.list().map_err(|e| unavailable(&e.0))?;
        let chosen = o.chosen().map(|id| {
            let there = devices.iter().find(|d| d.id == id);
            let kept = &self.svc.settings;
            let name = match there {
                Some(d) => d.name.clone(),
                None if kept.output_id == id => kept.output_name.clone(),
                None => String::new(),
            };
            ChosenOutput { name, present: there.is_some(), id }
        });
        Ok(Reply::Outputs(devices, chosen))
    }

    fn output_by_id<H>(&mut self, host: &mut H, id: Option<&str>) -> Result<()>
    where
        H: Host<Video = FrameSink>,
    {
        let Reply::Outputs(devices, _) = self.outputs_info(host)? else { return Ok(()) };
        if id.is_some_and(|id| devices.iter().all(|d| d.id != id)) {
            return Err(not_found("that output"));
        }
        if let Some(Err(e)) = host.outputs().map(|o| o.choose(id)) {
            return Err(unavailable(&e.0));
        }
        self.read_outputs(host);
        Ok(())
    }
}
