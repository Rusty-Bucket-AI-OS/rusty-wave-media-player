//! The playlist: an ordered list of items with a current item, next/previous, repeat and shuffle.
//!
//! Items carry a host-defined `source` string (a path, a stashed file id, a URL): the playlist never opens
//! anything, the application resolves the string through the host when an item is played.
use alloc::string::String;
use alloc::vec::Vec;

/// One entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Stable id, never reused within a playlist.
    pub id: u32,
    /// Display name (usually the file name).
    pub name: String,
    /// Host-defined identifier the host can open (`OpenRequest::Id`).
    pub source: String,
    /// The library track this item came from, if any (the playlist does not interpret it).
    pub track: Option<u32>,
}

/// What happens at the end of the list or of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    /// Stop after the last item.
    #[default]
    Off,
    /// Start over after the last item.
    All,
    /// Play the current item again and again (an explicit next/previous still moves on).
    One,
}

impl Repeat {
    /// Off, then All, then One, then Off.
    pub fn cycled(self) -> Self {
        match self {
            Repeat::Off => Repeat::All,
            Repeat::All => Repeat::One,
            Repeat::One => Repeat::Off,
        }
    }
}

/// Take the items `moving` picks out of `order` and put them back as one block, in their order: right before `before`, else at the end;
/// never in front of `first`. Returns whether the order changed.
fn move_block(
    order: &mut Vec<u32>,
    moving: &dyn Fn(u32) -> bool,
    before: Option<u32>,
    first: Option<u32>,
) -> bool {
    let old = order.clone();
    // Dropped in front of an item that moves too: the place is that of the next one that stays.
    let anchor = match before {
        Some(b) => {
            let Some(at) = old.iter().position(|&x| x == b) else { return false };
            old[at..].iter().copied().find(|&x| !moving(x))
        }
        None => None,
    };
    let block: Vec<u32> = old.iter().copied().filter(|&x| moving(x)).collect();
    order.retain(|&x| !moving(x));
    let mut at = anchor.and_then(|a| order.iter().position(|&x| x == a)).unwrap_or(order.len());
    if first.is_some() && anchor == first {
        at += 1;
    }
    order.splice(at..at, block);
    *order != old
}

/// The list, its play order and the current position in it.
#[derive(Debug, Clone, Default)]
pub struct Playlist {
    items: Vec<Item>,
    /// Item ids in the order they play: the list order, or a shuffled permutation.
    order: Vec<u32>,
    /// Index into `order` of the current item.
    pos: Option<usize>,
    repeat: Repeat,
    shuffle: bool,
    next_id: u32,
    rng: u64,
    /// Counts up whenever the items or their order change (not when only the current item moves), so a view can tell
    /// whether it must rebuild.
    rev: u32,
    /// Shuffled with repeat all, standing on the last item: the order of the next round, shuffled so that the item that
    /// ends this round does not start the next one.
    wrap_order: Option<Vec<u32>>,
    /// The last item of the "play next" block: the items added with "play next" that have not played yet sit right after the current
    /// one, in the order they were added, and the next one goes behind this.
    next_tail: Option<u32>,
}

impl Playlist {
    /// An empty playlist.
    pub fn new() -> Self {
        Self { rng: 0x9e37_79b9_7f4a_7c15, ..Self::default() }
    }

    fn rand(&mut self, n: usize) -> usize {
        // xorshift64*; shuffling does not need more.
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % n.max(1)
    }

    /// Items in list order.
    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// Number of items.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// True when empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The item with `id`.
    pub fn get(&self, id: u32) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Index of `id` in list order.
    pub fn index_of(&self, id: u32) -> Option<usize> {
        self.items.iter().position(|i| i.id == id)
    }

    /// The current item.
    pub fn current(&self) -> Option<&Item> {
        self.current_id().and_then(|id| self.get(id))
    }

    /// The current item's id.
    pub fn current_id(&self) -> Option<u32> {
        self.pos.and_then(|p| self.order.get(p)).copied()
    }

    /// Repeat mode.
    pub fn repeat(&self) -> Repeat {
        self.repeat
    }

    /// Set the repeat mode.
    pub fn set_repeat(&mut self, r: Repeat) {
        self.repeat = r;
        self.prepare_wrap();
    }

    /// True when shuffled.
    pub fn shuffle(&self) -> bool {
        self.shuffle
    }

    /// Point item `id` at a different source (a library folder was listed again and its files have new ids). Not a change of the list.
    pub fn set_source(&mut self, id: u32, source: &str) {
        if let Some(i) = self.items.iter_mut().find(|i| i.id == id) {
            i.source = String::from(source);
        }
    }

    /// Changes whenever the list or its order does.
    pub fn revision(&self) -> u32 {
        self.rev
    }

    /// Append an item and return its id.
    pub fn add(&mut self, name: &str, source: &str) -> u32 {
        self.add_track(name, source, None)
    }

    /// Append an item that came from library track `track`.
    pub fn add_track(&mut self, name: &str, source: &str, track: Option<u32>) -> u32 {
        self.rev = self.rev.wrapping_add(1);
        self.wrap_order = None;
        self.next_id += 1;
        let id = self.next_id;
        self.items.push(Item { id, name: String::from(name), source: String::from(source), track });
        if self.shuffle {
            // Somewhere after the current item and the "play next" items waiting behind it.
            let after = self.next_anchor().and_then(|a| self.order.iter().position(|&o| o == a));
            let from = after.map_or(self.pos.map_or(0, |p| p + 1), |p| p + 1);
            let at = from + self.rand(self.order.len() - from + 1);
            self.order.insert(at.min(self.order.len()), id);
        } else {
            self.order.push(id);
        }
        id
    }

    /// Insert an item right after item `after` (`None`: after the current item, or at the start of an empty list) in both
    /// the list and the play order, so it plays next ("play next"). Returns its id.
    pub fn insert_after(&mut self, after: Option<u32>, name: &str, source: &str, track: Option<u32>) -> u32 {
        let anchor = after.or_else(|| self.current_id());
        let Some(a) = anchor.filter(|a| self.index_of(*a).is_some()) else {
            // Nothing to follow: at the front.
            self.rev = self.rev.wrapping_add(1);
            self.wrap_order = None;
            self.next_id += 1;
            let id = self.next_id;
            self.items.insert(0, Item { id, name: String::from(name), source: String::from(source), track });
            self.order.insert(0, id);
            if let Some(p) = &mut self.pos {
                *p += 1;
            }
            return id;
        };
        self.rev = self.rev.wrapping_add(1);
        self.wrap_order = None;
        self.next_id += 1;
        let id = self.next_id;
        let li = self.index_of(a).map_or(self.items.len(), |i| i + 1);
        self.items.insert(li, Item { id, name: String::from(name), source: String::from(source), track });
        let oi = self.order.iter().position(|&o| o == a).map_or(self.order.len(), |i| i + 1);
        self.order.insert(oi, id);
        if let Some(p) = &mut self.pos {
            if oi <= *p {
                *p += 1;
            }
        }
        self.prepare_wrap();
        id
    }

    /// Where a "play next" goes: right after the current item, or after the items added with "play next" before it that have not played yet,
    /// so they play in the order they were added.
    fn next_anchor(&self) -> Option<u32> {
        if let Some(t) = self.next_tail {
            if let Some(tp) = self.order.iter().position(|&x| x == t) {
                if self.pos.is_none_or(|p| tp >= p) {
                    return Some(t);
                }
            }
        }
        self.current_id()
    }

    /// Add an item that plays next ("play next"): behind the current item and any earlier "play next" items still waiting, ahead of
    /// everything else, shuffled or not. Returns its id.
    pub fn insert_next(&mut self, name: &str, source: &str, track: Option<u32>) -> u32 {
        let anchor = self.next_anchor();
        let id = self.insert_after(anchor, name, source, track);
        self.next_tail = Some(id);
        id
    }

    /// Move an item that is already in the queue to play next, behind earlier "play next" items. Does nothing for the current item.
    pub fn move_next(&mut self, id: u32) {
        if self.current_id() == Some(id) {
            return;
        }
        let anchor = self.next_anchor();
        if anchor == Some(id) {
            return;
        }
        self.move_after(id, anchor);
        self.next_tail = Some(id);
    }

    /// The queue as it will play: the current item first, then the items that "next" visits, one after the other. With repeat all the
    /// rest of the round is followed by the items already played (or, shuffled and on the last item, by the round that is already decided).
    /// With nothing current it is the whole play order.
    pub fn play_view(&self) -> Vec<u32> {
        let Some(p) = self.pos.filter(|p| *p < self.order.len()) else { return self.order.clone() };
        let mut v: Vec<u32> = self.order[p..].to_vec();
        if self.repeat == Repeat::All {
            if !self.shuffle {
                v.extend_from_slice(&self.order[..p]);
            } else if let Some(w) = &self.wrap_order {
                v.extend_from_slice(w);
            }
        }
        v
    }

    /// Move item `id` to right after item `after` (`None`: after the current item) in both the list and the play order
    /// ("play this next"). Does nothing if either is missing or they are the same item.
    pub fn move_after(&mut self, id: u32, after: Option<u32>) {
        let anchor = after.or_else(|| self.current_id());
        let Some(a) = anchor.filter(|a| *a != id) else { return };
        let (Some(i), Some(_)) = (self.index_of(id), self.index_of(a)) else { return };
        self.rev = self.rev.wrapping_add(1);
        self.wrap_order = None;
        let cur = self.current_id();
        let item = self.items.remove(i);
        let ai = self.index_of(a).map_or(self.items.len(), |x| x + 1);
        self.items.insert(ai, item);
        if let Some(o) = self.order.iter().position(|&x| x == id) {
            self.order.remove(o);
        }
        let oi = self.order.iter().position(|&x| x == a).map_or(self.order.len(), |x| x + 1);
        self.order.insert(oi, id);
        self.pos = cur.and_then(|c| self.order.iter().position(|&x| x == c));
        self.prepare_wrap();
    }

    /// Make `id` the current item.
    pub fn set_current(&mut self, id: u32) -> bool {
        match self.order.iter().position(|&o| o == id) {
            Some(p) => {
                self.pos = Some(p);
                self.prepare_wrap();
                true
            }
            None => false,
        }
    }

    /// With shuffle and repeat all, on the last item: decide the order of the next round now, so that what plays after this
    /// item is known (the player queues it ahead) and is never the item itself.
    fn prepare_wrap(&mut self) {
        self.wrap_order = None;
        let n = self.order.len();
        if self.shuffle && self.repeat == Repeat::All && n > 1 && self.pos == Some(n - 1) {
            let last = self.order[n - 1];
            let mut ids = self.order.clone();
            for i in (1..n).rev() {
                let j = self.rand(i + 1);
                ids.swap(i, j);
            }
            if ids[0] == last {
                let j = 1 + self.rand(n - 1);
                ids.swap(0, j);
            }
            self.wrap_order = Some(ids);
        }
    }

    /// Start the next round: the prepared order replaces the old one.
    fn take_wrap(&mut self) {
        if let Some(o) = self.wrap_order.take() {
            self.order = o;
        }
    }

    /// Remove an item. Returns true if it was the current one (the item after it, if any, is now current).
    pub fn remove(&mut self, id: u32) -> bool {
        let Some(i) = self.index_of(id) else { return false };
        self.rev = self.rev.wrapping_add(1);
        self.wrap_order = None;
        if self.next_tail == Some(id) {
            // The block now ends at the item before it (the current item when nothing else of the block is left).
            let o = self.order.iter().position(|&x| x == id);
            self.next_tail = o.and_then(|o| o.checked_sub(1)).map(|k| self.order[k]);
        }
        self.items.remove(i);
        let Some(o) = self.order.iter().position(|&x| x == id) else { return false };
        self.order.remove(o);
        let was_current = match self.pos {
            Some(p) if o < p => {
                self.pos = Some(p - 1);
                false
            }
            Some(p) if o == p => {
                if p >= self.order.len() {
                    self.pos = if self.order.is_empty() { None } else { Some(0) };
                    // Past the end: nothing is current unless repeating.
                    if self.repeat == Repeat::Off {
                        self.pos = None;
                    }
                }
                true
            }
            _ => false,
        };
        self.prepare_wrap();
        was_current
    }

    /// Remove everything.
    pub fn clear(&mut self) {
        self.rev = self.rev.wrapping_add(1);
        self.wrap_order = None;
        self.items.clear();
        self.order.clear();
        self.pos = None;
        self.next_tail = None;
    }

    /// Move the item `id` by `delta` places in the play order (negative = earlier), the order the queue shows. An item that comes after the
    /// current one cannot be moved in front of it. The list follows when not shuffled (the list is then the play order).
    pub fn move_item(&mut self, id: u32, delta: i32) {
        let Some(o) = self.order.iter().position(|&x| x == id) else { return };
        let lo = match self.pos {
            Some(p) if o > p => p + 1,
            _ => 0,
        };
        let j = (o as i32 + delta).clamp(lo as i32, self.order.len() as i32 - 1) as usize;
        if o == j {
            return;
        }
        self.rev = self.rev.wrapping_add(1);
        self.wrap_order = None;
        let cur = self.current_id();
        let block = self.next_block();
        let moved = self.order.remove(o);
        self.order.insert(j, moved);
        self.after_reorder(cur, &block, &|x| x == id);
    }

    /// Move `ids` as one block, in the order they play, to right before item `before` (`None`: to the end of what the queue shows), as a
    /// drop of dragged rows does. The current item never moves and nothing is put in front of it: it goes on playing and what was dropped
    /// above it plays next. Ids that are not in the queue are ignored. Returns whether anything changed.
    pub fn move_items(&mut self, ids: &[u32], before: Option<u32>) -> bool {
        let cur = self.current_id();
        // On the last item of a shuffled round with repeat all, the queue shows the round to come: that is what is rearranged.
        if let Some(mut w) = self.wrap_order.take() {
            let changed = move_block(&mut w, &|id| ids.contains(&id) && Some(id) != cur, before, None);
            if w.first().copied() == cur && w.len() > 1 {
                w.swap(0, 1); // the item that ends this round does not start the next one
            }
            self.wrap_order = Some(w);
            if changed {
                self.rev = self.rev.wrapping_add(1);
            }
            return changed;
        }
        let moving = |id: u32| ids.contains(&id) && Some(id) != cur;
        let block = self.next_block();
        let mut order = core::mem::take(&mut self.order);
        // The end of the queue as shown: with repeat all, the items already played follow the rest, up to the current one.
        let end_before = cur.filter(|_| self.repeat == Repeat::All && before.is_none() && !self.shuffle);
        let changed = if end_before.is_some() {
            move_block(&mut order, &moving, end_before, None)
        } else {
            move_block(&mut order, &moving, before, cur)
        };
        self.order = order;
        if !changed {
            return false;
        }
        self.rev = self.rev.wrapping_add(1);
        self.after_reorder(cur, &block, &moving);
        true
    }

    /// The "play next" items still waiting, in the order they play.
    fn next_block(&self) -> Vec<u32> {
        let Some(t) = self.next_tail.and_then(|t| self.order.iter().position(|&x| x == t)) else {
            return Vec::new();
        };
        let from = self.pos.map_or(0, |p| p + 1);
        self.order.get(from..=t).map(<[u32]>::to_vec).unwrap_or_default()
    }

    /// The play order was rearranged (`moving` items, with `block` the "play next" items before that): keep the current item current, the
    /// "play next" block ending where its items do, and the list in step.
    fn after_reorder(&mut self, cur: Option<u32>, block: &[u32], moving: &dyn Fn(u32) -> bool) {
        self.pos = cur.and_then(|c| self.order.iter().position(|&x| x == c));
        // The block ends at its last item that stayed, or further on at those of its items moved right behind that one. An item taken out
        // of it no longer holds a place for later "play next"s.
        let from = self.pos.map_or(0, |p| p + 1);
        let ahead = &self.order[from.min(self.order.len())..];
        let stayed = ahead.iter().rposition(|x| block.contains(x) && !moving(*x)).map_or(0, |i| i + 1);
        let n = stayed + ahead[stayed..].iter().take_while(|x| block.contains(x)).count();
        self.next_tail = n.checked_sub(1).map(|i| ahead[i]);
        if !self.shuffle {
            let mut items = core::mem::take(&mut self.items);
            items.sort_by_key(|it| self.order.iter().position(|&x| x == it.id));
            self.items = items;
        }
        self.prepare_wrap();
    }

    /// Turn shuffle on or off. Turning it on keeps the current item first; turning it off restores list order
    /// (the current item stays current).
    pub fn set_shuffle(&mut self, on: bool, seed: u64) {
        if on == self.shuffle {
            return;
        }
        self.rev = self.rev.wrapping_add(1);
        self.wrap_order = None;
        self.next_tail = None;
        self.shuffle = on;
        let cur = self.current_id();
        if on {
            self.rng ^= seed | 1;
            let mut ids: Vec<u32> = self.items.iter().map(|i| i.id).filter(|i| Some(*i) != cur).collect();
            for i in (1..ids.len()).rev() {
                let j = self.rand(i + 1);
                ids.swap(i, j);
            }
            self.order.clear();
            if let Some(c) = cur {
                self.order.push(c);
                self.pos = Some(0);
            }
            self.order.extend(ids);
        } else {
            self.order = self.items.iter().map(|i| i.id).collect();
            self.pos = cur.and_then(|c| self.order.iter().position(|&o| o == c));
        }
        self.prepare_wrap();
    }

    /// The item that will play after the current one finishes by itself (repeat rules apply), without moving.
    pub fn peek_next(&self) -> Option<u32> {
        let p = self.pos?;
        match self.repeat {
            Repeat::One => self.order.get(p).copied(),
            Repeat::All if self.shuffle && p + 1 >= self.order.len() && self.order.len() > 1 => self
                .wrap_order
                .as_ref()
                .and_then(|o| o.first().copied())
                .or_else(|| self.order.first().copied()),
            Repeat::All => self.order.get((p + 1) % self.order.len().max(1)).copied(),
            Repeat::Off => self.order.get(p + 1).copied(),
        }
    }

    /// Move on to what [`Playlist::peek_next`] named (an item finished by itself). Returns it.
    pub fn advance(&mut self) -> Option<u32> {
        let id = self.peek_next()?;
        if self.pos.is_some_and(|p| p + 1 >= self.order.len()) {
            self.take_wrap();
        }
        self.set_current(id);
        Some(id)
    }

    /// The user asked for the next item: the one after the current, wrapping only with repeat All (repeat One
    /// does not stop it). With nothing current, the first.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Option<u32> {
        let Some(p) = self.pos else {
            let id = *self.order.first()?;
            self.pos = Some(0);
            return Some(id);
        };
        let n = self.order.len();
        let np = if p + 1 < n {
            p + 1
        } else if self.repeat == Repeat::All {
            self.take_wrap();
            0
        } else {
            return None;
        };
        self.pos = Some(np);
        self.prepare_wrap();
        self.order.get(np).copied()
    }

    /// What [`Playlist::next`] would go to, without moving: the real play order (shuffle, play-next, the wrap of repeat All).
    pub fn peek_user_next(&self) -> Option<u32> {
        let Some(p) = self.pos else { return self.order.first().copied() };
        if p + 1 < self.order.len() {
            self.order.get(p + 1).copied()
        } else if self.repeat == Repeat::All {
            self.wrap_order.as_ref().and_then(|o| o.first().copied()).or_else(|| self.order.first().copied())
        } else {
            None
        }
    }

    /// What [`Playlist::prev`] would go to, without moving (the current item itself at the very start without repeat All).
    pub fn peek_prev(&self) -> Option<u32> {
        let p = self.pos?;
        let np = if p > 0 {
            p - 1
        } else if self.repeat == Repeat::All {
            self.order.len() - 1
        } else {
            0
        };
        self.order.get(np).copied()
    }

    /// Whether "next" would go anywhere: an item after the current one, the wrap of repeat All, or the first item when nothing is current.
    pub fn can_next(&self) -> bool {
        match self.pos {
            None => !self.order.is_empty(),
            Some(p) => p + 1 < self.order.len() || (self.repeat == Repeat::All && !self.order.is_empty()),
        }
    }

    /// The user asked for the previous item: the one before, wrapping with repeat All; at the very start the
    /// current item again (start it over).
    pub fn prev(&mut self) -> Option<u32> {
        let p = self.pos?;
        let np = if p > 0 {
            p - 1
        } else if self.repeat == Repeat::All {
            self.order.len() - 1
        } else {
            0
        };
        self.pos = Some(np);
        self.prepare_wrap();
        self.order.get(np).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::format;

    fn list(n: usize) -> Playlist {
        let mut p = Playlist::new();
        for i in 0..n {
            p.add(&format!("t{i}"), &format!("src{i}"));
        }
        p
    }

    #[test]
    fn the_peeks_name_what_next_and_prev_will_play_with_shuffle_and_play_next() {
        for (shuffle, repeat) in [
            (false, Repeat::Off),
            (true, Repeat::Off),
            (false, Repeat::All),
            (true, Repeat::All),
            (true, Repeat::One),
        ] {
            let mut p = list(6);
            p.set_repeat(repeat);
            p.set_shuffle(shuffle, 7);
            assert_eq!(p.peek_user_next(), p.clone().next(), "nothing current");
            p.next();
            p.insert_next("queued", "srcq", None);
            for step in 0..14 {
                let want_next = p.clone().next();
                assert_eq!(p.peek_user_next(), want_next, "next {shuffle} {repeat:?} {step}");
                assert_eq!(p.peek_prev(), p.clone().prev(), "prev {shuffle} {repeat:?} {step}");
                if p.next().is_none() {
                    break;
                }
            }
        }
        // Play-next is what comes next.
        let mut p = list(4);
        p.next();
        let q = p.insert_next("queued", "srcq", None);
        assert_eq!(p.peek_user_next(), Some(q));
    }

    fn names(p: &Playlist) -> Vec<&str> {
        p.items().iter().map(|i| i.name.as_str()).collect()
    }

    #[test]
    fn plays_in_order_and_stops_at_the_end() {
        let mut p = list(3);
        assert_eq!(p.current(), None);
        assert_eq!(p.next(), Some(1));
        assert_eq!(p.peek_next(), Some(2));
        assert_eq!(p.advance(), Some(2));
        assert_eq!(p.advance(), Some(3));
        assert_eq!(p.peek_next(), None);
        assert_eq!(p.advance(), None);
        assert_eq!(p.current_id(), Some(3), "stays on the last item");
        assert_eq!(p.next(), None);
        assert_eq!(p.prev(), Some(2));
        assert_eq!(p.prev(), Some(1));
        assert_eq!(p.prev(), Some(1), "at the start, previous restarts the item");
    }

    #[test]
    fn repeat_modes() {
        let mut p = list(2);
        p.set_current(2);
        p.set_repeat(Repeat::All);
        assert_eq!(p.peek_next(), Some(1));
        assert_eq!(p.next(), Some(1));
        assert_eq!(p.prev(), Some(2), "previous wraps with repeat all");
        p.set_repeat(Repeat::One);
        assert_eq!(p.peek_next(), Some(2));
        assert_eq!(p.advance(), Some(2));
        assert_eq!(p.next(), None, "explicit next wraps only with repeat all");
        p.set_repeat(Repeat::All);
        assert_eq!(p.next(), Some(1));
        assert_eq!(Repeat::Off.cycled().cycled().cycled(), Repeat::Off);
    }

    #[test]
    fn add_remove_move() {
        let mut p = list(4);
        p.set_current(2);
        p.move_item(1, 3); // an item before the current one may go anywhere; one after it never in front of it
        assert_eq!(names(&p), ["t1", "t2", "t3", "t0"]);
        assert_eq!(p.current_id(), Some(2), "the current item stays current when the list is reordered");
        assert_eq!(p.peek_next(), Some(3));
        assert!(!p.remove(1), "removing an item before the current one keeps the current one");
        assert_eq!(p.current_id(), Some(2));
        assert!(p.remove(2), "removing the current item reports it");
        assert_eq!(p.current_id(), Some(3), "the next item took its place");
        assert!(p.remove(3));
        assert_eq!(p.current_id(), Some(4));
        assert!(p.remove(4));
        assert_eq!(p.current_id(), None, "ran off the end with repeat off");
        p.clear();
        assert!(p.is_empty() && p.peek_next().is_none());
        assert_eq!(p.add("x", "y"), 5, "ids are never reused");
    }

    #[test]
    fn play_next_inserts_after_the_current_item() {
        let mut p = list(3);
        p.set_current(1);
        let a = p.insert_after(None, "a", "sa", Some(77));
        let b = p.insert_after(Some(a), "b", "sb", None);
        assert_eq!(names(&p), ["t0", "a", "b", "t1", "t2"]);
        assert_eq!(p.get(a).unwrap().track, Some(77));
        assert_eq!(p.current_id(), Some(1));
        assert_eq!(p.peek_next(), Some(a));
        assert_eq!(p.advance(), Some(a));
        assert_eq!(p.advance(), Some(b));
        // In an empty list it becomes the first item; an item inserted before the current one keeps it current.
        let mut q = Playlist::new();
        let x = q.insert_after(None, "x", "sx", None);
        q.set_current(x);
        let y = q.insert_after(Some(x), "y", "sy", None);
        assert_eq!(names(&q), ["x", "y"]);
        assert_eq!((q.current_id(), q.peek_next()), (Some(x), Some(y)));
        // While shuffled it joins the play order right after the current item too.
        let mut s = list(10);
        s.set_current(4);
        s.set_shuffle(true, 5);
        let n = s.insert_after(None, "n", "sn", None);
        assert_eq!(s.peek_next(), Some(n));
        assert_eq!(s.current_id(), Some(4));
    }

    #[test]
    fn an_item_can_be_moved_to_play_next() {
        let mut p = list(5);
        p.set_current(2);
        p.move_after(5, None);
        assert_eq!(names(&p), ["t0", "t1", "t4", "t2", "t3"]);
        assert_eq!(p.current_id(), Some(2));
        assert_eq!(p.peek_next(), Some(5));
        p.move_after(1, Some(5));
        assert_eq!(p.peek_next(), Some(5));
        assert_eq!(p.advance(), Some(5));
        assert_eq!(p.advance(), Some(1));
        p.move_after(3, Some(3)); // itself: nothing
    }

    #[test]
    fn revision_counts_changes_to_the_list_only() {
        let mut p = list(3);
        let r = p.revision();
        p.set_current(2);
        p.next();
        assert_eq!(p.revision(), r, "moving the current item is not a change of the list");
        p.move_item(1, 1);
        assert_ne!(p.revision(), r);
        let r = p.revision();
        p.set_shuffle(true, 3);
        assert_ne!(p.revision(), r);
    }

    #[test]
    fn a_shuffled_round_never_ends_and_restarts_with_the_same_item() {
        for seed in 0..40u64 {
            let mut p = list(5);
            p.set_repeat(Repeat::All);
            p.set_current(1);
            p.set_shuffle(true, seed);
            let mut seq = alloc::vec![p.current_id().unwrap()];
            for _ in 0..30 {
                // What is announced as next is what plays.
                let peek = p.peek_next().unwrap();
                let got = p.advance().unwrap();
                assert_eq!(peek, got);
                seq.push(got);
            }
            for w in seq.windows(2) {
                assert_ne!(w[0], w[1], "seed {seed}: the same item twice in a row: {seq:?}");
            }
            // Every round of five plays all five.
            for round in seq.chunks_exact(5) {
                let mut r = round.to_vec();
                r.sort();
                assert_eq!(r, [1, 2, 3, 4, 5], "seed {seed}: {seq:?}");
            }
        }
    }

    #[test]
    fn shuffle_plays_everything_once_with_the_current_item_first() {
        let mut p = list(20);
        p.set_current(7);
        p.set_shuffle(true, 12345);
        assert!(p.shuffle());
        assert_eq!(p.current_id(), Some(7));
        let mut seen = alloc::vec![7];
        while let Some(id) = p.advance() {
            seen.push(id);
        }
        assert_eq!(seen.len(), 20);
        let mut sorted = seen.clone();
        sorted.sort();
        assert_eq!(sorted, (1..=20).collect::<Vec<_>>(), "every item exactly once");
        assert_ne!(seen, (7..=20).chain(1..7).collect::<Vec<_>>(), "and not in list order");
        // Turning it off keeps the current item and goes back to list order.
        p.set_shuffle(false, 0);
        assert_eq!(p.current_id(), Some(seen[19]));
        let cur = p.current_id().unwrap();
        assert_eq!(p.peek_next(), if cur == 20 { None } else { Some(cur + 1) });
        // An item added while shuffled joins the remaining play order.
        p.set_shuffle(true, 99);
        let id = p.add("late", "late");
        let mut rest = Vec::new();
        while let Some(i) = p.advance() {
            rest.push(i);
        }
        assert!(rest.contains(&id));
    }

    // ---- play next, and the queue as it plays ------------------------------------------------------------------------------

    fn upcoming(p: &Playlist) -> Vec<u32> {
        p.play_view().into_iter().skip(1).collect()
    }

    #[test]
    fn play_nexts_stack_in_the_order_they_were_added_ahead_of_the_rest() {
        let mut p = list(5); // 1..=5, playing 2
        p.set_current(2);
        let a = p.insert_next("a", "sa", None);
        let b = p.insert_next("b", "sb", None);
        let c = p.insert_next("c", "sc", None);
        assert_eq!(upcoming(&p), [a, b, c, 3, 4, 5], "first added plays first, then the old queue");
        // A queue item moved to play next goes behind them.
        p.move_next(5);
        assert_eq!(upcoming(&p), [a, b, c, 5, 3, 4]);
        // They play in that order.
        let walked: Vec<u32> = (0..6).map(|_| p.next().unwrap()).collect();
        assert_eq!(walked, [a, b, c, 5, 3, 4]);
    }

    #[test]
    fn the_play_next_block_resets_once_its_songs_have_played() {
        let mut p = list(4);
        p.set_current(1);
        let a = p.insert_next("a", "sa", None);
        assert_eq!(p.next(), Some(a));
        // `a` is playing, the block is spent: the next play-next goes right behind the current one, not behind a stale tail.
        let b = p.insert_next("b", "sb", None);
        assert_eq!(upcoming(&p), [b, 2, 3, 4]);
        p.next();
        p.next(); // on 2
        let c = p.insert_next("c", "sc", None);
        assert_eq!(upcoming(&p), [c, 3, 4]);
        // Removing the tail does not strand the block.
        let d = p.insert_next("d", "sd", None);
        p.remove(d);
        let e = p.insert_next("e", "se", None);
        assert_eq!(upcoming(&p), [c, e, 3, 4]);
        // Nothing playing: play nexts stack at the front, still in order.
        let mut q = Playlist::new();
        let x = q.add("x", "sx");
        let first = q.insert_next("p", "sp", None);
        let second = q.insert_next("q", "sq", None);
        assert_eq!(q.play_view(), [first, second, x]);
    }

    #[test]
    fn play_nexts_are_not_shuffled_and_stay_ahead_of_the_shuffled_rest() {
        let mut p = list(12);
        p.set_current(3);
        p.set_shuffle(true, 99);
        let a = p.insert_next("a", "sa", None);
        let b = p.insert_next("b", "sb", None);
        let v = upcoming(&p);
        assert_eq!(&v[..2], [a, b], "ahead of the shuffled auto-queue, in order");
        assert_eq!(v.len(), 13);
        let walked: Vec<u32> = (0..13).map(|_| p.next().unwrap()).collect();
        assert_eq!(&walked[..2], [a, b]);
        assert_eq!(walked, v);
    }

    #[test]
    fn the_queue_view_is_what_next_does_shuffled_or_not_with_every_repeat() {
        for shuffle in [false, true] {
            for repeat in [Repeat::Off, Repeat::All, Repeat::One] {
                for start in [1u32, 4, 6] {
                    let mut p = list(6);
                    p.set_current(start);
                    p.set_repeat(repeat);
                    if shuffle {
                        p.set_shuffle(true, 7 + start as u64);
                    }
                    let view = p.play_view();
                    assert_eq!(view[0], start, "now playing is on top");
                    let expect = match (shuffle, repeat) {
                        (false, Repeat::All) => 6,
                        (false, _) => 6 - (start as usize - 1),
                        (true, _) => 6, // shuffled: the current song first, then the other five (a decided next round adds more)
                    };
                    assert!(view.len() >= expect.min(6) || shuffle, "{shuffle} {repeat:?} {start}: {view:?}");
                    // Walk Next through the view: it lands on exactly those items, in that order, then stops (or wraps, with repeat all).
                    let mut got = Vec::new();
                    for _ in 1..view.len() {
                        got.push(p.next().expect("next goes where the view says"));
                    }
                    assert_eq!(got, view[1..], "{shuffle} {repeat:?} from {start}");
                    if repeat == Repeat::Off || (repeat == Repeat::One && !view.is_empty()) {
                        // Past the view there is nothing more with repeat off.
                        if repeat == Repeat::Off {
                            assert_eq!(p.next(), None);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn moving_in_the_queue_view_moves_in_the_play_order_and_never_in_front_of_the_current_song() {
        let mut p = list(5);
        p.set_current(2);
        p.move_item(4, -5);
        assert_eq!(upcoming(&p), [4, 3, 5], "stops right behind the current song");
        p.set_shuffle(true, 5);
        let list_before: Vec<u32> = p.items().iter().map(|i| i.id).collect();
        let before = upcoming(&p);
        let last = *before.last().unwrap();
        p.move_item(last, -1);
        let after = upcoming(&p);
        assert_eq!(after[after.len() - 2], last, "shuffled: the play order itself moves");
        assert_eq!(
            p.items().iter().map(|i| i.id).collect::<Vec<_>>(),
            list_before,
            "the list keeps its order"
        );
    }

    /// A playlist of `n` items (ids 1 to n) standing on item `cur`.
    fn standing(n: u32, cur: u32) -> Playlist {
        let mut p = Playlist::new();
        for i in 1..=n {
            p.add(&alloc::format!("{i}"), "s");
        }
        assert!(p.set_current(cur));
        p
    }

    /// Every item `next` visits from here on, without repeat.
    fn walk(p: &Playlist) -> Vec<u32> {
        let mut q = p.clone();
        let mut v = alloc::vec![q.current_id().unwrap()];
        while let Some(id) = q.next() {
            v.push(id);
        }
        v
    }

    #[test]
    fn a_block_of_items_moves_together_and_the_current_one_stays() {
        let mut p = standing(6, 2);
        let rev = p.revision();
        // Picked in any order, they keep the order they play in.
        assert!(p.move_items(&[6, 4], Some(3)));
        assert_ne!(p.revision(), rev);
        assert_eq!(p.play_view(), [2, 4, 6, 3, 5]);
        assert_eq!(walk(&p), p.play_view());
        assert_eq!(p.current_id(), Some(2));
        assert_eq!(
            p.items().iter().map(|i| i.id).collect::<Vec<_>>(),
            [1, 2, 4, 6, 3, 5],
            "the list follows"
        );
        // To the end; in front of an item that moves along; in front of the current one (it plays next then).
        assert!(p.move_items(&[4], None));
        assert_eq!(p.play_view(), [2, 6, 3, 5, 4]);
        assert!(p.move_items(&[3, 4], Some(3)));
        assert_eq!(p.play_view(), [2, 6, 3, 4, 5]);
        assert!(p.move_items(&[5], Some(2)));
        assert_eq!(p.play_view(), [2, 5, 6, 3, 4]);
        // The current item does not move, alone or with others; a move to where they are, or of nothing known, changes nothing.
        assert!(!p.move_items(&[2], None));
        assert!(p.move_items(&[2, 5], None));
        assert_eq!(p.play_view(), [2, 6, 3, 4, 5]);
        let rev = p.revision();
        assert!(!p.move_items(&[6], Some(3)));
        assert!(!p.move_items(&[99], None));
        assert!(!p.move_items(&[3], Some(99)));
        assert_eq!((p.revision(), p.play_view()), (rev, alloc::vec![2, 6, 3, 4, 5]));
    }

    #[test]
    fn a_shuffled_queue_is_rearranged_in_its_play_order_only() {
        let mut p = standing(6, 1);
        p.set_shuffle(true, 7);
        let v = p.play_view();
        let list: Vec<u32> = p.items().iter().map(|i| i.id).collect();
        assert!(p.move_items(&[v[5]], Some(v[1])));
        assert_eq!(p.play_view(), [v[0], v[5], v[1], v[2], v[3], v[4]]);
        assert_eq!(walk(&p), p.play_view());
        assert_eq!(p.items().iter().map(|i| i.id).collect::<Vec<_>>(), list, "the unshuffled list is kept");
    }

    #[test]
    fn with_repeat_all_the_wrap_is_rearranged_as_it_is_shown() {
        let mut p = standing(5, 3);
        p.set_repeat(Repeat::All);
        assert_eq!(p.play_view(), [3, 4, 5, 1, 2]);
        assert!(p.move_items(&[4], None));
        assert_eq!(p.play_view(), [3, 5, 1, 2, 4], "the end is after the items already played");
        assert!(p.move_items(&[2], Some(5)));
        assert_eq!(p.play_view(), [3, 2, 5, 1, 4]);
        // Shuffled, on the last item: the round to come.
        let mut p = standing(5, 1);
        p.set_repeat(Repeat::All);
        p.set_shuffle(true, 3);
        while p.can_next() && p.play_view().len() != 6 {
            p.next();
        }
        let v = p.play_view();
        let last = *v[1..].iter().rfind(|x| **x != v[0]).unwrap();
        assert!(p.move_items(&[last], Some(v[1])));
        let w = p.play_view();
        assert_eq!((w[0], w[1], w.len()), (v[0], last, 6));
        assert_eq!(p.peek_user_next(), Some(last));
        assert_eq!(p.next(), Some(last));
    }

    #[test]
    fn the_play_next_block_survives_a_rearrangement() {
        let fresh = || {
            let mut p = standing(4, 1);
            let a = p.insert_next("a", "s", None);
            let b = p.insert_next("b", "s", None);
            (p, a, b)
        };
        // Its last item dragged away: the next "play next" goes behind the one that is left, not behind the one that went.
        let (mut p, a, b) = fresh();
        p.move_items(&[b], None);
        let c = p.insert_next("c", "s", None);
        assert_eq!(p.play_view(), [1, a, c, 2, 3, 4, b]);
        // All of it gone: right behind the current item.
        let (mut p, a, b) = fresh();
        p.move_items(&[a, b], None);
        let c = p.insert_next("c", "s", None);
        assert_eq!(p.play_view(), [1, c, 2, 3, 4, a, b]);
        // Swapped within it, by a drag and by a step: still both ahead of the new one.
        let (mut p, a, b) = fresh();
        p.move_items(&[b], Some(a));
        let c = p.insert_next("c", "s", None);
        assert_eq!(p.play_view(), [1, b, a, c, 2, 3, 4]);
        let (mut p, a, b) = fresh();
        p.move_item(a, 1);
        let c = p.insert_next("c", "s", None);
        assert_eq!(p.play_view(), [1, b, a, c, 2, 3, 4]);
        // Something dropped into it belongs to what comes first now.
        let (mut p, a, b) = fresh();
        p.move_items(&[4], Some(b));
        let c = p.insert_next("c", "s", None);
        assert_eq!(p.play_view(), [1, a, 4, b, c, 2, 3]);
    }
}
