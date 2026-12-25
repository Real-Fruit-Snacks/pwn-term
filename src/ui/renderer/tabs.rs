//! Tab bar with its new-tab, highlight and theme controls.

use std::collections::HashMap;

use super::text::{measure_icon_badge, truncate_with_ellipsis};
use super::{scaled_f32, scaled_i32, scaled_u32, FrameHitMap};
use crate::terminal::layout::{Rect, Tab};
use crate::terminal::Pane;
use crate::theme::Palette;
use crate::ui::canvas::Canvas;
use crate::ui::font::{FontAtlas, FontFace};
use crate::ui::icons::{self, IconKind};

// Show the program in a local Windows shell title instead of a clipped path.
// Only shorten plain executable paths. Preserve the trusted backend prefix,
// custom names, tagged sessions and free-form terminal titles.
fn tab_title(pane: &Pane) -> String {
    let title = pane.display_title();
    if pane.target_tag.is_none()
        && matches!(
            pane.backend,
            crate::terminal::backend::SessionBackend::Local { .. }
        )
    {
        if let Some(program) = title.strip_prefix("local-win — ").and_then(windows_program) {
            return format!("local-win · {program}");
        }
    }
    title
}

fn windows_program(title: &str) -> Option<&str> {
    let bytes = title.as_bytes();
    if bytes.len() < 4 || !bytes[0].is_ascii_alphabetic() || &bytes[1..3] != b":\\" {
        return None;
    }
    let file = title.rsplit('\\').next()?;
    let (name, ext) = file.rsplit_once('.')?;
    (!name.is_empty() && ext.eq_ignore_ascii_case("exe")).then_some(name)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_tab_bar(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    tabs: &[Tab],
    active_tab: usize,
    panes: &HashMap<u64, Pane>,
    hl_enabled: bool,
    tab_bar_h: u32,
    scale: f64,
    hit: &mut FrameHitMap,
) {
    let w = canvas.width as i32;
    let h = tab_bar_h as i32;
    canvas.fill_rect(0, 0, w, h, palette.chrome_bg);

    let font_sz = scaled_f32(13.0, scale);
    let small_sz = scaled_f32(12.0, scale);
    let badge_h = scaled_i32(30, scale);
    let badge_y = (h - badge_h) / 2;
    let tab_gap = scaled_i32(6, scale);
    let ctrl_r = scaled_i32(4, scale).clamp(4, 8);

    let logical_w = (canvas.width as f64 / scale.clamp(1.0, 4.0)).round() as u32;

    // Reserve the controls first. Compact labels leave room for the active tab
    // and overflow count even at the 480px minimum window width.
    let theme_lbl = if logical_w >= 720 {
        palette.kind.label()
    } else {
        match palette.kind {
            crate::theme::ThemeKind::CycloramaDawn => "Dawn",
            crate::theme::ThemeKind::CycloramaSteel => "Steel",
            crate::theme::ThemeKind::AlabasterDay => "Day",
        }
    };
    let theme_icon = if palette.kind.is_dark() {
        IconKind::Moon
    } else {
        IconKind::Sun
    };
    let theme_icon_col = if palette.kind.is_dark() {
        palette.steel_ink
    } else {
        palette.beacon_ink
    };
    let theme_w = measure_icon_badge(fonts, Some(theme_icon), "", theme_lbl, small_sz, scale);
    let theme_x = w - theme_w - scaled_i32(8, scale);
    canvas.draw_icon_token_badge(
        fonts,
        Some(theme_icon),
        theme_x,
        badge_y,
        badge_h,
        "",
        theme_icon_col,
        theme_lbl,
        palette.fg_dim,
        None,
        None,
        palette,
        small_sz,
        scale,
        theme_x + theme_w,
    );
    hit.theme_toggle_btn = Some(Rect {
        x: theme_x.max(0) as u32,
        y: 0,
        w: theme_w.max(0) as u32,
        h: tab_bar_h,
    });

    let hl_icon = if hl_enabled {
        IconKind::Eye
    } else {
        IconKind::EyeOff
    };
    let hl_lbl = match (logical_w >= 760, hl_enabled) {
        (true, true) => "Highlights on",
        (true, false) => "Highlights off",
        (false, true) => "On",
        (false, false) => "Off",
    };
    let hl_w = measure_icon_badge(fonts, Some(hl_icon), "", hl_lbl, small_sz, scale);
    let hl_x = theme_x - hl_w - scaled_i32(6, scale);
    canvas.draw_icon_token_badge(
        fonts,
        Some(hl_icon),
        hl_x,
        badge_y,
        badge_h,
        "",
        if hl_enabled {
            palette.ok_ink
        } else {
            palette.fg_dim
        },
        hl_lbl,
        if hl_enabled {
            palette.fg
        } else {
            palette.fg_dim
        },
        None,
        None,
        palette,
        small_sz,
        scale,
        hl_x + hl_w,
    );
    hit.hl_toggle_btn = Some(Rect {
        x: hl_x.max(0) as u32,
        y: 0,
        w: hl_w.max(0) as u32,
        h: tab_bar_h,
    });

    let plus_w = scaled_i32(44, scale);
    let tabs_max_x = (hl_x - scaled_i32(6, scale) - plus_w - tab_gap).max(scaled_i32(140, scale));

    // `[dwg] rfs-06` Product Tile + `Big Shoulders Stencil` `PWN-TERM` header lockup
    let mut x = scaled_i32(8, scale);
    let tile_sz = scaled_u32(32, scale);
    let tile_y = (h - tile_sz as i32) / 2;
    icons::draw_product_tile(canvas, x, tile_y, tile_sz, palette.kind.is_dark());
    x += tile_sz as i32;

    let wordmark_end = if logical_w >= 620 {
        let stencil_sz = scaled_f32(20.0, scale);
        let stencil_base = (h + fonts.display_ascent(stencil_sz)) / 2 - scaled_i32(1, scale);
        canvas.draw_tracked_text(
            fonts,
            FontFace::DisplayStencil,
            "PWN-TERM",
            x + scaled_i32(8, scale),
            stencil_base,
            stencil_sz,
            0.045,
            palette.fg,
            tabs_max_x,
        )
    } else {
        x
    };
    let div_x = wordmark_end + scaled_i32(10, scale);
    let div_w = scaled_i32(1, scale).max(1);
    if div_x < tabs_max_x {
        canvas.fill_rect(
            div_x,
            scaled_i32(8, scale),
            div_w,
            h - scaled_i32(16, scale),
            palette.border,
        );
    }
    x = div_x + scaled_i32(10, scale);

    // Compute visible tab window so the active tab AND clickable `n/total` overflow indicator
    // BOTH fit cleanly even at the 480px minimum window width.
    let total_tabs = tabs.len();
    let avail = (tabs_max_x - x).max(0);
    let min_tab_w = scaled_i32(110, scale);
    let narrow_min_tab_w = scaled_i32(48, scale);
    let max_tab_cap = scaled_i32(220, scale);
    let active = active_tab.min(total_tabs.saturating_sub(1));
    let ov_lbl = format!("{}/{}", active + 1, total_tabs.max(1));
    let ov_text_w = fonts.measure_text(FontFace::MonoBold, &ov_lbl, small_sz) as i32;
    let ov_w = (ov_text_w + scaled_i32(14, scale)).max(plus_w);

    let (start_idx, end_idx, hidden_count, strip_avail) = if total_tabs == 0 {
        (0, 0, 0, avail)
    } else {
        let min_all =
            (total_tabs as i32) * min_tab_w + (total_tabs.saturating_sub(1) as i32) * tab_gap;
        if min_all <= avail {
            (0, total_tabs, 0, avail)
        } else {
            // Reserve the full hit area for the active/total counter.
            let inner_avail = (avail - ov_w - tab_gap).max(narrow_min_tab_w.min(avail));
            let slots =
                (((inner_avail + tab_gap) / (min_tab_w + tab_gap)).max(1) as usize).min(total_tabs);
            let half = slots / 2;
            let mut start = active.saturating_sub(half);
            if start + slots > total_tabs {
                start = total_tabs - slots;
            }
            let end = (start + slots).min(total_tabs);
            let hidden = total_tabs.saturating_sub(end - start);
            (start, end, hidden, inner_avail)
        }
    };

    let vis_count = end_idx.saturating_sub(start_idx);
    let per_tab_budget = if vis_count == 0 {
        max_tab_cap
    } else {
        let raw_per =
            (strip_avail - tab_gap * (vis_count.saturating_sub(1) as i32)) / (vis_count as i32);
        raw_per.clamp(narrow_min_tab_w.min(strip_avail), max_tab_cap)
    };
    let tabs_end_x = x + strip_avail;

    for (idx, tab) in tabs.iter().enumerate().take(end_idx).skip(start_idx) {
        let rem_w = tabs_end_x - x;
        if rem_w < narrow_min_tab_w {
            break;
        }
        let is_active = idx == active_tab;
        let mut pane_ids = Vec::new();
        tab.root.pane_ids(&mut pane_ids);
        let any_rec = pane_ids
            .iter()
            .any(|pid| panes.get(pid).is_some_and(|p| p.recorder.is_recording()));
        let focused_pane = panes.get(&tab.focused);
        let raw_title = tab
            .custom_title
            .clone()
            .or_else(|| focused_pane.map(tab_title))
            .unwrap_or_else(|| format!("tab {}", idx + 1));
        let label = if pane_ids.len() > 1 {
            format!("{} ({})", raw_title, pane_ids.len())
        } else {
            raw_title
        };

        let rec_extra = if any_rec { scaled_i32(46, scale) } else { 0 };
        let desired_w = fonts.measure_text(FontFace::UiBold, &label, font_sz) as i32
            + scaled_i32(42, scale)
            + rec_extra;
        let tab_w = desired_w
            .clamp(min_tab_w.min(per_tab_budget), per_tab_budget)
            .min(rem_w);

        let bg = if is_active {
            palette.chrome_elevated
        } else {
            palette.chrome_surface
        };
        let border = if is_active {
            palette.control_border
        } else {
            palette.chrome_bg
        };
        let tab_top = badge_y;
        let tab_h = badge_h;
        canvas.fill_rounded_rect(x, tab_top, tab_w, tab_h, ctrl_r, bg, Some(border));
        if is_active {
            let ul_h = scaled_i32(2, scale).max(2);
            let ul_inset = scaled_i32(2, scale);
            canvas.fill_rect(
                x + ul_inset,
                tab_top + tab_h - ul_h,
                (tab_w - ul_inset * 2).max(1),
                ul_h,
                palette.border_active,
            );
        }

        let num_str = format!("{}", idx + 1);
        let base_y = tab_top + (tab_h + fonts.ui_ascent(font_sz)) / 2 - 1;
        let num_end = canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &num_str,
            x + scaled_i32(8, scale),
            base_y,
            small_sz,
            if is_active {
                palette.beacon_ink
            } else {
                palette.fg_dim
            },
            x + tab_w - scaled_i32(6, scale),
        );
        let mut text_x = num_end + scaled_i32(6, scale);
        if any_rec && text_x + scaled_i32(40, scale) < x + tab_w {
            let rec_ico = scaled_u32(12, scale);
            let rec_iy = tab_top + (tab_h - rec_ico as i32) / 2;
            canvas.draw_icon(
                IconKind::Video,
                text_x,
                rec_iy,
                rec_ico,
                palette.fault_ink,
                x + tab_w - scaled_i32(6, scale),
            );
            text_x += rec_ico as i32 + scaled_i32(4, scale);
            let rec_end = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                "rec",
                text_x,
                base_y,
                scaled_f32(10.5, scale),
                palette.fault_ink,
                x + tab_w - scaled_i32(6, scale),
            );
            text_x = rec_end + scaled_i32(6, scale);
        }
        let title_face = if is_active {
            FontFace::UiBold
        } else {
            FontFace::UiRegular
        };
        let title_max_x = x + tab_w - scaled_i32(8, scale);
        let title_shown = truncate_with_ellipsis(
            fonts,
            title_face,
            &label,
            font_sz,
            (title_max_x - text_x).max(0),
        );
        canvas.draw_text(
            fonts,
            title_face,
            &title_shown,
            text_x,
            base_y,
            font_sz,
            if is_active {
                palette.fg
            } else {
                palette.fg_dim
            },
            title_max_x,
        );

        hit.tabs.push((
            idx,
            Rect {
                x: x.max(0) as u32,
                y: 0,
                w: tab_w.max(0) as u32,
                h: tab_bar_h,
            },
        ));
        x += tab_w + tab_gap;
    }

    // Center a short count in the same bezel as the new-tab control.
    if hidden_count > 0 && x + ov_w <= hl_x - scaled_i32(6, scale) - plus_w - tab_gap {
        canvas.fill_rounded_rect(
            x,
            badge_y,
            ov_w,
            badge_h,
            ctrl_r,
            palette.badge_bg,
            Some(palette.badge_border),
        );
        let baseline = badge_y + (badge_h + fonts.mono_ascent(small_sz)) / 2 - 1;
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &ov_lbl,
            x + (ov_w - ov_text_w) / 2,
            baseline,
            small_sz,
            palette.steel_ink,
            x + ov_w,
        );
        hit.tab_overflow_btn = Some(Rect {
            x: x.max(0) as u32,
            y: 0,
            w: ov_w.max(0) as u32,
            h: tab_bar_h,
        });
        x += ov_w + tab_gap;
    }

    // New tab `+` button (canonical Precision Silkscreen `plus` icon, full-bar hit height)
    if x + plus_w <= hl_x - scaled_i32(6, scale) {
        canvas.fill_rounded_rect(
            x,
            badge_y,
            plus_w,
            badge_h,
            ctrl_r,
            palette.badge_bg,
            Some(palette.badge_border),
        );
        let plus_ico = scaled_u32(16, scale);
        let ix = x + (plus_w - plus_ico as i32) / 2;
        let iy = badge_y + (badge_h - plus_ico as i32) / 2;
        canvas.draw_icon(
            IconKind::Plus,
            ix,
            iy,
            plus_ico,
            palette.steel_ink,
            x + plus_w - 2,
        );
        hit.new_tab_btn = Some(Rect {
            x: x.max(0) as u32,
            y: 0,
            w: plus_w.max(0) as u32,
            h: tab_bar_h,
        });
    }
}

#[cfg(test)]
mod tab_title_tests {
    use super::windows_program;

    #[test]
    fn compact_only_plain_windows_program_paths() {
        assert_eq!(windows_program(r"C:\Windows\System32\cmd.exe"), Some("cmd"));
        assert_eq!(
            windows_program(r"D:\Program Files\PowerShell\pwsh.EXE"),
            Some("pwsh")
        );
        assert_eq!(windows_program(r"C:\work\notes.md"), None);
        assert_eq!(windows_program(r"C:\work\edit.exe — notes"), None);
        assert_eq!(windows_program("Notes · 引用"), None);
    }
}
