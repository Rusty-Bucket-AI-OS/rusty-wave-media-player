//! Saved playlists: lists of library tracks and videos (and entries that could not be matched to one), with M3U, M3U8 and PLS import and
//! export. Entries that match nothing are kept and flagged as missing, never dropped.
use crate::fold::fold;
use crate::index::Library;
use crate::model::TrackId;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use rvp_player::listfile;

/// One entry of a saved playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct PlEntry {
    /// Where the file is: the path below its library root for a library track (the path as written in the playlist file
    /// for one that matched nothing).
    pub path: String,
    /// Title (`Artist - Title` for a library track unless the file said otherwise).
    pub title: Option<String>,
    /// Length in whole seconds.
    pub seconds: Option<f64>,
    /// The library item (a track or a video: one id space) it resolved to, if any. `None` means missing.
    pub track: Option<TrackId>,
}

/// A saved playlist.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedPlaylist {
    /// Stable id.
    pub id: u32,
    /// Name.
    pub name: String,
    /// Entries in play order.
    pub entries: Vec<PlEntry>,
}

impl SavedPlaylist {
    /// The tracks that resolved, in order (missing entries are skipped).
    pub fn track_ids(&self) -> Vec<TrackId> {
        self.entries.iter().filter_map(|e| e.track).collect()
    }

    /// How many entries match no library track.
    pub fn missing(&self) -> usize {
        self.entries.iter().filter(|e| e.track.is_none()).count()
    }
}

/// A playlist file format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListFormat {
    /// Extended M3U in UTF-8 (`.m3u8`, and `.m3u`).
    M3u8,
    /// PLS (`.pls`).
    Pls,
}

impl ListFormat {
    /// File extension to export with.
    pub fn extension(self) -> &'static str {
        match self {
            ListFormat::M3u8 => "m3u8",
            ListFormat::Pls => "pls",
        }
    }

    /// The format a file name suggests, if it names a playlist file.
    pub fn from_name(name: &str) -> Option<Self> {
        let n = name.to_ascii_lowercase();
        if n.ends_with(".m3u8") || n.ends_with(".m3u") {
            Some(ListFormat::M3u8)
        } else if n.ends_with(".pls") {
            Some(ListFormat::Pls)
        } else {
            None
        }
    }
}

/// `path` as components: `\` read as `/`, `file://` and percent escapes undone, `.` dropped, folded for comparison.
fn components(path: &str) -> Vec<String> {
    let p = if path.starts_with("file://") { listfile::resolve("", path) } else { path.to_string() };
    p.replace('\\', "/").split('/').filter(|c| !c.is_empty() && *c != ".").map(fold).collect()
}

fn whole_seconds(us: i64) -> Option<f64> {
    (us > 0).then(|| libm::floor((us as f64) / 1_000_000.0 + 0.5))
}

impl Library {
    /// The saved playlists, in the order they were made.
    pub fn playlists(&self) -> &[SavedPlaylist] {
        &self.playlists
    }

    /// The playlist with `id`.
    pub fn playlist(&self, id: u32) -> Option<&SavedPlaylist> {
        self.playlists.iter().find(|p| p.id == id)
    }

    fn playlist_mut(&mut self, id: u32) -> Option<&mut SavedPlaylist> {
        self.playlists_dirty = true;
        self.rev += 1;
        self.playlists.iter_mut().find(|p| p.id == id)
    }

    /// A new empty playlist.
    pub fn create_playlist(&mut self, name: &str) -> u32 {
        let id = self.next_playlist_id.max(1);
        self.next_playlist_id = id + 1;
        let name = if name.trim().is_empty() { "New playlist" } else { name.trim() };
        self.playlists.push(SavedPlaylist { id, name: name.to_string(), entries: Vec::new() });
        self.playlists_dirty = true;
        self.rev += 1;
        id
    }

    /// Delete a playlist.
    pub fn delete_playlist(&mut self, id: u32) {
        self.playlists.retain(|p| p.id != id);
        self.playlists_dirty = true;
        self.rev += 1;
    }

    /// Rename a playlist.
    pub fn rename_playlist(&mut self, id: u32, name: &str) {
        if let Some(p) = self.playlist_mut(id) {
            if !name.trim().is_empty() {
                p.name = name.trim().to_string();
            }
        }
    }

    /// The length of a playlist: the sum of the lengths that are known (the library's, else what the playlist file said), in microseconds, and
    /// how many entries have none.
    pub fn playlist_duration(&self, p: &SavedPlaylist) -> (i64, usize) {
        let (mut known, mut unknown) = (0i64, 0usize);
        for e in &p.entries {
            let lib = e
                .track
                .and_then(|t| self.track(t).map(|t| t.duration_us).or(self.video(t).map(|v| v.duration_us)))
                .filter(|d| *d > 0);
            match lib.or(e.seconds.filter(|s| *s > 0.0).map(|s| (s * 1_000_000.0) as i64)) {
                Some(d) => known += d,
                None => unknown += 1,
            }
        }
        (known, unknown)
    }

    /// Append entries as they are (a queue saved as a playlist: items that are not library tracks are kept by their path).
    pub fn playlist_add_entries(&mut self, id: u32, entries: Vec<PlEntry>) {
        if let Some(p) = self.playlist_mut(id) {
            p.entries.extend(entries);
        }
    }

    /// The entry for library item `id`: a track or a video (they share one id space).
    pub fn entry_for(&self, id: TrackId) -> Option<PlEntry> {
        if let Some(v) = self.video(id) {
            return Some(PlEntry {
                path: v.path.clone(),
                title: Some(v.display_title().to_string()),
                seconds: whole_seconds(v.duration_us),
                track: Some(id),
            });
        }
        let t = self.track(id)?;
        Some(PlEntry {
            path: t.path.clone(),
            title: Some(alloc::format!("{} - {}", t.display_artist(), t.display_title())),
            seconds: whole_seconds(t.duration_us),
            track: Some(id),
        })
    }

    /// Append tracks to a playlist.
    pub fn playlist_add(&mut self, id: u32, tracks: &[TrackId]) {
        let entries: Vec<PlEntry> = tracks.iter().filter_map(|&t| self.entry_for(t)).collect();
        if let Some(p) = self.playlist_mut(id) {
            p.entries.extend(entries);
        }
    }

    /// Remove the entry at `index`.
    pub fn playlist_remove(&mut self, id: u32, index: usize) {
        if let Some(p) = self.playlist_mut(id) {
            if index < p.entries.len() {
                p.entries.remove(index);
            }
        }
    }

    /// Move the entry at `index` by `delta` places.
    pub fn playlist_move(&mut self, id: u32, index: usize, delta: i32) {
        if let Some(p) = self.playlist_mut(id) {
            if index < p.entries.len() {
                let to = (index as i32 + delta).clamp(0, p.entries.len() as i32 - 1) as usize;
                let e = p.entries.remove(index);
                p.entries.insert(to, e);
            }
        }
    }

    /// Move the entries at `indices` as one block, in their order, to right before the entry at `before` (the length: to the end).
    /// Returns where the block begins now, if there was anything to move.
    pub fn playlist_move_block(&mut self, id: u32, indices: &[usize], before: usize) -> Option<usize> {
        let p = self.playlists.iter_mut().find(|p| p.id == id)?;
        let picked = |i: usize| indices.contains(&i);
        let at = (0..before.min(p.entries.len())).filter(|&i| !picked(i)).count();
        let mut stay = Vec::with_capacity(p.entries.len());
        let mut block = Vec::new();
        for (i, e) in core::mem::take(&mut p.entries).into_iter().enumerate() {
            if picked(i) { block.push(e) } else { stay.push(e) }
        }
        let any = !block.is_empty();
        stay.splice(at..at, block);
        p.entries = stay;
        if any {
            self.playlists_dirty = true;
            self.rev += 1;
        }
        any.then_some(at)
    }

    /// Put the playlists `ids` as one block, in their order, right before playlist `before` (`None`: at the end).
    pub fn move_playlists(&mut self, ids: &[u32], before: Option<u32>) {
        let end = self.playlists.len();
        let to = before.and_then(|b| self.playlists.iter().position(|p| p.id == b)).unwrap_or(end);
        let at = self.playlists[..to].iter().filter(|p| !ids.contains(&p.id)).count();
        let (block, mut stay): (Vec<_>, Vec<_>) =
            core::mem::take(&mut self.playlists).into_iter().partition(|p| ids.contains(&p.id));
        stay.splice(at..at, block);
        self.playlists = stay;
        self.playlists_dirty = true;
        self.rev += 1;
    }

    /// Replace the entries of a playlist with `tracks` (saving the queue over an existing playlist).
    pub fn playlist_set(&mut self, id: u32, tracks: &[TrackId]) {
        let entries: Vec<PlEntry> = tracks.iter().filter_map(|&t| self.entry_for(t)).collect();
        if let Some(p) = self.playlist_mut(id) {
            p.entries = entries;
        }
    }

    /// The library track a playlist entry's path points at: the track whose path, below its root's name or not, shares the
    /// longest tail of directory names with it (at least the file name). `None` if no file has that name.
    pub fn resolve_path(&self, path: &str) -> Option<TrackId> {
        let want = components(path);
        let name = want.last()?;
        let mut best: Option<(usize, TrackId)> = None;
        let mut consider = |id: TrackId, item_path: &str, root: u16| {
            let mut have = components(item_path);
            if let Some(r) = self.roots.get(root as usize) {
                have.insert(0, fold(&r.name));
            }
            let score = want.iter().rev().zip(have.iter().rev()).take_while(|(a, b)| a == b).count();
            if score >= 1 && best.is_none_or(|(s, _)| score > s) {
                best = Some((score, id));
            }
        };
        for &id in self.by_file.get(name).map_or(&[][..], |c| &c[..]) {
            if let Some(t) = self.track(id) {
                consider(id, &t.path, t.root);
            }
        }
        // A playlist may hold videos too (they share the tracks' id space).
        let suffix = alloc::format!("/{name}");
        for v in self.videos.iter().filter(|v| !v.unreadable) {
            let folded = fold(&v.path.replace('\\', "/"));
            if folded == *name || folded.ends_with(&suffix) {
                consider(v.id, &v.path, v.root);
            }
        }
        best.map(|(_, id)| id)
    }

    /// Match the entries that point at nothing, and unlink those whose track left the library.
    pub(crate) fn resolve_playlists(&mut self) {
        let mut lists = core::mem::take(&mut self.playlists);
        let mut changed = false;
        for p in &mut lists {
            for e in &mut p.entries {
                let gone = |t: TrackId| match (self.track(t), self.video(t)) {
                    (Some(t), _) => t.unreadable,
                    (None, Some(v)) => v.unreadable,
                    (None, None) => true,
                };
                if e.track.is_some_and(gone) {
                    e.track = None;
                    changed = true;
                }
                if e.track.is_none() {
                    if let Some(id) = self.resolve_path(&e.path) {
                        e.track = Some(id);
                        changed = true;
                    }
                }
            }
        }
        self.playlists = lists;
        self.playlists_dirty |= changed;
    }

    /// Make a playlist from the text of an M3U, M3U8 or PLS file. `base` is where the playlist file is (a path, possibly
    /// empty): relative entries are resolved against it, then matched to library tracks by path tail. Entries that match
    /// nothing are kept and show as missing.
    pub fn import_playlist(&mut self, name: &str, text: &str, base: &str) -> u32 {
        let id = self.create_playlist(name);
        let mut entries = Vec::new();
        for e in listfile::parse(text) {
            let path = listfile::resolve(base, &e.path);
            let track = self.resolve_path(&path);
            let (path, title, seconds) = match track.and_then(|t| self.entry_for(t)) {
                Some(lib) => {
                    (lib.path, e.title.or(lib.title), e.seconds.map(|s| libm::floor(s + 0.5)).or(lib.seconds))
                }
                None => (path, e.title, e.seconds.map(|s| libm::floor(s + 0.5))),
            };
            entries.push(PlEntry { path, title, seconds, track });
        }
        if let Some(p) = self.playlist_mut(id) {
            p.entries = entries;
        }
        id
    }

    /// The text of a playlist file for playlist `id`.
    pub fn export_playlist(&self, id: u32, format: ListFormat) -> Option<String> {
        let p = self.playlist(id)?;
        let entries: Vec<listfile::Entry> = p
            .entries
            .iter()
            .map(|e| listfile::Entry { path: e.path.clone(), title: e.title.clone(), seconds: e.seconds })
            .collect();
        Some(match format {
            ListFormat::M3u8 => listfile::export_m3u(&entries),
            ListFormat::Pls => listfile::export_pls(&entries),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::{lib_with, track};
    use alloc::vec;

    fn library() -> Library {
        lib_with(vec![
            track(1, "Aurora Vale/Polar Nights/01 Glass.mp3", "Aurora Vale", "Polar Nights", "Glass", 1),
            track(2, "Aurora Vale/Polar Nights/02 Ember.mp3", "Aurora Vale", "Polar Nights", "Ember", 2),
            track(3, "Other/Mix/01 Glass.mp3", "Other", "Mix", "Glass", 1),
        ])
    }

    #[test]
    fn resolves_by_the_longest_matching_tail() {
        let l = library();
        assert_eq!(l.resolve_path("Aurora Vale/Polar Nights/01 Glass.mp3"), Some(1));
        assert_eq!(l.resolve_path("/home/me/Music/Other/Mix/01 Glass.mp3"), Some(3));
        assert_eq!(l.resolve_path("C:\\Music\\r\\Aurora Vale\\Polar Nights\\02 Ember.mp3"), Some(2));
        assert_eq!(l.resolve_path("file:///x/Aurora%20Vale/Polar%20Nights/01%20Glass.mp3"), Some(1));
        assert_eq!(
            l.resolve_path("01 glass.MP3"),
            Some(1),
            "a bare name matches the first file of that name"
        );
        assert_eq!(l.resolve_path("nothing.mp3"), None);
        assert_eq!(l.resolve_path("http://x/stream"), None);
    }

    #[test]
    fn a_playlists_length_sums_what_is_known_and_counts_what_is_not() {
        let mut l = library();
        l.tracks.iter_mut().find(|t| t.id == 1).unwrap().duration_us = 90_000_000;
        l.tracks.iter_mut().find(|t| t.id == 2).unwrap().duration_us = 0;
        let id = l.create_playlist("x");
        l.playlist_add(id, &[1, 2]);
        let gone = |seconds| PlEntry { path: "/gone.flac".into(), title: None, seconds, track: None };
        l.playlist_add_entries(id, vec![gone(Some(30.0)), gone(None)]);
        let p = l.playlist(id).unwrap().clone();
        assert_eq!(p.entries.len(), 4);
        assert_eq!(
            l.playlist_duration(&p),
            (120_000_000, 2),
            "the library's length, else the file's; two have none"
        );
    }

    #[test]
    fn m3u8_and_pls_round_trip_with_missing_entries() {
        let mut l = library();
        let text = "\u{feff}#EXTM3U\r\n#EXTINF:215,Some Title\r\nAurora Vale/Polar Nights/02 Ember.mp3\r\n/gone/away.flac\r\n#EXTINF:-1,Stream\r\nhttp://x/y\r\n";
        let id = l.import_playlist("Imported", text, "");
        let p = l.playlist(id).unwrap().clone();
        assert_eq!(p.entries.len(), 3, "nothing is dropped");
        assert_eq!(p.entries[0].track, Some(2));
        assert_eq!(p.entries[0].title.as_deref(), Some("Some Title"));
        assert_eq!(p.entries[0].seconds, Some(215.0));
        assert_eq!((p.entries[1].track, p.entries[2].track), (None, None));
        assert_eq!(p.missing(), 2);
        assert_eq!(p.track_ids(), [2]);
        for fmt in [ListFormat::M3u8, ListFormat::Pls] {
            let out = l.export_playlist(id, fmt).unwrap();
            let id2 = l.import_playlist("Again", &out, "");
            assert_eq!(
                l.playlist(id2).unwrap().entries,
                p.entries,
                "{fmt:?}: import, export, import gives an equal list"
            );
            // And the export of the second import is byte for byte the first export.
            assert_eq!(l.export_playlist(id2, fmt).unwrap(), out);
        }
    }

    #[test]
    fn relative_entries_resolve_against_the_playlist_location() {
        let mut l = library();
        let id =
            l.import_playlist("Rel", "../Other/Mix/01 Glass.mp3\n./x/../missing.mp3\n", "lists/mine.m3u");
        let p = l.playlist(id).unwrap();
        assert_eq!(p.entries[0].track, Some(3));
        assert_eq!(p.entries[1].path, "lists/missing.mp3", "the base directory is kept for what is missing");
        assert_eq!(p.entries[1].track, None);
    }

    #[test]
    fn missing_entries_resolve_once_the_files_appear() {
        let mut l = library();
        let id = l.import_playlist("P", "Later/Folder/new.mp3\n", "");
        assert_eq!(l.playlist(id).unwrap().missing(), 1);
        l.tracks.push(track(9, "Later/Folder/new.mp3", "X", "Y", "Z", 1));
        l.rebuild();
        assert_eq!(l.playlist(id).unwrap().missing(), 0);
        // And an entry goes back to missing when its track leaves.
        l.tracks.retain(|t| t.id != 9);
        l.rebuild();
        assert_eq!(l.playlist(id).unwrap().missing(), 1);
        assert_eq!(l.playlist(id).unwrap().entries.len(), 1);
    }

    #[test]
    fn edits() {
        let mut l = library();
        let id = l.create_playlist("  Mine ");
        assert_eq!(l.playlist(id).unwrap().name, "Mine");
        l.playlist_add(id, &[1, 2, 3, 99]);
        assert_eq!(l.playlist(id).unwrap().track_ids(), [1, 2, 3], "unknown tracks are skipped");
        l.playlist_move(id, 2, -2);
        assert_eq!(l.playlist(id).unwrap().track_ids(), [3, 1, 2]);
        l.playlist_remove(id, 1);
        assert_eq!(l.playlist(id).unwrap().track_ids(), [3, 2]);
        l.playlist_set(id, &[2]);
        assert_eq!(l.playlist(id).unwrap().track_ids(), [2]);
        l.rename_playlist(id, "");
        assert_eq!(l.playlist(id).unwrap().name, "Mine");
        l.delete_playlist(id);
        assert!(l.playlists().is_empty());
        assert_eq!(ListFormat::from_name("a.M3U8"), Some(ListFormat::M3u8));
        assert_eq!(ListFormat::from_name("a.pls"), Some(ListFormat::Pls));
        assert_eq!(ListFormat::from_name("a.mp3"), None);
    }

    #[test]
    fn blocks_of_entries_and_whole_playlists_move_together() {
        let mut l = Library::new();
        let id = l.create_playlist("a");
        let e =
            |n: usize| PlEntry { path: alloc::format!("{n}.mp3"), title: None, seconds: None, track: None };
        l.playlist_add_entries(id, (0..6).map(e).collect());
        let names = |l: &Library| -> String {
            l.playlist(id).unwrap().entries.iter().map(|e| e.path.chars().next().unwrap()).collect()
        };
        assert_eq!(l.playlist_move_block(id, &[4, 1], 3), Some(2));
        assert_eq!(names(&l), "021435");
        assert_eq!(l.playlist_move_block(id, &[0], 6), Some(5));
        assert_eq!(names(&l), "214350");
        assert_eq!(l.playlist_move_block(id, &[2, 3], 0), Some(0));
        assert_eq!(names(&l), "432150");
        assert_eq!(l.playlist_move_block(id, &[], 2), None);
        assert_eq!(l.playlist_move_block(99, &[0], 2), None);
        let (b, c) = (l.create_playlist("b"), l.create_playlist("c"));
        l.move_playlists(&[c], Some(id));
        assert_eq!(l.playlists().iter().map(|p| p.id).collect::<Vec<_>>(), [c, id, b]);
        l.move_playlists(&[c, id], None);
        assert_eq!(l.playlists().iter().map(|p| p.id).collect::<Vec<_>>(), [b, c, id]);
        // The order is what is saved.
        let bytes = l.save_playlists();
        let mut again = Library::new();
        again.load_playlists(&bytes).unwrap();
        assert_eq!(again.playlists().iter().map(|p| p.id).collect::<Vec<_>>(), [b, c, id]);
    }
}
