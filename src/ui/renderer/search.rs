//! Search bar over the focused pane.

use super::text::tail_slice_for_width;
use super::{scaled_f32, scaled_i32, scaled_u32, SearchState, TextCursor};
use crate::terminal::layout::Rect;
use crate::theme::Palette;
use crate::ui::canvas::Canvas;
use crate::ui::font::{CellMetrics, FontAtlas, FontFace};
use crate::ui::icons::IconKind;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_search_bar(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    metrics: CellMetrics,
    anchor: Rect,
    search: &SearchState,
    match_count: usize,
    scale: f64,
) -> Option<TextCursor> {
    // Strictly contain the search bar inside the focused pane's grid so even triple-split
    // 480px windows never overlap a sibling pane.
    let margin = scaled_i32(6, scale).min((anchor.w as i32) / 10);
    let max_in_pane = (anchor.w as i32 - margin * 2).max(0);
    let bw = scaled_i32(340, scale).min(max_in_pane);
    if bw < scaled_i32(48, scale) {
        return None;
    }
    // Snap bar height cleanly to 2 terminal cell rows (clamped) so its bottom edge aligns with
    // row boundaries rather than cutting mid-glyph across row 2.
    let bh = (metrics.cell_h as i32 * 2)
        .clamp(scaled_i32(28, scale), scaled_i32(38, scale))
        .min((anchor.h as i32).max(scaled_i32(24, scale)));
    let bx = anchor.x as i32 + anchor.w as i32 - bw - margin;
    let by = anchor.y as i32;
    let r = scaled_i32(4, scale).clamp(4, 8);
    let caret_w = scaled_i32(2, scale).max(2);
    canvas.set_clip(
        anchor.x as i32,
        anchor.y as i32,
        anchor.w as i32,
        anchor.h as i32,
    );
    canvas.fill_rounded_rect(
        bx,
        by,
        bw,
        bh,
        r,
        palette.chrome_elevated,
        Some(palette.border_active),
    );
    let sz_tag = scaled_f32(11.5, scale);
    let sz_txt = scaled_f32(12.0, scale);
    let asc = fonts.mono_ascent(sz_txt);
    let base_y = by + (bh + asc) / 2 - 1;
    let ico_sz = scaled_u32(14, scale);
    let ico_x = bx + scaled_i32(8, scale);
    canvas.draw_icon(
        IconKind::Search,
        ico_x,
        by + (bh - ico_sz as i32) / 2,
        ico_sz,
        palette.beacon_ink,
        bx + bw - scaled_i32(6, scale),
    );
    let compact = bw < scaled_i32(230, scale);
    let end = if compact {
        ico_x + ico_sz as i32
    } else {
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            "[find]",
            ico_x + ico_sz as i32 + scaled_i32(6, scale),
            base_y,
            sz_tag,
            palette.beacon_ink,
            bx + bw - scaled_i32(8, scale),
        )
    };
    let count_lbl = if search.query.is_empty() {
        String::new()
    } else if match_count > 0 {
        format!(
            "[{}/{}]",
            (search.active_match % match_count) + 1,
            match_count
        )
    } else {
        "[0]".to_string()
    };
    let count_w = if count_lbl.is_empty() {
        0
    } else {
        fonts.measure_text(FontFace::MonoBold, &count_lbl, sz_tag) as i32 + scaled_i32(8, scale)
    };
    let text_x = end + scaled_i32(6, scale);
    let text_max = (bx + bw - scaled_i32(8, scale) - count_w).max(text_x);
    let text_avail = (text_max - text_x - caret_w - 2).max(0);
    let shown_query = if search.query.is_empty() {
        if compact {
            "find..."
        } else {
            "type to search viewport..."
        }
    } else if text_avail > 0 {
        tail_slice_for_width(
            fonts,
            FontFace::MonoRegular,
            &search.query,
            sz_txt,
            text_avail,
        )
    } else {
        ""
    };
    let q_end = if text_avail > 0 {
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            shown_query,
            text_x,
            base_y,
            sz_txt,
            if search.query.is_empty() {
                palette.fg_dim
            } else {
                palette.fg
            },
            text_max,
        )
    } else {
        text_x
    };
    let caret_x = if search.query.is_empty() {
        text_x
    } else {
        (q_end + 2).min(text_max - caret_w)
    };
    let caret_y = by + scaled_i32(7, scale);
    let caret_h = bh - scaled_i32(14, scale);
    if !search.query.is_empty() {
        if text_avail >= caret_w {
            canvas.fill_rect(caret_x, caret_y, caret_w, caret_h, palette.beacon_ink);
        }
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &count_lbl,
            (bx + bw - count_w).max(bx + scaled_i32(6, scale)),
            base_y,
            sz_tag,
            if match_count > 0 {
                palette.ok_ink
            } else {
                palette.fg_dim
            },
            bx + bw - scaled_i32(6, scale),
        );
    }
    canvas.reset_clip();
    Some(TextCursor {
        rect: Rect {
            x: caret_x.max(0) as u32,
            y: caret_y.max(0) as u32,
            w: caret_w as u32,
            h: caret_h.max(1) as u32,
        },
        font_px: sz_txt,
    })
}
