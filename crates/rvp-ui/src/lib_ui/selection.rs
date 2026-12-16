//! Multi-select in the library's lists: which entities of the view on screen are picked, and what an action on them applies to.
//!
//! The model is pure: indices are positions in the view's entity list ([`super::rows::Rows::ents`]), so scrolling never touches
//! it, while a change of view (or detail) clears it. Ctrl/Cmd+click toggles, Shift+click selects from the anchor (the last
//! plain or toggled pick) to the clicked one, Ctrl+A picks everything, Esc clears. On a phone,
//! "Select" in a row's menu turns on selection mode, in which a tap toggles.
use super::rows::{Ent, EntKind};
use super::{Detail, Enqueue, LibAction, Scope, View};
use crate::actions::Action;
use crate::model::UiModel;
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

    /// A tap toggles (touch selection mode).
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

    /// Ctrl+Shift+click: pick everything from the anchor to `i` as well, keeping the rest.
    pub fn add_range_to(&mut self, i: usize) {
        let a = self.anchor.unwrap_or(i);
        self.picked.extend(a.min(i)..=a.max(i));
        self.anchor = Some(a);
    }

    /// The `n` entities from `at` on are the picked ones (a block that was just moved there).
    pub fn set_range(&mut self, at: usize, n: usize) {
        self.picked = (at..at + n).collect();
        self.anchor = Some(at);
    }

    /// The list was rebuilt: `to` says where each entity is now (`None`: gone).
    pub fn remap(&mut self, to: impl Fn(usize) -> Option<usize>) {
        self.picked = self.picked.iter().filter_map(|&i| to(i)).collect();
        self.anchor = self.anchor.and_then(to);
    }

    /// Set the anchor of the next Shift range to `i` unless one is set.
    pub fn anchor_or(&mut self, i: usize) {
        self.anchor.get_or_insert(i);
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

    /// "Select" in the menu of `i` (a phone has no Ctrl key): selection mode starts with `i` picked.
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
    /// Unpick everything ("Select none").
    Clear,
    /// Pick everything in the list (menus only).
    All,
    /// Start picking with the row the menu was opened on: taps toggle from then on (menus on a phone only).
    Start,
}

/// The selection bar's actions for `view`, in the order they are drawn. Remove is offered only where the list owns its rows.
pub fn bar_actions(view: View, detail: Option<Detail>) -> Vec<SelAction> {
    let mut v = alloc::vec![SelAction::Play, SelAction::PlayNext];
    if view != View::Queue || detail.is_some() {
        v.push(SelAction::AddToQueue); // what is in the queue is there already
    }
    v.push(SelAction::AddToPlaylist);
    if removable(view, detail) {
        v.push(SelAction::Remove);
    }
    v.push(SelAction::Clear);
    v
}

/// Removing picked rows means something in this view (it edits the list itself, never the library's files).
pub fn removable(view: View, detail: Option<Detail>) -> bool {
    matches!(view, View::Queue | View::History | View::Favorites | View::Playlists)
        || matches!(detail, Some(Detail::Playlist(_)))
}

/// The library action that carries out a queue or playlist action on the whole selection at once ([`Scope::Selection`]), so the
/// queue changes in one step and a playlist gets one "Added N" notice. Add to playlist with no playlist asks for a new one's name.
/// Remove and Clear are not queue actions and give `None`.
pub fn queue_action(act: SelAction, playlist: Option<u32>) -> Option<LibAction> {
    let sel = Scope::Selection;
    Some(match act {
        SelAction::Play => LibAction::Play(sel, Enqueue::Now),
        SelAction::PlayNext => LibAction::Play(sel, Enqueue::Next),
        SelAction::AddToQueue => LibAction::Play(sel, Enqueue::Append),
        SelAction::AddToPlaylist => match playlist {
            Some(pl) => LibAction::AddToPlaylist(pl, sel),
            None => LibAction::NewPlaylistFrom(sel),
        },
        SelAction::Remove | SelAction::Clear | SelAction::All | SelAction::Start => return None,
    })
}

/// Removing picked entries of a saved playlist: highest index first, so each removal leaves the indices still to go valid.
pub fn remove_pl_entries(entries: &[(u32, usize)]) -> Vec<LibAction> {
    let mut v: Vec<(u32, usize)> = entries.to_vec();
    v.sort_unstable_by_key(|e| core::cmp::Reverse(e.1));
    v.into_iter().map(|(pl, idx)| LibAction::RemoveFromPlaylist(pl, idx as u32)).collect()
}

impl crate::ui::Ui {
    /// The actions that carry out `act` on the multi-selected items of the view on screen. Clear clears and gives none. Remove
    /// takes queue rows out of the queue, entries out of their playlist, rows out of the history and songs or videos out of the
    /// favorites (never a library file); it clears the selection, whose indices no longer match the list.
    pub fn selection_actions(
        &mut self,
        act: SelAction,
        playlist: Option<u32>,
        ctx: &super::LibCtx<'_>,
    ) -> Vec<Action> {
        if act == SelAction::Clear {
            self.lib.multi.clear();
            self.dirty = true;
            return Vec::new();
        }
        if act == SelAction::All {
            self.lib.multi.select_all(self.lib.rows.as_ref().map_or(0, |r| r.ents.len()));
            self.dirty = true;
            return Vec::new();
        }
        if act == SelAction::Start {
            if let Some(i) = self.lib.sel {
                self.lib.multi.long_press(i);
            }
            self.dirty = true;
            return Vec::new();
        }
        // Rows of the queue are in it already: they are played or brought forward where they are, not added a second time.
        if self.lib.view == View::Queue
            && self.lib.detail.is_none()
            && matches!(act, SelAction::Play | SelAction::PlayNext)
        {
            let Some(rows) = &self.lib.rows else { return Vec::new() };
            let mut ids = self.lib.multi.targets(&rows.ents).queue_items;
            let mut out = Vec::new();
            if act == SelAction::Play && !ids.is_empty() {
                out.push(Action::PlayItem(ids.remove(0)));
            }
            out.extend(ids.into_iter().map(|q| Action::Lib(LibAction::QueueToNext(q))));
            return out;
        }
        if act == SelAction::Remove && !removable(self.lib.view, self.lib.detail) {
            return Vec::new();
        }
        if act != SelAction::Remove {
            return queue_action(act, playlist).map(Action::Lib).into_iter().collect();
        }
        let Some(rows) = &self.lib.rows else { return Vec::new() };
        let t = self.lib.multi.targets(&rows.ents);
        let mut out: Vec<Action> = t.queue_items.iter().map(|&q| Action::RemoveItem(q)).collect();
        out.extend(remove_pl_entries(&t.pl_entries).into_iter().map(Action::Lib));
        out.extend(t.playlists.iter().map(|&p| Action::Lib(LibAction::DeletePlaylist(p))));
        if self.lib.view == View::History {
            let seqs = self.lib.multi.indices().filter_map(|i| rows.hist.get(&i)).map(|h| h.seq);
            out.extend(seqs.map(|q| Action::Lib(LibAction::RemoveFromHistory(q))));
        } else if self.lib.view == View::Favorites && self.lib.detail.is_none() {
            let ids = t.tracks.iter().chain(t.videos.iter()).copied().filter(|&id| ctx.lib.is_favorite(id));
            out.extend(ids.map(|id| Action::Lib(LibAction::ToggleFavorite(id))));
        }
        self.lib.multi.clear();
        self.dirty = true;
        out
    }

    /// Replace every [`LibAction::OnSelection`] in `out` (from the selection menu or bar) with the actions it stands for.
    pub(crate) fn expand_selection_actions(&mut self, out: &mut Vec<Action>, ctx: &super::LibCtx<'_>) {
        if !out.iter().any(|a| matches!(a, Action::Lib(LibAction::OnSelection(..)))) {
            return;
        }
        let mut v = Vec::with_capacity(out.len());
        for a in core::mem::take(out) {
            match a {
                Action::Lib(LibAction::OnSelection(act, pl)) => {
                    v.extend(self.selection_actions(act, pl, ctx))
                }
                a => v.push(a),
            }
        }
        *out = v;
    }

    /// The picked items, each as a [`Scope`] of its own, in list order (what adding them to a playlist adds, missing ones included).
    pub fn selection_scopes(&self, ctx: &super::LibCtx<'_>) -> Vec<Scope> {
        let Some(rows) = &self.lib.rows else { return Vec::new() };
        let scope = |k: EntKind| {
            Some(match k {
                EntKind::Track { id, .. } => Scope::Track(id),
                EntKind::Video { id, .. } => Scope::Video(id),
                EntKind::Album(a) => Scope::Album(ctx.lib.albums().get(a)?.id),
                EntKind::Artist(a) => Scope::Artist(ctx.lib.artists().get(a)?.id),
                EntKind::Queue(q) => Scope::QueueItem(q),
                EntKind::Playlist(p) => Scope::Playlist(p),
                EntKind::PlEntry { pl, idx } => Scope::PlaylistEntry(pl, idx as u32),
            })
        };
        self.lib.multi.indices().filter_map(|i| scope(rows.ents.get(i)?.kind)).collect()
    }

    /// The tracks of the picked items, in list order: a song or video itself, every track of a picked album, artist or playlist,
    /// the track behind a queue row or playlist entry.
    pub(crate) fn selection_tracks(&self, ctx: &super::LibCtx<'_>, model: &UiModel) -> Vec<u32> {
        self.selection_scopes(ctx).into_iter().flat_map(|s| self.scope_tracks(s, ctx, model)).collect()
    }

    /// A click on the selection-bar button at `r`: Add to playlist opens the playlists (and "New playlist…") at the button; the
    /// rest act at once.
    pub(crate) fn sel_bar_action(
        &mut self,
        a: SelAction,
        r: crate::gfx::RectF,
        ctx: &super::LibCtx<'_>,
        out: &mut Vec<Action>,
    ) {
        if a == SelAction::AddToPlaylist {
            let items = super::menus::selection_playlists(ctx);
            self.open_menu_at(items, r.x, r.y, Some(0));
            return;
        }
        out.push(Action::Lib(LibAction::OnSelection(a, None)));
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
    fn queue_actions_act_on_the_whole_selection_at_once() {
        let sel = Scope::Selection;
        assert_eq!(queue_action(SelAction::Play, None), Some(LibAction::Play(sel, Enqueue::Now)));
        assert_eq!(queue_action(SelAction::PlayNext, None), Some(LibAction::Play(sel, Enqueue::Next)));
        assert_eq!(queue_action(SelAction::AddToQueue, None), Some(LibAction::Play(sel, Enqueue::Append)));
        assert_eq!(queue_action(SelAction::AddToPlaylist, Some(9)), Some(LibAction::AddToPlaylist(9, sel)));
        // No playlist: the name prompt for a new one, filled from the selection.
        assert_eq!(queue_action(SelAction::AddToPlaylist, None), Some(LibAction::NewPlaylistFrom(sel)));
        assert_eq!(queue_action(SelAction::Remove, None), None);
        assert_eq!(queue_action(SelAction::Clear, None), None);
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
