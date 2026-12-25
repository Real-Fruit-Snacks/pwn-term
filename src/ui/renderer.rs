//! Full-frame Cyclorama Dawn terminal & HUD renderer.

use std::collections::HashMap;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::Flags as CellFlags;
use alacritty_terminal::vte::ansi::{Color as VteColor, CursorShape, NamedColor};

use crate::broker::model::BrokerSnapshot;
use crate::highlight::{HighlightSpan, SemanticHighlighter};
use crate::record::format_duration;
use crate::terminal::layout::{Rect, Tab};
use crate::terminal::Pane;
use crate::theme::{Palette, Rgb};
use crate::ui::canvas::Canvas;
use crate::ui::font::{CellMetrics, FontAtlas, FontFace};
use crate::ui::icons::{self, IconKind};
use crate::ui::palette::{BadgeKind, CommandPalette};

pub const TAB_BAR_H: u32 = 44;
pub const HORIZON_RULE_H: u32 = 2;
pub const STATUS_HUD_H: u32 = 38;
pub const PANE_HEADER_H: u32 = 26;

#[inline]
pub fn scaled_u32(px: u32, scale: f64) -> u32 {
    ((px as f64) * scale.clamp(1.0, 4.0)).round() as u32
}

#[inline]
pub fn scaled_i32(px: i32, scale: f64) -> i32 {
    ((px as f64) * scale.clamp(1.0, 4.0)).round() as i32
}

#[inline]
pub fn scaled_f32(px: f32, scale: f64) -> f32 {
    (px as f64 * scale.clamp(1.0, 4.0)) as f32
}

/// Click hit-test targets captured during each render frame.
#[derive(Debug, Clone, Default)]
pub struct FrameHitMap {
    pub tabs: Vec<(usize, Rect)>,
    pub tab_overflow_btn: Option<Rect>,
    pub new_tab_btn: Option<Rect>,
    pub hl_toggle_btn: Option<Rect>,
    pub theme_toggle_btn: Option<Rect>,
    pub panes: Vec<PaneRenderInfo>,
    pub palette_visible_rows: usize,
    pub search_matches: usize,
}

#[derive(Debug, Clone)]
pub struct PaneRenderInfo {
    pub pane_id: u64,
    pub outer: Rect,
    pub grid_rect: Rect,
    /// Per visible viewport row semantic highlight spans (for Ctrl+Click copy).
    pub row_highlights: Vec<Vec<HighlightSpan>>,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub kind: ToastKind,
    pub message: String,
    pub created: std::time::Instant,
}

#[derive(Debug, Clone, Copy)]
pub enum ToastKind {
    Ok,
    Info,
    Warn,
    Fail,
}

#[derive(Debug, Clone, Default)]
pub struct SearchState {
    pub open: bool,
    pub query: String,
    pub match_count: usize,
    pub active_match: usize,
}

#[allow(clippy::too_many_arguments)]
pub fn render_frame(
    buf: &mut [u32],
    width: u32,
    height: u32,
    palette: &Palette,
    fonts: &mut FontAtlas,
    metrics: CellMetrics,
    tabs: &[Tab],
    active_tab: usize,
    panes: &HashMap<u64, Pane>,
    snapshot: &BrokerSnapshot,
    highlighter: &mut SemanticHighlighter,
    palette_modal: &CommandPalette,
    search: &SearchState,
    toast: Option<&Toast>,
    window_focused: bool,
    padding_px: u32,
    scale_factor: f64,
) -> FrameHitMap {
    let scale = scale_factor.clamp(1.0, 4.0);
    let tab_bar_h = scaled_u32(TAB_BAR_H, scale);
    let horizon_h = scaled_u32(HORIZON_RULE_H, scale).max(2);
    let status_hud_h = scaled_u32(STATUS_HUD_H, scale);
    let pad_scaled = scaled_u32(padding_px, scale);

    let mut canvas = Canvas::new(buf, width, height);
    let mut hit = FrameHitMap::default();
    canvas.clear(palette.bg);

    if width < 64 || height < tab_bar_h + horizon_h + status_hud_h + 16 {
        return hit;
    }

    // 1. Top Tab Bar + Cyclorama Dawn `in oklab` Horizon Rule
    render_tab_bar(
        &mut canvas,
        fonts,
        palette,
        tabs,
        active_tab,
        panes,
        highlighter.enabled(),
        tab_bar_h,
        scale,
        &mut hit,
    );
    canvas.draw_horizon_rule(0, tab_bar_h as i32, width as i32, horizon_h as i32, palette);

    // 2. Active Tab Workspace (BSP Split Panes)
    let ws_top = tab_bar_h + horizon_h;
    let ws_h = height.saturating_sub(ws_top + status_hud_h);
    let ws_rect = Rect {
        x: 0,
        y: ws_top,
        w: width,
        h: ws_h,
    };

    let mut active_search_matches = 0usize;
    let mut focused_pane_grid: Option<Rect> = None;
    if let Some(tab) = tabs.get(active_tab) {
        let div_px = scaled_u32(1, scale).max(1);
        let layout_rects = tab.layout(ws_rect, div_px);
        let multi_pane = layout_rects.len() > 1;
        // Draw scaled split divider background under workspace
        if multi_pane {
            canvas.fill_rect(
                ws_rect.x as i32,
                ws_rect.y as i32,
                ws_rect.w as i32,
                ws_rect.h as i32,
                palette.border,
            );
        }

        for (pane_id, rect) in layout_rects {
            if let Some(pane) = panes.get(&pane_id) {
                let is_active_pane = pane_id == tab.focused;
                let is_focused = is_active_pane && window_focused && !palette_modal.open;
                let show_header = multi_pane
                    || pane.target_tag.is_some()
                    || pane.recorder.is_recording()
                    || tab.zoomed;
                let (info, pane_matches) = render_pane(
                    &mut canvas,
                    fonts,
                    palette,
                    metrics,
                    pane,
                    rect,
                    is_focused,
                    is_active_pane,
                    show_header,
                    tab.zoomed,
                    snapshot,
                    highlighter,
                    if is_active_pane && search.open && !search.query.is_empty() {
                        Some(search.query.as_str())
                    } else {
                        None
                    },
                    search.active_match,
                    pad_scaled,
                    scale,
                );
                if is_active_pane {
                    active_search_matches = pane_matches;
                    focused_pane_grid = Some(info.grid_rect);
                }
                hit.panes.push(info);
            }
        }
    }
    hit.search_matches = active_search_matches;

    // 3. Bottom Live `pwn-broker` Status HUD
    let focused_pane = tabs.get(active_tab).and_then(|t| panes.get(&t.focused));
    render_status_hud(
        &mut canvas,
        fonts,
        palette,
        height - status_hud_h,
        status_hud_h,
        width,
        snapshot,
        focused_pane,
        panes,
        scale,
    );

    // 4. Floating Search Bar (Ctrl+Shift+F) — anchored cleanly inside the focused pane's grid
    // (snapped to the top row edge below any pane header so it never floats over a sibling pane).
    if search.open {
        let anchor = focused_pane_grid.unwrap_or(ws_rect);
        render_search_bar(
            &mut canvas,
            fonts,
            palette,
            metrics,
            anchor,
            search,
            active_search_matches,
            scale,
        );
    }

    // 5. Quick-Insert Command Palette Modal (Ctrl+K / Ctrl+Shift+P)
    if palette_modal.open {
        hit.palette_visible_rows = render_palette_modal(
            &mut canvas,
            fonts,
            palette,
            width,
            height,
            palette_modal,
            scale,
        );
    }

    // 6. Toast Notification (always painted above backdrop so feedback stays legible)
    if let Some(t) = toast {
        render_toast(
            &mut canvas,
            fonts,
            palette,
            width,
            height.saturating_sub(status_hud_h + scaled_u32(36, scale)),
            t,
            scale,
        );
    }

    hit
}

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
fn render_tab_bar(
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

fn measure_icon_badge(
    fonts: &mut FontAtlas,
    icon: Option<IconKind>,
    tag: &str,
    label: &str,
    font_size: f32,
    scale: f64,
) -> i32 {
    let s = scale.clamp(1.0, 4.0);
    let pad_x = (7.0 * s).round() as i32;
    let icon_w = if icon.is_some() {
        (14.0 * s).round() as i32
    } else {
        0
    };
    let icon_gap = if icon.is_some() && (!tag.is_empty() || !label.is_empty()) {
        (5.0 * s).round() as i32
    } else {
        0
    };
    let gap = if !tag.is_empty() && !label.is_empty() {
        (5.0 * s).round() as i32
    } else {
        0
    };
    let tag_w = if tag.is_empty() {
        0
    } else {
        fonts.measure_text(FontFace::MonoBold, tag, font_size) as i32
    };
    let lbl_w = if label.is_empty() {
        0
    } else {
        fonts.measure_text(FontFace::MonoRegular, label, font_size) as i32
    };
    pad_x * 2 + icon_w + icon_gap + tag_w + gap + lbl_w
}

#[allow(clippy::too_many_arguments)]
fn render_pane(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    metrics: CellMetrics,
    pane: &Pane,
    outer: Rect,
    is_focused: bool,
    is_tab_active_pane: bool,
    show_header: bool,
    zoomed: bool,
    snapshot: &BrokerSnapshot,
    highlighter: &mut SemanticHighlighter,
    search_needle: Option<&str>,
    search_active_idx: usize,
    padding_px: u32,
    scale: f64,
) -> (PaneRenderInfo, usize) {
    // Strictly clip all drawing inside this pane so glyphs, backgrounds, cursors, and
    // highlights can never bleed over the 1px split divider into a sibling pane.
    canvas.set_clip(
        outer.x as i32,
        outer.y as i32,
        outer.w as i32,
        outer.h as i32,
    );

    // Fill pane background
    canvas.fill_rect(
        outer.x as i32,
        outer.y as i32,
        outer.w as i32,
        outer.h as i32,
        palette.bg,
    );

    let header_h = if show_header {
        scaled_u32(PANE_HEADER_H, scale)
    } else {
        0
    };
    let hdr_sz = scaled_f32(12.0, scale);
    if show_header && outer.h > header_h {
        let hx = outer.x as i32;
        let hy = outer.y as i32;
        let hw = outer.w as i32;
        let hh = header_h as i32;
        canvas.fill_rect(hx, hy, hw, hh, palette.chrome_surface);
        let border_h = scaled_i32(1, scale).max(1);
        canvas.fill_rect(
            hx,
            hy + hh - border_h,
            hw,
            border_h,
            if is_tab_active_pane {
                palette.border_active
            } else {
                palette.border
            },
        );

        let mut px = hx + scaled_i32(8, scale);
        let base_y = hy + (hh + fonts.mono_ascent(hdr_sz)) / 2 - 1;
        let max_x = hx + hw - scaled_i32(8, scale);
        let hdr_ico = scaled_u32(14, scale);
        let hdr_iy = hy + (hh - hdr_ico as i32) / 2;

        let backend_col = if is_tab_active_pane {
            palette.steel_ink
        } else {
            palette.fg_dim
        };
        canvas.draw_icon(IconKind::Terminal, px, hdr_iy, hdr_ico, backend_col, max_x);
        px += hdr_ico as i32 + scaled_i32(5, scale);
        let backend_lbl = pane.backend.short_label();
        px = canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &backend_lbl,
            px,
            base_y,
            hdr_sz,
            backend_col,
            max_x,
        ) + scaled_i32(10, scale);

        if let Some(tag) = &pane.target_tag {
            let ip_suffix = snapshot
                .target_by_name(tag)
                .and_then(|t| t.primary_address())
                .map(|ip| format!(" {ip}"))
                .unwrap_or_default();
            canvas.draw_icon(
                IconKind::Capture,
                px,
                hdr_iy,
                hdr_ico,
                palette.beacon_ink,
                max_x,
            );
            px += hdr_ico as i32 + scaled_i32(4, scale);
            px = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                "[tgt]",
                px,
                base_y,
                hdr_sz,
                palette.beacon_ink,
                max_x,
            ) + scaled_i32(5, scale);
            px = canvas.draw_text(
                fonts,
                FontFace::MonoRegular,
                &format!("{tag}{ip_suffix}"),
                px,
                base_y,
                hdr_sz,
                palette.fg,
                max_x,
            ) + scaled_i32(10, scale);
        }

        if let Some((rec_tgt, secs)) = pane.recorder.status() {
            canvas.draw_icon(
                IconKind::Video,
                px,
                hdr_iy,
                hdr_ico,
                palette.fault_ink,
                max_x,
            );
            px += hdr_ico as i32 + scaled_i32(4, scale);
            px = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                "[rec]",
                px,
                base_y,
                hdr_sz,
                palette.fault_ink,
                max_x,
            ) + scaled_i32(5, scale);
            px = canvas.draw_text(
                fonts,
                FontFace::MonoRegular,
                &format!("{rec_tgt} {}", format_duration(secs)),
                px,
                base_y,
                hdr_sz,
                palette.fg,
                max_x,
            ) + scaled_i32(10, scale);
        }

        if zoomed {
            let _ = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                "[zoom]",
                px,
                base_y,
                hdr_sz,
                palette.steel_ink,
                max_x,
            );
        }

        // Display scrollback offset on right side of header
        let scroll_off = pane.term.lock().grid().display_offset();
        if scroll_off > 0 {
            let s = format!("[+{scroll_off}L]");
            let sw = fonts.measure_text(FontFace::MonoBold, &s, hdr_sz) as i32;
            canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                &s,
                (hx + hw - sw - scaled_i32(8, scale)).max(px),
                base_y,
                hdr_sz,
                palette.warn_ink,
                hx + hw - 4,
            );
        }
    }

    let pad = padding_px.min(outer.w / 8).min(outer.h / 8);
    let grid_rect = Rect {
        x: outer.x + pad,
        y: outer.y + header_h + pad,
        w: outer.w.saturating_sub(pad * 2),
        h: outer.h.saturating_sub(header_h + pad * 2),
    };

    // Snapshot visible terminal cells quickly while holding FairMutex, then release immediately.
    let (
        rows_count,
        cols_count,
        alt_screen,
        cursor_col,
        cursor_row,
        cursor_shape,
        cursor_visible,
        row_cells,
    ) = {
        let term = pane.term.lock();
        let content = term.renderable_content();
        let rows = term.screen_lines();
        let cols = term.columns();
        let offset = content.display_offset as i32;
        let alt = content
            .mode
            .contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
        let cur = content.cursor;
        let cur_row = cur.point.line.0 + offset;
        let cur_col = cur.point.column.0;
        let cur_visible = cur.shape != CursorShape::Hidden
            && content
                .mode
                .contains(alacritty_terminal::term::TermMode::SHOW_CURSOR)
            && cur_row >= 0
            && (cur_row as usize) < rows;

        let selection = content.selection;
        let mut grid_rows: Vec<Vec<CellDraw>> = vec![Vec::new(); rows];
        for r in &mut grid_rows {
            r.resize(cols, CellDraw::default());
        }

        for indexed in content.display_iter {
            let r = indexed.point.line.0 + offset;
            let c = indexed.point.column.0;
            if r < 0 || (r as usize) >= rows || c >= cols {
                continue;
            }
            let selected =
                selection.is_some_and(|sel| sel.contains_cell(&indexed, cur.point, cur.shape));
            let zerowidth = indexed
                .cell
                .zerowidth()
                .map(|zw| zw.to_vec())
                .unwrap_or_default();
            grid_rows[r as usize][c] = CellDraw {
                ch: indexed.cell.c,
                zerowidth,
                fg: indexed.cell.fg,
                bg: indexed.cell.bg,
                flags: indexed.cell.flags,
                selected,
            };
        }

        (
            rows,
            cols,
            alt,
            cur_col,
            cur_row.max(0) as usize,
            cur.shape,
            cur_visible,
            grid_rows,
        )
    };

    let apply_hl = pane.highlight_override.unwrap_or(highlighter.enabled())
        && !(alt_screen && highlighter.pause_in_alt_screen());
    let search_lower = search_needle.map(|s| s.to_ascii_lowercase());

    // Pre-compute semantic highlights across soft-wrapped logical lines (`CellFlags::WRAPLINE`),
    // so long NTLM/Kerberos hashes, URLs, and keywords stay highlighted and Ctrl+Click-copyable
    // even when wrapped across narrow split panes.
    let mut row_highlights: Vec<Vec<HighlightSpan>> = vec![Vec::new(); rows_count];
    let mut row_texts: Vec<(String, Vec<(usize, usize)>)> = Vec::with_capacity(rows_count);
    for cells in &row_cells {
        let mut text = String::with_capacity(cols_count);
        let mut col_by_byte: Vec<(usize, usize)> = Vec::with_capacity(cols_count);
        for (col_idx, cell) in cells.iter().enumerate() {
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            col_by_byte.push((text.len(), col_idx));
            text.push(if cell.ch == '\0' { ' ' } else { cell.ch });
        }
        row_texts.push((text, col_by_byte));
    }

    if apply_hl && rows_count > 0 && cols_count > 0 {
        let mut r = 0usize;
        while r < rows_count {
            let start_r = r;
            while r + 1 < rows_count
                && row_cells[r]
                    .last()
                    .is_some_and(|c| c.flags.contains(CellFlags::WRAPLINE))
            {
                r += 1;
            }
            let end_r = r;
            if start_r == end_r {
                let (ref text, ref map) = row_texts[start_r];
                row_highlights[start_r] = highlighter.scan_row(text, map, palette);
            } else {
                // Join soft-wrapped physical rows into one logical line indexed by linear column `row_off * cols_count + col`.
                let mut logical = String::new();
                let mut map: Vec<(usize, usize)> = Vec::new();
                for (row_off, row_cells_slice) in row_cells[start_r..=end_r].iter().enumerate() {
                    let base_col = row_off * cols_count;
                    for (col_idx, cell) in row_cells_slice.iter().enumerate() {
                        if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                            continue;
                        }
                        map.push((logical.len(), base_col + col_idx));
                        logical.push(if cell.ch == '\0' { ' ' } else { cell.ch });
                    }
                }
                let logical_spans = highlighter.scan_row(&logical, &map, palette);
                for sp in logical_spans {
                    for row_off in 0..=(end_r - start_r) {
                        let seg_start = row_off * cols_count;
                        let seg_end = seg_start + cols_count;
                        let cs = sp.col_start.max(seg_start);
                        let ce = sp.col_end.min(seg_end);
                        if cs < ce {
                            row_highlights[start_r + row_off].push(HighlightSpan {
                                col_start: cs - seg_start,
                                col_end: ce - seg_start,
                                kind: sp.kind,
                                style: sp.style,
                                matched_text: sp.matched_text.clone(),
                            });
                        }
                    }
                }
            }
            r += 1;
        }
        for spans in &mut row_highlights {
            spans.sort_by_key(|s| s.col_start);
        }
    }

    // Precompute search matches ONLY on visible rows inside `outer` so `[i/N]` never counts
    // offscreen rows during transient resize frames.
    let mut row_search_ranges: Vec<Vec<(usize, usize)>> = Vec::with_capacity(row_cells.len());
    let mut total_search_matches = 0usize;
    for (row_idx, (ref row_text, ref col_by_byte)) in row_texts.iter().enumerate() {
        let py = grid_rect.y as i32 + (row_idx as i32 * metrics.cell_h as i32);
        let ranges = if py < (outer.y + outer.h) as i32 {
            search_lower
                .as_deref()
                .map(|needle| find_search_cols(row_text, col_by_byte, needle))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        total_search_matches += ranges.len();
        row_search_ranges.push(ranges);
    }
    let focused_match = if total_search_matches > 0 {
        Some(search_active_idx % total_search_matches)
    } else {
        None
    };

    let mut seen_matches = 0usize;
    for (row_idx, cells) in row_cells.iter().enumerate() {
        let py = grid_rect.y as i32 + (row_idx as i32 * metrics.cell_h as i32);
        let search_ranges = &row_search_ranges[row_idx];
        let row_match_base = seen_matches;
        seen_matches += search_ranges.len();
        if py >= (outer.y + outer.h) as i32 {
            continue;
        }

        let spans = &row_highlights[row_idx];

        // Draw cells
        let mut span_cursor = 0usize;
        for (col_idx, cell) in cells.iter().enumerate() {
            if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                continue;
            }
            let px = grid_rect.x as i32 + (col_idx as i32 * metrics.cell_w as i32);
            if px >= (outer.x + outer.w) as i32 {
                break;
            }
            let cell_span = if cell.flags.contains(CellFlags::WIDE_CHAR) {
                2
            } else {
                1
            };
            let cw = (metrics.cell_w * cell_span) as i32;
            let ch_h = metrics.cell_h as i32;

            // Advance active highlight span pointer
            while span_cursor < spans.len() && spans[span_cursor].col_end <= col_idx {
                span_cursor += 1;
            }
            let hl_span = spans
                .get(span_cursor)
                .filter(|s| col_idx >= s.col_start && col_idx < s.col_end);

            let search_hit_idx = search_ranges
                .iter()
                .position(|&(s, e)| col_idx >= s && col_idx < e)
                .map(|i| row_match_base + i);

            let mut fg = palette.resolve_vte(cell.fg);
            let mut bg = palette.resolve_vte(cell.bg);
            let mut bold = cell.flags.contains(CellFlags::BOLD);
            let mut underline = cell.flags.contains(CellFlags::UNDERLINE)
                || cell.flags.contains(CellFlags::DOUBLE_UNDERLINE);

            let is_inverse = cell.flags.contains(CellFlags::INVERSE);
            if is_inverse {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(CellFlags::DIM) {
                fg = fg.dim_toward(bg);
            }

            // Apply non-destructive semantic highlight overlay only on default-background,
            // non-inverted cells so inverse video and custom ANSI backgrounds never lose contrast.
            let default_bg = matches!(cell.bg, VteColor::Named(NamedColor::Background));
            if let Some(sp) = hl_span.filter(|_| !is_inverse && default_bg) {
                let default_fg = matches!(cell.fg, VteColor::Named(NamedColor::Foreground));
                if default_fg || sp.style.override_ansi_fg {
                    fg = sp.style.fg;
                }
                if let Some(hl_bg) = sp.style.bg {
                    bg = hl_bg;
                }
                if sp.style.bold {
                    bold = true;
                }
                if sp.style.underline {
                    underline = true;
                }
            }

            if let Some(hit_idx) = search_hit_idx {
                if Some(hit_idx) == focused_match {
                    bg = palette.search_focus_bg;
                    fg = palette.search_focus_fg;
                } else {
                    bg = palette.search_bg;
                    fg = palette.search_fg;
                }
            }
            if cell.selected {
                bg = palette.selection_bg;
                fg = palette.selection_fg;
            }

            // Draw cell background when non-default
            if bg != palette.bg {
                canvas.fill_rect(px, py, cw, ch_h, bg);
            }

            // Cursor cell
            let is_cursor = cursor_visible && row_idx == cursor_row && col_idx == cursor_col;
            if is_cursor {
                let cur_stroke = scaled_i32(2, scale).max(2);
                match cursor_shape {
                    CursorShape::Block | CursorShape::HollowBlock => {
                        if is_focused && cursor_shape == CursorShape::Block {
                            canvas.fill_rect(px, py, cw, ch_h, palette.cursor_bg);
                            fg = palette.cursor_fg;
                        } else {
                            canvas.stroke_rect(px, py, cw, ch_h, palette.cursor_bg);
                        }
                    }
                    CursorShape::Beam => {
                        canvas.fill_rect(px, py, cur_stroke, ch_h, palette.cursor_bg);
                    }
                    CursorShape::Underline => {
                        canvas.fill_rect(
                            px,
                            py + ch_h - cur_stroke,
                            cw,
                            cur_stroke,
                            palette.cursor_bg,
                        );
                    }
                    CursorShape::Hidden => {}
                }
            }

            // Glyph / geometric box drawing
            let ch = cell.ch;
            if ((ch != ' ' && ch != '\0') || !cell.zerowidth.is_empty())
                && !cell.flags.contains(CellFlags::HIDDEN)
                && !canvas.draw_box_or_block(ch, px, py, cw, ch_h, fg)
            {
                let face = if bold {
                    FontFace::MonoBold
                } else {
                    FontFace::MonoRegular
                };
                // Compose common Latin base + combining diacritic (e.g. `e` + U+0301 -> `é`) when available;
                // otherwise draw base plus any combining marks centered over the cell.
                let (drawn_base, rest_zw): (char, &[char]) =
                    if let Some(&first_zw) = cell.zerowidth.first() {
                        if let Some(precomposed) = compose_combining(ch, first_zw) {
                            (precomposed, &cell.zerowidth[1..])
                        } else {
                            (ch, &cell.zerowidth[..])
                        }
                    } else {
                        (ch, &[])
                    };
                if drawn_base != ' ' && drawn_base != '\0' {
                    let glyph = fonts.rasterize(face, drawn_base, metrics.font_px);
                    canvas.draw_glyph(
                        px,
                        py + metrics.baseline,
                        &glyph,
                        fg,
                        (outer.x + outer.w) as i32,
                    );
                }
                for &zw in rest_zw {
                    let zg = fonts.rasterize(face, zw, metrics.font_px);
                    let mark_pen_x = if zg.metrics.xmin < 0 {
                        px + (cw - zg.metrics.width as i32) / 2 - zg.metrics.xmin
                    } else {
                        px
                    };
                    canvas.draw_glyph(
                        mark_pen_x,
                        py + metrics.baseline,
                        &zg,
                        fg,
                        (outer.x + outer.w) as i32,
                    );
                }
            }

            let line_t = scaled_i32(1, scale).max(1);
            if underline {
                canvas.fill_rect(px, py + ch_h - line_t * 2, cw, line_t, fg);
            }
            if cell.flags.contains(CellFlags::STRIKEOUT) {
                canvas.fill_rect(px, py + ch_h / 2, cw, line_t, fg);
            }
        }
    }

    // Subtle left focus accent bar on active split pane
    if show_header && is_tab_active_pane {
        canvas.fill_rect(
            outer.x as i32,
            outer.y as i32,
            scaled_i32(2, scale).max(2),
            outer.h as i32,
            palette.border_active,
        );
    }

    canvas.reset_clip();

    (
        PaneRenderInfo {
            pane_id: pane.id,
            outer,
            grid_rect,
            row_highlights,
        },
        total_search_matches,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_status_hud(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    y: u32,
    status_hud_h: u32,
    width: u32,
    snapshot: &BrokerSnapshot,
    focused_pane: Option<&Pane>,
    panes: &HashMap<u64, Pane>,
    scale: f64,
) {
    let w = width as i32;
    let h = status_hud_h as i32;
    let y0 = y as i32;
    canvas.fill_rect(0, y0, w, h, palette.chrome_bg);
    canvas.fill_rect(0, y0, w, 1, palette.border);

    let badge_h = scaled_i32(26, scale);
    let badge_y = y0 + (h - badge_h) / 2;
    let sz = scaled_f32(11.5, scale);
    let gap = scaled_i32(6, scale);
    let logical_w = (width as f64 / scale.clamp(1.0, 4.0)).round() as u32;

    // Right-side summary first (elapsed box uptime + counts + palette hint), progressively
    // compacting at narrow widths so left-side mission telemetry never collides or overlaps.
    let mut right_x = w - scaled_i32(8, scale);
    // Ctrl+Shift+P is still available when the optional Ctrl+K binding is off.
    let (hint_ico, hint) = if logical_w >= 1040 {
        (Some(IconKind::Terminal), "Ctrl+Shift+P  Palette")
    } else {
        (None, "Ctrl+Shift+P")
    };
    let hint_w = measure_icon_badge(fonts, hint_ico, "", hint, sz, scale);
    if right_x - hint_w >= scaled_i32(8, scale) {
        right_x -= hint_w;
        canvas.draw_icon_token_badge(
            fonts,
            hint_ico,
            right_x,
            badge_y,
            badge_h,
            "",
            palette.steel_ink,
            hint,
            palette.fg_dim,
            None,
            None,
            palette,
            sz,
            scale,
            right_x + hint_w,
        );
    }

    if logical_w >= 620 {
        if let Some(elapsed) = snapshot.elapsed_hhmm() {
            let (up_tag, up_lbl) = if logical_w >= 960 {
                ("[up]", elapsed.as_str())
            } else {
                ("", elapsed.as_str())
            };
            let ew = measure_icon_badge(fonts, Some(IconKind::Clock), up_tag, up_lbl, sz, scale);
            if right_x - ew - gap >= scaled_i32(140, scale) {
                right_x -= ew + gap;
                canvas.draw_icon_token_badge(
                    fonts,
                    Some(IconKind::Clock),
                    right_x,
                    badge_y,
                    badge_h,
                    up_tag,
                    palette.fg_dim,
                    up_lbl,
                    palette.fg,
                    None,
                    None,
                    palette,
                    sz,
                    scale,
                    right_x + ew,
                );
            }
        }
    }

    if logical_w >= 680 && !snapshot.creds.is_empty() {
        let lbl = format!("{}", snapshot.creds.len());
        let cw = measure_icon_badge(fonts, Some(IconKind::Key), "[cred]", &lbl, sz, scale);
        if right_x - cw - gap >= scaled_i32(180, scale) {
            right_x -= cw + gap;
            canvas.draw_icon_token_badge(
                fonts,
                Some(IconKind::Key),
                right_x,
                badge_y,
                badge_h,
                "[cred]",
                palette.magenta_ink,
                &lbl,
                palette.fg,
                None,
                None,
                palette,
                sz,
                scale,
                right_x + cw,
            );
        }
    }

    if logical_w >= 740 && !snapshot.playbooks.is_empty() {
        let lbl = format!("{}", snapshot.playbooks.len());
        let pw = measure_icon_badge(fonts, Some(IconKind::Book), "[pb]", &lbl, sz, scale);
        if right_x - pw - gap >= scaled_i32(220, scale) {
            right_x -= pw + gap;
            canvas.draw_icon_token_badge(
                fonts,
                Some(IconKind::Book),
                right_x,
                badge_y,
                badge_h,
                "[pb]",
                palette.steel_ink,
                &lbl,
                palette.fg,
                None,
                None,
                palette,
                sz,
                scale,
                right_x + pw,
            );
        }
    }

    let start_x = scaled_i32(8, scale);
    let left_max = (right_x - scaled_i32(8, scale)).max(start_x);
    let avail = (left_max - start_x).max(0);

    // Build prioritized left-side HUD badges and fit in 3 passes:
    //   Pass 1: full labels when everything fits.
    //   Pass 2: compact suffixes before dropping ANY badge (preserving `[vpn]` and `[rec]`).
    //   Pass 3: drop lowest-priority badges and display a `+{hidden}` overflow pill.
    struct HudBadge {
        priority: u8, // lower = higher importance (0 = keep longest)
        icon: IconKind,
        tag: &'static str,
        tag_col: Rgb,
        full_lbl: String,
        compact_lbl: String,
        lbl_col: Rgb,
        bg_ovr: Option<Rgb>,
        border_ovr: Option<Rgb>,
        full_w: i32,
        compact_w: i32,
        use_compact: bool,
        visible: bool,
    }

    let mut badges: Vec<HudBadge> = Vec::with_capacity(7);
    let mut add_badge = |fonts: &mut FontAtlas,
                         priority: u8,
                         icon: IconKind,
                         tag: &'static str,
                         tag_col: Rgb,
                         full_lbl: String,
                         compact_lbl: String,
                         lbl_col: Rgb,
                         bg_ovr: Option<Rgb>,
                         border_ovr: Option<Rgb>| {
        let full_w = measure_icon_badge(fonts, Some(icon), tag, &full_lbl, sz, scale);
        let compact_w = measure_icon_badge(fonts, Some(icon), tag, &compact_lbl, sz, scale);
        badges.push(HudBadge {
            priority,
            icon,
            tag,
            tag_col,
            full_lbl,
            compact_lbl,
            lbl_col,
            bg_ovr,
            border_ovr,
            full_w,
            compact_w,
            use_compact: false,
            visible: true,
        });
    };

    // 1. Box badge
    if let Some(b) = &snapshot.active_box {
        add_badge(
            fonts,
            0,
            IconKind::Package,
            "[box]",
            palette.beacon_ink,
            format!("{} ({})", b.name, b.platform),
            b.name.clone(),
            palette.fg,
            None,
            None,
        );
    } else {
        let (icon, tag, label, compact) = if snapshot.broker_available {
            (IconKind::Package, "[box]", "No open box", "None")
        } else {
            (IconKind::Terminal, "[i]", "Standalone", "Solo")
        };
        add_badge(
            fonts,
            0,
            icon,
            tag,
            palette.steel_ink,
            label.to_string(),
            compact.to_string(),
            palette.fg_dim,
            None,
            None,
        );
    }

    // 2. Active target badge (unified Beacon Ink `[tgt]` across HUD, pane header, and palette)
    let active_target = focused_pane
        .and_then(|p| p.target_tag.as_deref())
        .and_then(|name| snapshot.target_by_name(name))
        .or_else(|| snapshot.current_target());
    if let Some(tgt) = active_target {
        let full = match tgt.primary_address() {
            Some(addr) => format!("{} {addr}", tgt.name),
            None => tgt.name.clone(),
        };
        add_badge(
            fonts,
            1,
            IconKind::Capture,
            "[tgt]",
            palette.beacon_ink,
            full,
            tgt.name.clone(),
            palette.fg,
            None,
            None,
        );
    }

    // 3. VPN status badge (high priority — preserved above scans/serve on narrow windows)
    let (vpn_ico, vpn_tag, vpn_tag_col, vpn_lbl, vpn_compact, vpn_lbl_col) =
        if let Some(ip) = &snapshot.vpn.address {
            (
                IconKind::Wifi,
                "[vpn]",
                palette.ok_ink,
                ip.as_str(),
                "up",
                palette.fg,
            )
        } else if snapshot.vpn.running {
            (
                IconKind::Wifi,
                "[vpn]",
                palette.warn_ink,
                "connecting",
                "...",
                palette.warn_ink,
            )
        } else {
            (
                IconKind::AlertTriangle,
                "[!]",
                palette.warn_ink,
                "VPN off",
                "Off",
                palette.fg_dim,
            )
        };
    add_badge(
        fonts,
        2,
        vpn_ico,
        vpn_tag,
        vpn_tag_col,
        vpn_lbl.to_string(),
        vpn_compact.to_string(),
        vpn_lbl_col,
        None,
        None,
    );

    // 4. Recording count badge (kept alongside VPN so active recording stays unmistakable)
    let local_recs = panes.values().filter(|p| p.recorder.is_recording()).count();
    let total_recs = local_recs.max(snapshot.recordings.len());
    if total_recs > 0 {
        let full = if let Some((tgt, secs)) = focused_pane.and_then(|p| p.recorder.status()) {
            format!("{total_recs} · {tgt} {}", format_duration(secs))
        } else {
            format!("{total_recs} active")
        };
        add_badge(
            fonts,
            3,
            IconKind::Video,
            "[rec]",
            palette.fault_ink,
            full,
            format!("{total_recs}"),
            palette.fg,
            Some(palette.hl_fault_bg),
            Some(palette.fault_ink),
        );
    }

    // 5. Running scans badge (neutral active-scan telemetry in Steel Ink)
    if !snapshot.scans.is_empty() {
        let full = if snapshot.scans.len() == 1 {
            format!("{} {}", snapshot.scans[0].target, snapshot.scans[0].plan)
        } else {
            format!("{} active", snapshot.scans.len())
        };
        add_badge(
            fonts,
            4,
            IconKind::Sliders,
            "[scan]",
            palette.steel_ink,
            full,
            format!("{}", snapshot.scans.len()),
            palette.fg,
            None,
            None,
        );
    }

    // 6. HTTP serve badge (Steel Ink, unified with palette `[srv]`)
    if let Some(srv) = &snapshot.serve {
        add_badge(
            fonts,
            5,
            IconKind::Server,
            "[srv]",
            palette.steel_ink,
            format!(":{} ({})", srv.port, srv.offered.len()),
            format!(":{}", srv.port),
            palette.fg,
            None,
            None,
        );
    }

    // 7. Co-evolved IPC connected badge
    if snapshot.ipc_connected {
        add_badge(
            fonts,
            6,
            IconKind::Link,
            "[ipc]",
            palette.ok_ink,
            "live".to_string(),
            String::new(),
            palette.fg_dim,
            None,
            None,
        );
    }

    let total_width = |items: &[HudBadge]| -> i32 {
        let mut sum = 0i32;
        let mut count = 0i32;
        for b in items.iter().filter(|b| b.visible) {
            sum += if b.use_compact { b.compact_w } else { b.full_w };
            count += 1;
        }
        if count > 1 {
            sum += gap * (count - 1);
        }
        sum
    };

    // Pass 2: compact suffixes (widest/lowest-priority first) before hiding anything.
    if total_width(&badges) > avail {
        let mut order: Vec<usize> = (0..badges.len()).collect();
        order.sort_by_key(|&i| {
            std::cmp::Reverse((badges[i].priority, badges[i].full_w - badges[i].compact_w))
        });
        for idx in order {
            if total_width(&badges) <= avail {
                break;
            }
            if badges[idx].compact_w < badges[idx].full_w {
                badges[idx].use_compact = true;
            }
        }
    }

    // Pass 3: drop lowest-priority badges if still over budget, reserving room for `+{hidden}`.
    let mut hidden_count = 0usize;
    let mut order_drop: Vec<usize> = (0..badges.len()).collect();
    order_drop.sort_by_key(|&i| std::cmp::Reverse(badges[i].priority));
    for idx in order_drop {
        let cur_w = total_width(&badges);
        let ov_extra = if hidden_count > 0 {
            let ov_w = measure_icon_badge(fonts, None, &format!("+{hidden_count}"), "", sz, scale);
            if cur_w > 0 {
                gap + ov_w
            } else {
                ov_w
            }
        } else {
            0
        };
        if cur_w + ov_extra <= avail {
            break;
        }
        badges[idx].visible = false;
        hidden_count += 1;
    }

    // Render fitted badges in canonical order
    let mut x = start_x;
    for b in &badges {
        if !b.visible {
            continue;
        }
        let (lbl, bw) = if b.use_compact {
            (b.compact_lbl.as_str(), b.compact_w)
        } else {
            (b.full_lbl.as_str(), b.full_w)
        };
        if x + bw > left_max {
            hidden_count += 1;
            continue;
        }
        canvas.draw_icon_token_badge(
            fonts,
            Some(b.icon),
            x,
            badge_y,
            badge_h,
            b.tag,
            b.tag_col,
            lbl,
            b.lbl_col,
            b.bg_ovr,
            b.border_ovr,
            palette,
            sz,
            scale,
            x + bw,
        );
        x += bw + gap;
    }

    // Render `+{hidden}` overflow indicator whenever any active HUD badge was elided
    if hidden_count > 0 {
        let ov_lbl = format!("+{hidden_count}");
        let ov_w = measure_icon_badge(fonts, None, &ov_lbl, "", sz, scale);
        if x + ov_w <= left_max {
            canvas.draw_icon_token_badge(
                fonts,
                None,
                x,
                badge_y,
                badge_h,
                &ov_lbl,
                palette.steel_ink,
                "",
                palette.fg,
                None,
                None,
                palette,
                sz,
                scale,
                x + ov_w,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_search_bar(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    metrics: CellMetrics,
    anchor: Rect,
    search: &SearchState,
    match_count: usize,
    scale: f64,
) {
    // Strictly contain the search bar inside the focused pane's grid so even triple-split
    // 480px windows never overlap a sibling pane.
    let margin = scaled_i32(6, scale).min((anchor.w as i32) / 10);
    let max_in_pane = (anchor.w as i32 - margin * 2).max(0);
    let bw = scaled_i32(340, scale).min(max_in_pane);
    if bw < scaled_i32(48, scale) {
        return;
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
    if !search.query.is_empty() {
        if text_avail >= caret_w {
            let caret_x = (q_end + 2).min(text_max - caret_w);
            canvas.fill_rect(
                caret_x,
                by + scaled_i32(7, scale),
                caret_w,
                bh - scaled_i32(14, scale),
                palette.beacon_ink,
            );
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
}

fn render_toast(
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

fn render_palette_modal(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    width: u32,
    height: u32,
    modal: &CommandPalette,
    scale: f64,
) -> usize {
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

    // Inline placeholder fill mode (when a playbook command still has `<Placeholder>`)
    if let Some(prompt) = &modal.placeholder_prompt {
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
            if modal.reveal_secrets {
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
            fonts.measure_text(FontFace::MonoBold, state_lbl, state_sz) as i32
                + scaled_i32(10, scale)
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
        let input_display = prompt.display_input(modal.reveal_secrets);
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
        canvas.fill_rect(
            (in_end + 2).min(in_max - caret_w),
            iy + scaled_i32(7, scale),
            caret_w,
            ih - scaled_i32(14, scale),
            palette.beacon_ink,
        );

        // Width-aware hint line so Enter/Esc instructions never clip at minimum width
        let hint_sz = scaled_f32(11.0, scale);
        let hint_text = if mw >= scaled_i32(520, scale) {
            if is_secret {
                "Preview — Enter: confirm · Tab: toggle secrets · Esc: cancel"
            } else {
                "Preview — Enter: confirm · Esc: cancel"
            }
        } else if is_secret {
            if modal.reveal_secrets {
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
        let pv = prompt.preview_with_reveal(modal.reveal_secrets);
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
        return 1;
    }

    // Header input row
    let header_h = scaled_i32(44, scale);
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
        canvas.fill_rect(
            q_start_x,
            q_y + scaled_i32(7, scale),
            caret_w,
            q_h - scaled_i32(14, scale),
            palette.beacon_ink,
        );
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
        canvas.fill_rect(
            (q_end + 2).min(q_max_x - caret_w),
            q_y + scaled_i32(7, scale),
            caret_w,
            q_h - scaled_i32(14, scale),
            palette.beacon_ink,
        );
    }

    // Mode hint bar + right-aligned selection counter (width-aware so Enter never clips)
    let hint_y = my + header_h + scaled_i32(6, scale);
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

    // Results list (fixed tabular badge column + Azeret Mono titles for crisp 1/l and 0/O legibility)
    let list_top = hint_y + scaled_i32(22, scale);
    let preview_h = scaled_i32(60, scale);
    let list_bottom = my + mh - preview_h - scaled_i32(10, scale);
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

    // Bottom preview footer (2-line wrapped with clean ellipsis so long commands stay legible)
    let py = my + mh - preview_h - scaled_i32(4, scale);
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
    max_rows
}

/// Truncate `text` at a clean character boundary with `…` when wider than `max_w`.
fn truncate_with_ellipsis(
    fonts: &mut FontAtlas,
    face: FontFace,
    text: &str,
    size: f32,
    max_w: i32,
) -> String {
    if text.is_empty() || max_w <= 0 {
        return String::new();
    }
    if (fonts.measure_text(face, text, size) as i32) <= max_w {
        return text.to_string();
    }
    let ellipsis_w = fonts.measure_text(face, "…", size) as i32;
    let budget = (max_w - ellipsis_w).max(0);
    let mut fit_end = 0usize;
    for (idx, ch) in text.char_indices() {
        let next_end = idx + ch.len_utf8();
        if (fonts.measure_text(face, &text[..next_end], size) as i32) > budget {
            break;
        }
        fit_end = next_end;
    }
    let mut out = text[..fit_end].trim_end().to_string();
    if !out.is_empty() || ellipsis_w <= max_w {
        out.push('…');
    }
    out
}

/// Return the longest trailing UTF-8 slice of `text` whose rendered width fits within `max_w`.
fn tail_slice_for_width<'a>(
    fonts: &mut FontAtlas,
    face: FontFace,
    text: &'a str,
    size: f32,
    max_w: i32,
) -> &'a str {
    if text.is_empty() || (fonts.measure_text(face, text, size) as i32) <= max_w {
        return text;
    }
    for (byte_idx, _) in text.char_indices().skip(1) {
        let slice = &text[byte_idx..];
        if (fonts.measure_text(face, slice, size) as i32) <= max_w {
            return slice;
        }
    }
    text.char_indices()
        .last()
        .map(|(i, _)| &text[i..])
        .unwrap_or("")
}

/// Wrap monospace text across at most `max_lines` lines within `max_w`, adding `…` if truncated.
fn wrap_mono_lines(
    fonts: &mut FontAtlas,
    face: FontFace,
    text: &str,
    size: f32,
    max_w: i32,
    max_lines: usize,
) -> Vec<String> {
    if max_lines == 0 || text.is_empty() {
        return Vec::new();
    }
    let ellipsis_w = fonts.measure_text(face, "…", size) as i32;
    let mut lines = Vec::with_capacity(max_lines);
    let mut rest = text;

    for line_idx in 0..max_lines {
        if rest.is_empty() {
            break;
        }
        if (fonts.measure_text(face, rest, size) as i32) <= max_w {
            lines.push(rest.to_string());
            return lines;
        }
        let is_last = line_idx + 1 == max_lines;
        let budget = if is_last {
            (max_w - ellipsis_w).max(12)
        } else {
            max_w.max(12)
        };
        let mut fit_end = 0usize;
        let mut last_space = None;
        for (idx, ch) in rest.char_indices() {
            let next_end = idx + ch.len_utf8();
            if (fonts.measure_text(face, &rest[..next_end], size) as i32) > budget {
                break;
            }
            fit_end = next_end;
            if ch == ' ' {
                last_space = Some(idx);
            }
        }
        if fit_end == 0 {
            fit_end = rest.chars().next().map(char::len_utf8).unwrap_or(0);
        }
        if is_last {
            let mut out = rest[..fit_end].trim_end().to_string();
            out.push('…');
            lines.push(out);
            return lines;
        }
        let split_at = match last_space {
            Some(sp) if sp * 2 >= fit_end => sp,
            _ => fit_end,
        };
        lines.push(rest[..split_at].trim_end().to_string());
        rest = rest[split_at..].trim_start();
    }
    lines
}

#[derive(Clone)]
struct CellDraw {
    ch: char,
    zerowidth: Vec<char>,
    fg: VteColor,
    bg: VteColor,
    flags: CellFlags,
    selected: bool,
}

impl Default for CellDraw {
    fn default() -> Self {
        Self {
            ch: ' ',
            zerowidth: Vec::new(),
            fg: VteColor::Named(NamedColor::Foreground),
            bg: VteColor::Named(NamedColor::Background),
            flags: CellFlags::empty(),
            selected: false,
        }
    }
}

/// Precompose common Latin base + combining diacritic pairs into NFC characters so embedded Latin fonts
/// render them crisply without relying on OpenType GPOS mark positioning.
fn compose_combining(base: char, mark: char) -> Option<char> {
    match (base, mark) {
        // Combining acute accent U+0301
        ('a', '\u{0301}') => Some('á'),
        ('e', '\u{0301}') => Some('é'),
        ('i', '\u{0301}') => Some('í'),
        ('o', '\u{0301}') => Some('ó'),
        ('u', '\u{0301}') => Some('ú'),
        ('y', '\u{0301}') => Some('ý'),
        ('A', '\u{0301}') => Some('Á'),
        ('E', '\u{0301}') => Some('É'),
        ('I', '\u{0301}') => Some('Í'),
        ('O', '\u{0301}') => Some('Ó'),
        ('U', '\u{0301}') => Some('Ú'),
        ('Y', '\u{0301}') => Some('Ý'),
        // Combining grave accent U+0300
        ('a', '\u{0300}') => Some('à'),
        ('e', '\u{0300}') => Some('è'),
        ('i', '\u{0300}') => Some('ì'),
        ('o', '\u{0300}') => Some('ò'),
        ('u', '\u{0300}') => Some('ù'),
        ('A', '\u{0300}') => Some('À'),
        ('E', '\u{0300}') => Some('È'),
        ('I', '\u{0300}') => Some('Ì'),
        ('O', '\u{0300}') => Some('Ò'),
        ('U', '\u{0300}') => Some('Ù'),
        // Combining circumflex U+0302
        ('a', '\u{0302}') => Some('â'),
        ('e', '\u{0302}') => Some('ê'),
        ('i', '\u{0302}') => Some('î'),
        ('o', '\u{0302}') => Some('ô'),
        ('u', '\u{0302}') => Some('û'),
        ('A', '\u{0302}') => Some('Â'),
        ('E', '\u{0302}') => Some('Ê'),
        ('I', '\u{0302}') => Some('Î'),
        ('O', '\u{0302}') => Some('Ô'),
        ('U', '\u{0302}') => Some('Û'),
        // Combining tilde U+0303
        ('a', '\u{0303}') => Some('ã'),
        ('n', '\u{0303}') => Some('ñ'),
        ('o', '\u{0303}') => Some('õ'),
        ('A', '\u{0303}') => Some('Ã'),
        ('N', '\u{0303}') => Some('Ñ'),
        ('O', '\u{0303}') => Some('Õ'),
        // Combining diaeresis U+0308
        ('a', '\u{0308}') => Some('ä'),
        ('e', '\u{0308}') => Some('ë'),
        ('i', '\u{0308}') => Some('ï'),
        ('o', '\u{0308}') => Some('ö'),
        ('u', '\u{0308}') => Some('ü'),
        ('y', '\u{0308}') => Some('ÿ'),
        ('A', '\u{0308}') => Some('Ä'),
        ('E', '\u{0308}') => Some('Ë'),
        ('I', '\u{0308}') => Some('Ï'),
        ('O', '\u{0308}') => Some('Ö'),
        ('U', '\u{0308}') => Some('Ü'),
        ('Y', '\u{0308}') => Some('Ÿ'),
        // Combining cedilla U+0327
        ('c', '\u{0327}') => Some('ç'),
        ('C', '\u{0327}') => Some('Ç'),
        _ => None,
    }
}

fn find_search_cols(
    row_text: &str,
    col_by_byte: &[(usize, usize)],
    needle_lower: &str,
) -> Vec<(usize, usize)> {
    if needle_lower.is_empty() {
        return Vec::new();
    }
    let hay_lower = row_text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(rel) = hay_lower[start..].find(needle_lower) {
        let abs_start = start + rel;
        let abs_end = abs_start + needle_lower.len();
        let c0 = col_by_byte
            .binary_search_by_key(&abs_start, |&(b, _)| b)
            .map(|i| col_by_byte[i].1)
            .unwrap_or(0);
        let c1 = col_by_byte
            .binary_search_by_key(&abs_end, |&(b, _)| b)
            .map(|i| col_by_byte[i].1)
            .unwrap_or_else(|i| if i == 0 { c0 } else { col_by_byte[i - 1].1 + 1 });
        if c1 > c0 {
            out.push((c0, c1));
        }
        start = abs_end.max(start + 1);
        if start >= hay_lower.len() {
            break;
        }
    }
    out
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
