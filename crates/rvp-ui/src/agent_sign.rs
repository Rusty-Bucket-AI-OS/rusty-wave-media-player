//! The sign that an AI agent is connected: a small pill in the window's top right corner, in the strip above the header's controls (a phone's
//! header has no such strip: there it is just under the header).
//! It is not a control: it only says that something other than the person may be working the player.
use crate::font::Face;
use crate::gfx::{FrameBuffer, Paint, RectF, fade};
use crate::model::UiModel;
use crate::tk as t;
use crate::ui::Ui;

/// What it says.
const LABEL: &str = "Agent connected";

impl Ui {
    /// Draw the sign at opacity `a`, under `top` and at the right edge of a window `w` pixels wide, if an agent is connected.
    pub(crate) fn draw_agent_sign(
        &mut self,
        fb: &mut FrameBuffer,
        model: &UiModel,
        (w, top): (f32, f32),
        a: f32,
    ) {
        if model.app.agents != Some(true) || a <= 0.005 {
            return;
        }
        let s = self.scale;
        let (size, h) = (11.0, 18.0 * s);
        let pw = self.text_w(Face::SansMedium, size, LABEL, 0.2) + 30.0 * s;
        let r = RectF::new(w - pw - 12.0 * s, top + 4.0 * s, pw, h);
        fb.fill_rrect(r, h * 0.5, Paint::Solid(fade(t::ink_800(), 0.92)), a);
        fb.stroke_rrect(r, h * 0.5, 1.0 * s, t::border_subtle(), a);
        let dot = 6.0 * s;
        let d = RectF::new(r.x + 9.0 * s, r.cy() - dot * 0.5, dot, dot);
        fb.fill_rrect(d, dot * 0.5, Paint::Solid(t::cyan_500()), a);
        self.text(fb, Face::SansMedium, size, d.right() + 5.0 * s, r.cy(), LABEL, t::text_body(), a, 0.2);
    }
}
