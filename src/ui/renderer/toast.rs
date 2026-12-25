//! Short notice above the status bar.

use super::{scaled_f32, scaled_i32, scaled_u32, Toast, ToastKind};
use crate::theme::Palette;
use crate::ui::canvas::Canvas;
use crate::ui::font::{FontAtlas, FontFace};
use crate::ui::icons::IconKind;

pub(super) fn render_toast(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    width: u32,
    y: u32,
    toast: &Toast,
    scale: f64,
) {
    let (ico, tag, col) = match toast.kind {
        ToastKind::Ok => (IconKind::CheckCircle, "[ok]", palette.ok_ink),
        ToastKind::Info => (IconKind::Info, "[i]", palette.steel_ink),
        ToastKind::Warn => (IconKind::AlertTriangle, "[!]", palette.warn_ink),
        ToastKind::Fail => (IconKind::XCircle, "[x]", palette.fault_ink),
    };
    let sz = scaled_f32(12.0, scale);
    let ico_sz = scaled_u32(14, scale);
    let msg_w = fonts.measure_text(FontFace::MonoRegular, &toast.message, sz) as i32;
    let tag_w = fonts.measure_text(FontFace::MonoBold, tag, sz) as i32;
    let bw = (ico_sz as i32 + tag_w + msg_w + scaled_i32(34, scale))
        .min(width as i32 - scaled_i32(32, scale));
    let bh = scaled_i32(30, scale);
    let bx = width as i32 - bw - scaled_i32(12, scale);
    let by = y as i32;
    canvas.fill_rounded_rect(
        bx,
        by,
        bw,
        bh,
        scaled_i32(4, scale).clamp(4, 8),
        palette.chrome_elevated,
        Some(col),
    );
    let base_y = by + (bh + fonts.mono_ascent(sz)) / 2 - 1;
    let ix = bx + scaled_i32(9, scale);
    canvas.draw_icon(
        ico,
        ix,
        by + (bh - ico_sz as i32) / 2,
        ico_sz,
        col,
        bx + bw - 6,
    );
    let nx = canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        tag,
        ix + ico_sz as i32 + scaled_i32(6, scale),
        base_y,
        sz,
        col,
        bx + bw - 6,
    );
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        &toast.message,
        nx + scaled_i32(7, scale),
        base_y,
        sz,
        palette.fg,
        bx + bw - scaled_i32(8, scale),
    );
}
