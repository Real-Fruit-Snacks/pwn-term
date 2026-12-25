//! Text an input method is still composing, drawn where it will be inserted.

use super::{scaled_i32, TextCursor};
use crate::theme::Palette;
use crate::ui::canvas::Canvas;
use crate::ui::font::{FontAtlas, FontFace};

/// Draw `text` over a finished frame at `cursor`. `caret` is a byte offset into `text`.
#[allow(clippy::too_many_arguments)]
pub fn render_preedit(
    buf: &mut [u32],
    width: u32,
    height: u32,
    palette: &Palette,
    fonts: &mut FontAtlas,
    cursor: &TextCursor,
    text: &str,
    caret: Option<usize>,
    scale: f64,
) {
    if text.is_empty() {
        return;
    }
    let mut canvas = Canvas::new(buf, width, height);
    let line = scaled_i32(1, scale).max(1);
    let size = cursor.font_px;
    let text_w = fonts.measure_text(FontFace::MonoRegular, text, size) as i32;
    let w = text_w + line * 2;
    let h = cursor.rect.h as i32;
    // Keep the end in view when the text is wider than the room to the right.
    let x = (cursor.rect.x as i32).min(width as i32 - w);
    let y = cursor.rect.y as i32;
    let base_y = y + (h + fonts.mono_ascent(size)) / 2 - 1;
    canvas.fill_rect(x, y, w, h, palette.chrome_elevated);
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        text,
        x,
        base_y,
        size,
        palette.fg,
        x + w,
    );
    canvas.fill_rect(x, y + h - line * 2, w, line, palette.beacon_ink);
    if let Some(before) = caret.and_then(|at| text.get(..at)) {
        let caret_x = x + fonts.measure_text(FontFace::MonoRegular, before, size) as i32;
        canvas.fill_rect(caret_x, y, line * 2, h, palette.beacon_ink);
    }
}
