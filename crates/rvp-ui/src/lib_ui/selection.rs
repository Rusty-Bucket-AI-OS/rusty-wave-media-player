//! Multi-select in the library's lists: which entities of the view on screen are picked, and what an action on them applies to.
//!
//! The model is pure: indices are positions in the view's entity list ([`super::rows::Rows::ents`]), so scrolling never touches
//! it, while a change of view (or detail) clears it. Ctrl/Cmd+click toggles, Shift+click selects from the anchor (the last
//! plain or toggled pick) to the clicked one, Ctrl+A picks everything, Esc clears. On touch, a long press turns on selection mode,
//! in which a tap toggles.
use super::rows::{Ent, EntKind};
use super::{Detail, Enqueue, LibAction, Scope, View};
use alloc::collections::BTreeSet;
use alloc::vec::Vec;

/// The picked entities of one view.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    picked: BTreeSet<usize>,
    anchor: Option<usize>,
    /// Touch selection mode: a tap toggles instead of playing.
    touch_mode: bool,
    /// The view (and detail) the indices belong to.
    owner: Option<(View, Option<Detail>)>,
}

impl Selection {
    /// Nothing is picked.
    pub fn is_empty(&self) -> bool {
        self.picked.is_empty()
    }

    /// How many are picked.
    pub fn len(&self) -> usize {
        self.picked.len()
    }

    /// The entity at `i` is picked.
    pub fn contains(&self, i: usize) -> bool {
        self.picked.contains(&i)
    }

    /// The picked indices, in list order.
    pub fn indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.picked.iter().copied()
    }

    /// A tap toggles (touch selection mode, started by a long press).
    pub fn touch_mode(&self) -> bool {
        self.touch_mode
    }

    /// Ctrl/Cmd+click: pick or unpick `i`; it becomes the anchor of the next range.
    pub fn toggle(&mut self, i: usize) {
        if !self.picked.remove(&i) {
            self.picked.insert(i);
        }
        self.anchor = Some(i);
        if self.picked.is_empty() {
            self.touch_mode = false;
        }
    }

    /// Shift+click: pick everything from the anchor to `i` (both included), replacing the rest. With no anchor, only `i`.
    pub fn range_to(&mut self, i: usize) {
        let a = self.anchor.unwrap_or(i);
        let (lo, hi) = if a <= i { (a, i) } else { (i, a) };
        self.picked = (lo..=hi).collect();
        self.anchor = Some(a);
    }

    /// Ctrl+A: pick all `n` entities of the view.
    pub fn select_all(&mut self, n: usize) {
        self.picked = (0..n).collect();
        if self.anchor.is_none_or(|a| a >= n) {
            self.anchor = if n > 0 { Some(0) } else { None };
        }
    }

    /// Esc or the bar's Clear: nothing is picked and touch selection mode ends.
    pub fn clear(&mut self) {
        self.picked.clear();
        self.anchor = None;
        self.touch_mode = false;
    }

    /// A long press on `i` (touch): selection mode starts with `i` picked.
    pub fn long_press(&mut self, i: usize) {
        self.touch_mode = true;
        self.picked.insert(i);
        self.anchor = Some(i);
    }

    /// Call when the view's entities are known: a different view or detail clears the selection, and indices past the end of a
    /// shorter list are dropped (a rebuild after the library changed).
    pub fn sync(&mut self, view: View, detail: Option<Detail>, n: usize) {
        if self.owner != Some((view, detail)) {
            self.clear();
            self.owner = Some((view, detail));
        }
        self.picked.retain(|&i| i < n);
        if self.anchor.is_some_and(|a| a >= n) {
            self.anchor = None;
        }
        if self.picked.is_empty() {
            self.touch_mode = false;
        }
    }

    /// What the picked entities are, split by kind, in list order.
    pub fn targets(&self, ents: &[Ent]) -> Targets {
        let mut t = Targets::default();
        for e in self.indices().filter_map(|i| ents.get(i)) {
            match e.kind {
                EntKind::Track { id, .. } => t.tracks.push(id),
                EntKind::Video { id, .. } => t.videos.push(id),
                EntKind::Album(a) => t.albums.push(a),
                EntKind::Artist(a) => t.artists.push(a),
                EntKind::Queue(q) => t.queue_items.push(q),
                EntKind::Playlist(p) => t.playlists.push(p),
                EntKind::PlEntry { pl, idx } => t.pl_entries.push((pl, idx)),
            }
        }
        t
    }
}

/// The picked entities of a view, by kind (what the selection bar's and the right-click menu's actions apply to).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Targets {
    /// Track library ids.
    pub tracks: Vec<u32>,
    /// Video library ids.
    pub videos: Vec<u32>,
    /// Album indices.
    pub albums: Vec<usize>,
    /// Artist indices.
    pub artists: Vec<usize>,
    /// Queue item ids.
    pub queue_items: Vec<u32>,
    /// Saved playlist ids.
    pub playlists: Vec<u32>,
    /// Entries of a saved playlist: (playlist, index).
    pub pl_entries: Vec<(u32, usize)>,
}

/// The actions of the selection bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelAction {
    /// Replace the queue with the selection and play it.
    Play,
    /// Insert the selection after what is playing.
    PlayNext,
    /// Add the selection to the end of the queue.
    AddToQueue,
    /// Add the selection to a saved playlist (existing or new).
    AddToPlaylist,
    /// Remove the selection from where it is listed (queue, playlist, history, favorites).
    Remove,
    /// Unpick everything.
    Clear,
}

/// The selection bar's actions for `view`, in the order they are drawn. Remove is offered only where the list owns its rows.
pub fn bar_actions(view: View, detail: Option<Detail>) -> Vec<SelAction> {
    let mut v = alloc::vec![SelAction::Play, SelAction::PlayNext, SelAction::AddToQueue, SelAction::AddToPlaylist];
    if removable(view, detail) {
        v.push(SelAction::Remove);
    }
    v.push(SelAction::Clear);
    v
}

/// Removing picked rows means something in this view (it edits the list itself, never the library's files).
pub fn removable(view: View, detail: Option<Detail>) -> bool {
    matches!(view, View::Queue | View::History | View::Favorites | View::Playlists) || matches!(detail, Some(Detail::Playlist(_)))
}

/// The library actions that carry out a queue or playlist action on the picked items, given each one's [`Scope`] in list order.
/// Play replaces the queue with the first and appends the rest; Play next inserts them in reverse so they play in list order;
/// Add to playlist needs an existing playlist (`None` gives nothing: a new playlist goes through the name prompt first). Remove and
/// Clear are not queue actions and give nothing here.
pub fn queue_actions(act: SelAction, scopes: &[Scope], playlist: Option<u32>) -> Vec<LibAction> {
    match act {
        SelAction::Play => scopes
            .iter()
            .enumerate()
            .map(|(i, s)| LibAction::Play(*s, if i == 0 { Enqueue::Now } else { Enqueue::Append }))
            .collect(),
        SelAction::PlayNext => scopes.iter().rev().map(|s| LibAction::Play(*s, Enqueue::Next)).collect(),
        SelAction::AddToQueue => scopes.iter().map(|s| LibAction::Play(*s, Enqueue::Append)).collect(),
        SelAction::AddToPlaylist => match playlist {
            Some(pl) => scopes.iter().map(|s| LibAction::AddToPlaylist(pl, *s)).collect(),
            None => Vec::new(),
        },
        SelAction::Remove | SelAction::Clear => Vec::new(),
    }
}

/// Removing picked entries of a saved playlist: highest index first, so each removal leaves the indices still to go valid.
pub fn remove_pl_entries(entries: &[(u32, usize)]) -> Vec<LibAction> {
    let mut v: Vec<(u32, usize)> = entries.to_vec();
    v.sort_unstable_by_key(|e| core::cmp::Reverse(e.1));
    v.into_iter().map(|(pl, idx)| LibAction::RemoveFromPlaylist(pl, idx as u32)).collect()
}

impl crate::ui::Ui {
    /// The library actions that carry out `act` on the multi-selected items of the view on screen (Clear clears and gives none).
    /// Queue rows and playlist entries take part only in Remove (playlist entries) for now.
    pub fn selection_lib_actions(
        &mut self,
        act: SelAction,
        playlist: Option<u32>,
        ctx: &super::LibCtx<'_>,
    ) -> Vec<LibAction> {
        if act == SelAction::Clear {
            self.lib.multi.clear();
            self.dirty = true;
            return Vec::new();
        }
        let Some(rows) = &self.lib.rows else { return Vec::new() };
        let t = self.lib.multi.targets(&rows.ents);
        if act == SelAction::Remove {
            return remove_pl_entries(&t.pl_entries);
        }
        let mut scopes = Vec::new();
        for e in self.lib.multi.indices().filter_map(|i| rows.ents.get(i)) {
            let s = match e.kind {
                EntKind::Track { id, .. } => Some(Scope::Track(id)),
                EntKind::Video { id, .. } => Some(Scope::Video(id)),
                EntKind::Album(ai) => ctx.lib.albums().get(ai).map(|a| Scope::Album(a.id)),
                EntKind::Artist(ai) => ctx.lib.artists().get(ai).map(|a| Scope::Artist(a.id)),
                EntKind::Playlist(p) => Some(Scope::Playlist(p)),
                EntKind::Queue(_) | EntKind::PlEntry { .. } => None,
            };
            scopes.extend(s);
        }
        queue_actions(act, &scopes, playlist)
    }
}

/// The selection bar's count label.
pub fn count_label(n: usize) -> alloc::string::String {
    if n == 1 { alloc::string::String::from("1 selected") } else { alloc::format!("{n} selected") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: u32, row: usize) -> Ent {
        Ent { kind: EntKind::Track { id, pos: row }, row, col: 0 }
    }

    #[test]
    fn toggle_picks_and_unpicks() {
        let mut s = Selection::default();
        s.toggle(3);
        s.toggle(5);
        assert_eq!(s.indices().collect::<Vec<_>>(), [3, 5]);
        s.toggle(3);
        assert_eq!(s.indices().collect::<Vec<_>>(), [5]);
        assert_eq!(s.len(), 1);
    }

    #[test]
    fn range_from_anchor_both_directions() {
        let mut s = Selection::default();
        s.toggle(4);
        s.range_to(7);
        assert_eq!(s.indices().collect::<Vec<_>>(), [4, 5, 6, 7]);
        // The anchor stays: a second shift+click re-ranges from it.
        s.range_to(1);
        assert_eq!(s.indices().collect::<Vec<_>>(), [1, 2, 3, 4]);
    }

    #[test]
    fn range_without_anchor_picks_one() {
        let mut s = Selection::default();
        s.range_to(2);
        assert_eq!(s.indices().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn select_all_and_clear() {
        let mut s = Selection::default();
        s.select_all(6);
        assert_eq!(s.len(), 6);
        s.clear();
        assert!(s.is_empty());
        s.select_all(0);
        assert!(s.is_empty());
    }

    #[test]
    fn kept_across_scroll_cleared_on_view_change() {
        let mut s = Selection::default();
        s.sync(View::Tracks, None, 100);
        s.toggle(10);
        s.toggle(90);
        // Scrolling rebuilds nothing about the view: the same view and size keep the selection.
        s.sync(View::Tracks, None, 100);
        assert_eq!(s.indices().collect::<Vec<_>>(), [10, 90]);
        s.sync(View::Queue, None, 100);
        assert!(s.is_empty());
        s.toggle(1);
        s.sync(View::Queue, Some(Detail::Playlist(2)), 100);
        assert!(s.is_empty());
    }

    #[test]
    fn shorter_list_drops_stale_indices() {
        let mut s = Selection::default();
        s.sync(View::Queue, None, 10);
        s.toggle(2);
        s.toggle(8);
        s.sync(View::Queue, None, 5);
        assert_eq!(s.indices().collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn long_press_starts_touch_mode_and_ends_when_empty() {
        let mut s = Selection::default();
        s.long_press(4);
        assert!(s.touch_mode());
        s.toggle(6);
        s.toggle(4);
        assert!(s.touch_mode());
        s.toggle(6);
        assert!(!s.touch_mode());
    }

    #[test]
    fn targets_split_by_kind_in_list_order() {
        let ents = [
            track(11, 0),
            Ent { kind: EntKind::Video { id: 7, pos: 0 }, row: 1, col: 0 },
            track(12, 2),
            Ent { kind: EntKind::Queue(40), row: 3, col: 0 },
            Ent { kind: EntKind::PlEntry { pl: 2, idx: 5 }, row: 4, col: 0 },
        ];
        let mut s = Selection::default();
        s.select_all(ents.len());
        s.toggle(1);
        let t = s.targets(&ents);
        assert_eq!(t.tracks, [11, 12]);
        assert!(t.videos.is_empty());
        assert_eq!(t.queue_items, [40]);
        assert_eq!(t.pl_entries, [(2, 5)]);
        // Indices past the list (a stale selection) are ignored.
        s.toggle(9);
        assert_eq!(s.targets(&ents).tracks, [11, 12]);
    }

    #[test]
    fn queue_actions_keep_list_order() {
        let s = [Scope::Track(1), Scope::Album(2), Scope::Video(3)];
        assert_eq!(
            queue_actions(SelAction::Play, &s, None),
            [
                LibAction::Play(Scope::Track(1), Enqueue::Now),
                LibAction::Play(Scope::Album(2), Enqueue::Append),
                LibAction::Play(Scope::Video(3), Enqueue::Append),
            ]
        );
        // Each "next" goes right after what plays, so the last goes in first.
        assert_eq!(
            queue_actions(SelAction::PlayNext, &s, None),
            [
                LibAction::Play(Scope::Video(3), Enqueue::Next),
                LibAction::Play(Scope::Album(2), Enqueue::Next),
                LibAction::Play(Scope::Track(1), Enqueue::Next),
            ]
        );
        assert_eq!(queue_actions(SelAction::AddToQueue, &s, None).len(), 3);
        assert_eq!(
            queue_actions(SelAction::AddToPlaylist, &s[..2], Some(9)),
            [LibAction::AddToPlaylist(9, Scope::Track(1)), LibAction::AddToPlaylist(9, Scope::Album(2))]
        );
        assert!(queue_actions(SelAction::AddToPlaylist, &s, None).is_empty());
        assert!(queue_actions(SelAction::Remove, &s, None).is_empty());
        assert!(queue_actions(SelAction::Play, &[], None).is_empty());
    }

    #[test]
    fn playlist_entries_are_removed_from_the_end() {
        assert_eq!(
            remove_pl_entries(&[(4, 1), (4, 7), (4, 3)]),
            [
                LibAction::RemoveFromPlaylist(4, 7),
                LibAction::RemoveFromPlaylist(4, 3),
                LibAction::RemoveFromPlaylist(4, 1),
            ]
        );
    }

    #[test]
    fn remove_only_where_the_list_owns_its_rows() {
        assert!(bar_actions(View::Queue, None).contains(&SelAction::Remove));
        assert!(bar_actions(View::Playlists, Some(Detail::Playlist(1))).contains(&SelAction::Remove));
        assert!(!bar_actions(View::Tracks, None).contains(&SelAction::Remove));
        assert!(!bar_actions(View::Search, None).contains(&SelAction::Remove));
        assert_eq!(bar_actions(View::Albums, None).last(), Some(&SelAction::Clear));
        assert_eq!(count_label(1), "1 selected");
        assert_eq!(count_label(3), "3 selected");
    }
}
