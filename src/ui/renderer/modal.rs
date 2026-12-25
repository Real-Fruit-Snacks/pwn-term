//! Command palette and its placeholder prompt.

use super::text::{tail_slice_for_width, wrap_mono_lines};
use super::{scaled_f32, scaled_i32, scaled_u32, TextCursor};
use crate::terminal::layout::Rect;
use crate::theme::{Palette, Rgb};
use crate::ui::canvas::Canvas;
use crate::ui::font::{FontAtlas, FontFace};
use crate::ui::icons::IconKind;
use crate::ui::palette::{BadgeKind, CommandPalette, PlaceholderPrompt};

/// Where the modal is, and the sizes its parts share.
struct ModalBox {
    mx: i32,
    my: i32,
    mw: i32,
    mh: i32,
    ctrl_r: i32,
    caret_w: i32,
    scale: f64,
}

/// Draw the palette. Returns how many result rows fit and where typed text appears.
pub(super) fn render_palette_modal(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    width: u32,
    height: u32,
    modal: &CommandPalette,
    scale: f64,
) -> (usize, TextCursor) {
    // Dim backdrop
    canvas.fill_rect_alpha(
        0,
        0,
        width as i32,
        height as i32,
        Rgb::from_hex(0x000000),
        145,
    );

    let mw = (width as i32 - scaled_i32(80, scale)).clamp(
        scaled_i32(420, scale).min(width as i32 - 16),
        scaled_i32(780, scale),
    );
    let mh = if modal.placeholder_prompt.is_some() {
        scaled_i32(232, scale).min(height as i32 - scaled_i32(64, scale))
    } else {
        (height as i32 - scaled_i32(120, scale)).clamp(
            scaled_i32(240, scale).min(height as i32 - 32),
            scaled_i32(540, scale),
        )
    };
    let mx = (width as i32 - mw) / 2;
    let my = ((height as i32 - mh) / 3).max(scaled_i32(46, scale));
    let modal_r = scaled_i32(6, scale).clamp(6, 12);
    let ctrl_r = scaled_i32(4, scale).clamp(4, 8);
    let caret_w = scaled_i32(2, scale).max(2);

    canvas.fill_rounded_rect(
        mx,
        my,
        mw,
        mh,
        modal_r,
        palette.chrome_elevated,
        Some(palette.control_border),
    );
    // Inset horizon rule strictly inside the rounded top corners so it never overhangs 1px.
    let rule_h = scaled_i32(2, scale).max(2);
    let rule_inset = crate::ui::canvas::corner_inset(0, mh, modal_r) + 1;
    canvas.draw_horizon_rule(
        mx + rule_inset,
        my + 1,
        (mw - rule_inset * 2).max(1),
        rule_h,
        palette,
    );

    let area = ModalBox {
        mx,
        my,
        mw,
        mh,
        ctrl_r,
        caret_w,
        scale,
    };
    if let Some(prompt) = &modal.placeholder_prompt {
        let text_cursor =
            render_placeholder_prompt(canvas, fonts, palette, prompt, modal.reveal_secrets, &area);
        return (1, text_cursor);
    }

    let hint_y = my + scaled_i32(44, scale) + scaled_i32(6, scale);
    let list_top = hint_y + scaled_i32(22, scale);
    let preview_h = scaled_i32(60, scale);
    let list_bottom = my + mh - preview_h - scaled_i32(10, scale);
    let text_cursor = render_query_row(canvas, fonts, palette, modal, &area);
    render_hint_row(canvas, fonts, palette, modal, &area, hint_y);
    let max_rows = render_results(canvas, fonts, palette, modal, &area, list_top, list_bottom);
    let preview_y = my + mh - preview_h - scaled_i32(4, scale);
    render_preview(canvas, fonts, palette, modal, &area, preview_y);
    (max_rows, text_cursor)
}

/// Draw the caret of a one-line input that starts at `y` and is `h` high.
fn draw_caret(
    canvas: &mut Canvas<'_>,
    palette: &Palette,
    area: &ModalBox,
    x: i32,
    y: i32,
    h: i32,
    font_px: f32,
) -> TextCursor {
    let y = y + scaled_i32(7, area.scale);
    let h = h - scaled_i32(14, area.scale);
    canvas.fill_rect(x, y, area.caret_w, h, palette.beacon_ink);
    TextCursor {
        rect: Rect {
            x: x.max(0) as u32,
            y: y.max(0) as u32,
            w: area.caret_w as u32,
            h: h.max(1) as u32,
        },
        font_px,
    }
}

/// Inline placeholder fill mode (when a playbook command still has `<Placeholder>`).
fn render_placeholder_prompt(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    prompt: &PlaceholderPrompt,
    reveal_secrets: bool,
    area: &ModalBox,
) -> TextCursor {
    let ModalBox {
        mx,
        my,
        mw,
        mh,
        ctrl_r,
        caret_w,
        scale,
    } = *area;
    let is_secret = prompt.is_current_secret();
    let hdr_sz = scaled_f32(13.5, scale);
    let hdr_h = scaled_i32(24, scale);
    let hdr_y = my + scaled_i32(14, scale);
    let hdr_base = hdr_y + (hdr_h + fonts.mono_ascent(hdr_sz)) / 2 - 1;
    let fill_ico = scaled_u32(15, scale);
    let fill_col = if is_secret {
        palette.magenta_ink
    } else {
        palette.beacon_ink
    };
    canvas.draw_icon(
        if is_secret {
            IconKind::Key
        } else {
            IconKind::Terminal
        },
        mx + scaled_i32(16, scale),
        hdr_y + (hdr_h - fill_ico as i32) / 2,
        fill_ico,
        fill_col,
        mx + mw - scaled_i32(16, scale),
    );
    let state_lbl = if is_secret {
        if reveal_secrets {
            "[revealed · Tab]"
        } else {
            "[masked · Tab]"
        }
    } else {
        ""
    };
    let state_sz = scaled_f32(10.5, scale);
    let state_w = if state_lbl.is_empty() {
        0
    } else {
        fonts.measure_text(FontFace::MonoBold, state_lbl, state_sz) as i32 + scaled_i32(10, scale)
    };
    canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        &format!(
            "[fill {}/{}] {}",
            prompt.index + 1,
            prompt.pending.len(),
            prompt.current_placeholder()
        ),
        mx + scaled_i32(16, scale) + fill_ico as i32 + scaled_i32(7, scale),
        hdr_base,
        hdr_sz,
        fill_col,
        mx + mw - scaled_i32(16, scale) - state_w,
    );
    if !state_lbl.is_empty() {
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            state_lbl,
            mx + mw - scaled_i32(16, scale) - state_w + scaled_i32(10, scale),
            hdr_base,
            state_sz,
            palette.fg_dim,
            mx + mw - scaled_i32(16, scale),
        );
    }

    // Input box (masks manually entered secret placeholders by default; horizontally scrolls long input)
    let iy = my + scaled_i32(46, scale);
    let ih = scaled_i32(34, scale);
    canvas.fill_rounded_rect(
        mx + scaled_i32(16, scale),
        iy,
        mw - scaled_i32(32, scale),
        ih,
        ctrl_r,
        palette.bg,
        Some(palette.border_active),
    );
    let input_sz = scaled_f32(13.5, scale);
    let input_base = iy + (ih + fonts.mono_ascent(input_sz)) / 2 - 1;
    let in_x = mx + scaled_i32(26, scale);
    let in_max = mx + mw - scaled_i32(26, scale);
    let in_avail = (in_max - in_x - caret_w - 4).max(16);
    let input_display = prompt.display_input(reveal_secrets);
    let visible_input = tail_slice_for_width(
        fonts,
        FontFace::MonoRegular,
        &input_display,
        input_sz,
        in_avail,
    );
    let in_end = canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        visible_input,
        in_x,
        input_base,
        input_sz,
        palette.fg,
        in_max,
    );
    let caret_x = (in_end + 2).min(in_max - caret_w);
    let text_cursor = draw_caret(canvas, palette, area, caret_x, iy, ih, input_sz);

    // Width-aware hint line so Enter/Esc instructions never clip at minimum width
    let hint_sz = scaled_f32(11.0, scale);
    let hint_text = if mw >= scaled_i32(520, scale) {
        if is_secret {
            "Preview — Enter: confirm · Tab: toggle secrets · Esc: cancel"
        } else {
            "Preview — Enter: confirm · Esc: cancel"
        }
    } else if is_secret {
        if reveal_secrets {
            "Enter: confirm · Tab: mask · Esc: cancel"
        } else {
            "Enter: confirm · Tab: reveal · Esc: cancel"
        }
    } else {
        "Enter: confirm · Esc: cancel"
    };
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        hint_text,
        mx + scaled_i32(16, scale),
        iy + scaled_i32(56, scale),
        hint_sz,
        palette.fg_dim,
        mx + mw - scaled_i32(16, scale),
    );

    // Live preview (2-line wrapped, neutral fg ink on sunken command well, secrets masked unless revealed)
    let pv = prompt.preview_with_reveal(reveal_secrets);
    let pv_y = iy + scaled_i32(66, scale);
    let pv_h = (my + mh - pv_y - scaled_i32(14, scale)).max(scaled_i32(46, scale));
    canvas.fill_rounded_rect(
        mx + scaled_i32(16, scale),
        pv_y,
        mw - scaled_i32(32, scale),
        pv_h,
        ctrl_r,
        palette.bg,
        Some(palette.control_border),
    );
    let pv_sz = scaled_f32(12.0, scale);
    let pv_x = mx + scaled_i32(24, scale);
    let pv_max_x = mx + mw - scaled_i32(24, scale);
    let pv_lines = wrap_mono_lines(
        fonts,
        FontFace::MonoRegular,
        &pv,
        pv_sz,
        (pv_max_x - pv_x).max(40),
        2,
    );
    let line_step = scaled_i32(18, scale);
    let first_base = if pv_lines.len() <= 1 {
        pv_y + (pv_h + fonts.mono_ascent(pv_sz)) / 2 - 1
    } else {
        pv_y + scaled_i32(21, scale)
    };
    for (li, line) in pv_lines.iter().enumerate() {
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            line,
            pv_x,
            first_base + (li as i32) * line_step,
            pv_sz,
            palette.fg,
            pv_max_x,
        );
    }
    text_cursor
}

/// The search input at the top.
fn render_query_row(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    modal: &CommandPalette,
    area: &ModalBox,
) -> TextCursor {
    let ModalBox {
        mx,
        my,
        mw,
        ctrl_r,
        caret_w,
        scale,
        ..
    } = *area;
    let q_y = my + scaled_i32(10, scale);
    let q_h = scaled_i32(34, scale);
    canvas.fill_rounded_rect(
        mx + scaled_i32(12, scale),
        q_y,
        mw - scaled_i32(24, scale),
        q_h,
        ctrl_r,
        palette.bg,
        Some(palette.border_active),
    );
    let (q_ico, prefix) = if let Some(pb) = &modal.active_playbook {
        (IconKind::Book, format!("[pb:{pb}]"))
    } else {
        (IconKind::Search, "[pwn]".to_string())
    };
    let q_sz = scaled_f32(13.0, scale);
    let q_base = q_y + (q_h + fonts.mono_ascent(q_sz)) / 2 - 1;
    let q_ico_sz = scaled_u32(14, scale);
    let q_ico_x = mx + scaled_i32(20, scale);
    canvas.draw_icon(
        q_ico,
        q_ico_x,
        q_y + (q_h - q_ico_sz as i32) / 2,
        q_ico_sz,
        palette.beacon_ink,
        mx + mw - scaled_i32(20, scale),
    );
    let px = canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        &prefix,
        q_ico_x + q_ico_sz as i32 + scaled_i32(7, scale),
        q_base,
        scaled_f32(12.5, scale),
        palette.beacon_ink,
        mx + mw - scaled_i32(20, scale),
    );
    let q_start_x = px + scaled_i32(10, scale);
    let q_max_x = mx + mw - scaled_i32(24, scale);
    if modal.query.is_empty() {
        // Draw caret at start of empty input before placeholder hint
        let text_cursor = draw_caret(canvas, palette, area, q_start_x, q_y, q_h, q_sz);
        let placeholder = if mw >= scaled_i32(540, scale) {
            "Search @targets  #creds  ?playbooks  /serve  >actions ..."
        } else {
            "Search @tgt #cred ?pb /srv >act ..."
        };
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            placeholder,
            q_start_x + scaled_i32(6, scale),
            q_base,
            q_sz,
            palette.fg_dim,
            q_max_x,
        );
        text_cursor
    } else {
        let q_avail = (q_max_x - q_start_x - caret_w - 4).max(16);
        let shown_q =
            tail_slice_for_width(fonts, FontFace::MonoRegular, &modal.query, q_sz, q_avail);
        let q_end = canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            shown_q,
            q_start_x,
            q_base,
            q_sz,
            palette.fg,
            q_max_x,
        );
        let caret_x = (q_end + 2).min(q_max_x - caret_w);
        draw_caret(canvas, palette, area, caret_x, q_y, q_h, q_sz)
    }
}

/// Mode hint bar + right-aligned selection counter (width-aware so Enter never clips).
fn render_hint_row(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    modal: &CommandPalette,
    area: &ModalBox,
    hint_y: i32,
) {
    let ModalBox { mx, mw, scale, .. } = *area;
    let hint_sz = scaled_f32(10.5, scale);
    let counter_str = if modal.items.is_empty() {
        String::new()
    } else {
        format!("{}/{}", modal.selected + 1, modal.items.len())
    };
    let counter_w = if counter_str.is_empty() {
        0
    } else {
        fonts.measure_text(FontFace::MonoBold, &counter_str, hint_sz) as i32 + scaled_i32(12, scale)
    };
    let hint_avail = mw - scaled_i32(32, scale) - counter_w;
    let hint_wide = if modal.active_playbook.is_some() {
        "Enter: insert  Backspace: back  Tab: secrets  Esc: close"
    } else {
        "@ targets   # creds (Tab reveals)   ? playbooks   / serve   > actions   Enter: select"
    };
    let hint_narrow = if modal.active_playbook.is_some() {
        "Enter: insert  Bksp: back  Esc: close"
    } else {
        "@tgt #cred ?pb /srv >act  Enter: select"
    };
    let hint_str =
        if (fonts.measure_text(FontFace::MonoRegular, hint_wide, hint_sz) as i32) <= hint_avail {
            hint_wide
        } else {
            hint_narrow
        };
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        hint_str,
        mx + scaled_i32(16, scale),
        hint_y + scaled_i32(13, scale),
        hint_sz,
        palette.fg_dim,
        mx + mw - scaled_i32(16, scale) - counter_w,
    );
    if !counter_str.is_empty() {
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &counter_str,
            mx + mw - scaled_i32(16, scale) - counter_w + scaled_i32(12, scale),
            hint_y + scaled_i32(13, scale),
            hint_sz,
            palette.steel_ink,
            mx + mw - scaled_i32(16, scale),
        );
    }
}

/// Results list (fixed tabular badge column + Azeret Mono titles for crisp 1/l and 0/O legibility).
/// Returns how many rows fit.
fn render_results(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    modal: &CommandPalette,
    area: &ModalBox,
    list_top: i32,
    list_bottom: i32,
) -> usize {
    let ModalBox {
        mx,
        mw,
        ctrl_r,
        scale,
        ..
    } = *area;
    let row_h = scaled_i32(38, scale);
    let max_rows = ((list_bottom - list_top) / row_h).max(1) as usize;
    let effective_scroll = if modal.selected < modal.scroll {
        modal.selected
    } else if modal.selected >= modal.scroll + max_rows {
        modal.selected + 1 - max_rows
    } else {
        modal.scroll
    };
    let badge_sz = scaled_f32(11.0, scale);
    let title_sz = scaled_f32(12.0, scale);
    let sub_sz = scaled_f32(10.5, scale);
    let fixed_badge_w =
        fonts.measure_text(FontFace::MonoBold, "[cred]", badge_sz) as i32 + scaled_i32(10, scale);

    if modal.items.is_empty() {
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            "[empty] no matching targets, creds, playbooks, or actions",
            mx + scaled_i32(20, scale),
            list_top + scaled_i32(26, scale),
            scaled_f32(12.5, scale),
            palette.fg_dim,
            mx + mw - scaled_i32(20, scale),
        );
    } else {
        for (i, item) in modal
            .items
            .iter()
            .skip(effective_scroll)
            .take(max_rows)
            .enumerate()
        {
            let abs_idx = effective_scroll + i;
            let ry = list_top + (i as i32) * row_h;
            let is_sel = abs_idx == modal.selected;
            if is_sel {
                canvas.fill_rounded_rect(
                    mx + scaled_i32(12, scale),
                    ry,
                    mw - scaled_i32(24, scale),
                    row_h - scaled_i32(2, scale),
                    ctrl_r,
                    palette.chrome_surface,
                    Some(palette.border_active),
                );
            }

            let (row_ico, badge_col) = match item.badge_kind {
                BadgeKind::Target => (IconKind::Capture, palette.beacon_ink),
                BadgeKind::Cred => (IconKind::Key, palette.magenta_ink),
                BadgeKind::Playbook => (IconKind::Book, palette.steel_ink),
                BadgeKind::Serve => (IconKind::Server, palette.steel_ink),
                BadgeKind::Action => (IconKind::Terminal, palette.steel_ink),
            };
            let row_ico_sz = scaled_u32(13, scale);
            let row_ix = mx + scaled_i32(20, scale);
            let row_iy = ry + scaled_i32(5, scale);
            canvas.draw_icon(
                row_ico,
                row_ix,
                row_iy,
                row_ico_sz,
                badge_col,
                mx + mw - scaled_i32(20, scale),
            );
            let badge_x = row_ix + row_ico_sz as i32 + scaled_i32(7, scale);
            let nx = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                &item.badge,
                badge_x,
                ry + scaled_i32(16, scale),
                badge_sz,
                badge_col,
                mx + mw - scaled_i32(20, scale),
            );
            let title_x = (badge_x + fixed_badge_w).max(nx + scaled_i32(8, scale));
            canvas.draw_text(
                fonts,
                if is_sel {
                    FontFace::MonoBold
                } else {
                    FontFace::MonoRegular
                },
                &item.title,
                title_x,
                ry + scaled_i32(16, scale),
                title_sz,
                palette.fg,
                mx + mw - scaled_i32(20, scale),
            );
            canvas.draw_text(
                fonts,
                FontFace::MonoRegular,
                &item.subtitle,
                badge_x,
                ry + scaled_i32(31, scale),
                sub_sz,
                palette.fg_dim,
                mx + mw - scaled_i32(20, scale),
            );
        }
    }
    max_rows
}

/// Bottom preview footer (2-line wrapped with clean ellipsis so long commands stay legible).
fn render_preview(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    modal: &CommandPalette,
    area: &ModalBox,
    py: i32,
) {
    let ModalBox { mx, mw, scale, .. } = *area;
    canvas.fill_rect(
        mx + scaled_i32(12, scale),
        py,
        mw - scaled_i32(24, scale),
        scaled_i32(1, scale).max(1),
        palette.border,
    );
    if let Some(sel) = modal.selected_item() {
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            "PREVIEW",
            mx + scaled_i32(16, scale),
            py + scaled_i32(15, scale),
            scaled_f32(10.0, scale),
            palette.steel_ink,
            mx + mw - scaled_i32(16, scale),
        );
        let pv_sz = scaled_f32(11.5, scale);
        let pv_x = mx + scaled_i32(16, scale);
        let pv_max_x = mx + mw - scaled_i32(16, scale);
        let lines = wrap_mono_lines(
            fonts,
            FontFace::MonoRegular,
            &sel.preview,
            pv_sz,
            (pv_max_x - pv_x).max(40),
            2,
        );
        for (li, line) in lines.iter().enumerate() {
            canvas.draw_text(
                fonts,
                FontFace::MonoRegular,
                line,
                pv_x,
                py + scaled_i32(32, scale) + (li as i32) * scaled_i32(16, scale),
                pv_sz,
                palette.fg,
                pv_max_x,
            );
        }
    }
}
