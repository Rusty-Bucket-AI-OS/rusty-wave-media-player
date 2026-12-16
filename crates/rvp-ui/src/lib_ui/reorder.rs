//! Moving rows of the queue, of a saved playlist or of the list of playlists: by dragging them (one row, or every picked one), and with
//! Alt+Up and Alt+Down. A drop is a *gap*: `0` is in front of the first row, `n` behind the last.
use super::geom::Geom;
use super::rows::EntKind;
use super::{LibDrag, UiCommand};
use crate::gfx::{FrameBuffer, Paint, RectF, fade};
use crate::model::UiModel;
use crate::tk as t;
use crate::ui::Ui;
use alloc::vec::Vec;

/// How close to the top or bottom of the list a drag scrolls it, and the fastest it goes (design pixels, per second).
const EDGE: f32 = 44.0;
const EDGE_SPEED: f32 = 900.0;

/// `rows` moved as one block to gap `gap` of a list of `n`: the new order as old indices, and where the block begins. `None` if
/// that is where they are.
fn moved(rows: &[usize], gap: usize, n: usize) -> Option<(Vec<usize>, usize)> {
    let at = (0..gap.min(n)).filter(|i| !rows.contains(i)).count();
    let mut order: Vec<usize> = (0..n).filter(|i| !rows.contains(i)).collect();
    order.splice(at..at, rows.iter().copied());
    order.iter().enumerate().any(|(i, &o)| i != o).then_some((order, at))
}

impl Ui {
    /// Entity `i` is a row that can be moved.
    pub(crate) fn movable(&self, i: usize) -> bool {
        self.lib.rows.as_ref().and_then(|r| r.ents.get(i)).is_some_and(|e| {
            matches!(e.kind, EntKind::Queue(_) | EntKind::PlEntry { .. } | EntKind::Playlist(_))
        })
    }

    /// The rows that move when row `i` is dragged: all picked ones if it is one of them, else itself. What is playing stays on top of the
    /// queue.
    fn rows_with(&self, i: usize, model: &UiModel) -> Vec<usize> {
        let mut v: Vec<usize> =
            if self.lib.multi.contains(i) { self.lib.multi.indices().collect() } else { alloc::vec![i] };
        v.retain(|&r| !self.pinned(r, model) && self.movable(r));
        v
    }

    /// Row `i` is the queue's current item.
    fn pinned(&self, i: usize, model: &UiModel) -> bool {
        let kind = self.lib.rows.as_ref().and_then(|r| r.ents.get(i)).map(|e| e.kind);
        matches!(kind, Some(EntKind::Queue(id)) if i == 0 && model.playlist.first().is_some_and(|e| e.current && e.id == id))
    }

    /// The gap a drop at window height `y` goes into.
    fn gap_at(&self, y: f32, g: &Geom, model: &UiModel) -> usize {
        let Some(rows) = &self.lib.rows else { return 0 };
        let by = y - g.m.body.y + self.lib.scroll;
        let gap =
            (0..rows.ents.len()).collect::<Vec<_>>().partition_point(|&i| rows.ent_rect(i, &g.m).cy() <= by);
        gap.max(usize::from(self.pinned(0, model)))
    }

    /// The pointer moved during a drag of rows.
    pub(crate) fn drag_rows(&mut self, y: f32, g: &Geom, model: &UiModel) {
        let Some(LibDrag::Reorder { from, to, grab_y, moved }) = self.lib.drag else { return };
        let starts = !moved && (y - grab_y).abs() > 8.0 * self.scale;
        if starts && !self.lib.multi.contains(from) {
            self.lib.multi.clear();
        }
        let moved = moved || starts;
        let to = if moved { self.gap_at(y, g, model) } else { to };
        self.lib.drag = Some(LibDrag::Reorder { from, to, grab_y, moved });
        self.dirty = true;
    }

    /// While rows are dragged near the top or bottom of the list it scrolls, faster the nearer. True if it moved.
    pub(crate) fn drag_scroll_tick(&mut self, dt_us: i64, model: &UiModel) -> bool {
        let Some(LibDrag::Reorder { moved: true, .. }) = self.lib.drag else { return false };
        let (Some((_, y)), Some(g)) = (self.pointer, self.lib.last_geom.clone()) else { return false };
        let (edge, body) = (EDGE * self.scale, g.m.body);
        let pull = if y < body.y + edge {
            (y - body.y - edge) / edge
        } else if y > body.bottom() - edge {
            (y - body.bottom() + edge) / edge
        } else {
            return false;
        };
        let step = pull.clamp(-1.0, 1.0) * EDGE_SPEED * self.scale * dt_us as f32 / 1_000_000.0;
        let was = self.lib.scroll;
        self.lib.scroll = (was + step).clamp(0.0, self.max_scroll(&g));
        if self.lib.scroll == was {
            return false;
        }
        self.drag_rows(y, &g, model);
        true
    }

    /// The dragged rows were let go.
    pub(crate) fn drop_rows(&mut self, from: usize, gap: usize, model: &UiModel) {
        let rows = self.rows_with(from, model);
        self.move_rows(&rows, gap, from, model);
    }

    /// Alt+Up or Alt+Down: move the row the keyboard is on, or the picked ones, by one place.
    pub(crate) fn step_rows(&mut self, i: usize, up: bool, model: &UiModel) {
        let rows = self.rows_with(i, model);
        let (Some(&first), Some(&last)) = (rows.first(), rows.last()) else { return };
        let gap = if up { first.saturating_sub(1) } else { last + 2 };
        let gap = gap.max(usize::from(self.pinned(0, model)));
        self.move_rows(&rows, gap, i, model);
    }

    /// Move `rows` (in list order) to `gap`: tell the application, and keep the picks and the keyboard's row on what moved.
    fn move_rows(&mut self, rows: &[usize], gap: usize, focus: usize, model: &UiModel) {
        let Some(r) = &mut self.lib.rows else { return };
        let n = r.ents.len();
        let gap = gap.min(n);
        let (Some(&first), Some((order, at))) = (rows.first(), moved(rows, gap, n)) else { return };
        let kinds: Vec<EntKind> = r.ents.iter().map(|e| e.kind).collect();
        let before = kinds.get(gap).copied();
        let cmd = match kinds[first] {
            EntKind::Queue(_) => UiCommand::MoveQueue {
                ids: rows
                    .iter()
                    .filter_map(|&i| if let EntKind::Queue(q) = kinds[i] { Some(q) } else { None })
                    .collect(),
                before: before.and_then(|k| if let EntKind::Queue(q) = k { Some(q) } else { None }),
            },
            EntKind::Playlist(_) => UiCommand::MovePlaylists {
                ids: rows
                    .iter()
                    .filter_map(|&i| if let EntKind::Playlist(p) = kinds[i] { Some(p) } else { None })
                    .collect(),
                before: before.and_then(|k| if let EntKind::Playlist(p) = k { Some(p) } else { None }),
            },
            EntKind::PlEntry { pl, .. } => {
                UiCommand::MovePlaylistEntries { pl, indices: rows.to_vec(), before: gap }
            }
            _ => return,
        };
        // The rows on screen follow at once: rebuilding them after the application has moved the items finds the picks by what they are
        // (an entry of a playlist is only known by its place, so there the picks are set to the new places and the rows left alone).
        if !matches!(kinds[first], EntKind::PlEntry { .. }) {
            for (e, &o) in r.ents.iter_mut().zip(&order) {
                e.kind = kinds[o];
            }
        }
        if !self.lib.multi.is_empty() {
            self.lib.multi.set_range(at, rows.len());
        }
        self.lib.sel = order.iter().position(|&o| o == focus).or(self.lib.sel);
        self.lib.commands.push(cmd);
        self.dirty = true;
        let _ = model;
    }

    /// The line where dragged rows would land, an edge around each of them, and how many there are.
    pub(crate) fn draw_drag_rows(&mut self, fb: &mut FrameBuffer, g: &Geom, model: &UiModel) {
        let Some(LibDrag::Reorder { from, to, moved: true, .. }) = self.lib.drag else { return };
        let dragged = self.rows_with(from, model);
        let Some(rows) = &self.lib.rows else { return };
        let (s, body, n) = (self.scale, g.m.body, rows.ents.len());
        if n == 0 || dragged.is_empty() {
            return;
        }
        let r = rows.ent_rect(to.min(n - 1), &g.m);
        let y = body.y - self.lib.scroll + if to < n { r.y } else { r.bottom() };
        let y = y.clamp(body.y + 2.0 * s, body.bottom() - 2.0 * s);
        let x = body.x + r.x;
        let line = RectF::new(x, y - 1.5 * s, r.w, 3.0 * s);
        fb.fill_rrect(line, 1.5 * s, Paint::Solid(t::cyan_500()), 0.95);
        fb.fill_rrect(
            RectF::new(x - 3.0 * s, y - 4.0 * s, 8.0 * s, 8.0 * s),
            4.0 * s,
            Paint::Solid(t::cyan_500()),
            1.0,
        );
        for (_, f) in self.lib.visible.iter().filter(|(i, _)| dragged.contains(i)) {
            fb.stroke_rrect(*f, 10.0 * s, 1.5 * s, fade(t::cyan_500(), 0.7), 1.0);
        }
        if let (true, Some((px, py))) = (dragged.len() > 1, self.pointer) {
            let label = alloc::format!("{} items", dragged.len());
            let w = self.text_w(crate::font::Face::SansBold, 12.0, &label, 0.0) + 20.0 * s;
            let chip = RectF::new(px + 14.0 * s, py + 10.0 * s, w, 24.0 * s);
            fb.fill_rrect(chip, 12.0 * s, Paint::Solid(t::ink_600()), 1.0);
            fb.stroke_rrect(chip, 12.0 * s, 1.0 * s, t::cyan_500(), 1.0);
            let (tx, ty) = (chip.x + 10.0 * s, chip.cy());
            self.text(fb, crate::font::Face::SansBold, 12.0, tx, ty, &label, t::text_strong(), 1.0, 0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::moved;

    #[test]
    fn a_block_lands_in_the_gap() {
        assert_eq!(moved(&[0], 3, 4), Some((alloc::vec![1, 2, 0, 3], 2)));
        assert_eq!(moved(&[1, 3], 0, 4), Some((alloc::vec![1, 3, 0, 2], 0)));
        assert_eq!(moved(&[0, 2], 4, 4), Some((alloc::vec![1, 3, 0, 2], 2)));
        // Where they are already: in front of, behind, or (a block) inside themselves.
        for gap in [1, 2, 3] {
            assert_eq!(moved(&[1, 2], gap, 4), None);
        }
        assert_eq!(moved(&[1, 3], 2, 4), Some((alloc::vec![0, 1, 3, 2], 1)));
    }
}
