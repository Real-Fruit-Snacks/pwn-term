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
use crate::ui::palette::{BadgeKind, CommandPalette};

pub const TAB_BAR_H: u32 = 34;
pub const HORIZON_RULE_H: u32 = 2;
pub const STATUS_HUD_H: u32 = 32;
pub const PANE_HEADER_H: u32 = 22;

/// Click hit-test targets captured during each render frame.
#[derive(Debug, Clone, Default)]
pub struct FrameHitMap {
    pub tabs: Vec<(usize, Rect)>,
    pub new_tab_btn: Option<Rect>,
    pub hl_toggle_btn: Option<Rect>,
    pub theme_toggle_btn: Option<Rect>,
    pub panes: Vec<PaneRenderInfo>,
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
) -> FrameHitMap {
    let mut canvas = Canvas::new(buf, width, height);
    let mut hit = FrameHitMap::default();
    canvas.clear(palette.bg);

    if width < 64 || height < TAB_BAR_H + HORIZON_RULE_H + STATUS_HUD_H + 16 {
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
        &mut hit,
    );
    canvas.draw_horizon_rule(
        0,
        TAB_BAR_H as i32,
        width as i32,
        HORIZON_RULE_H as i32,
        palette,
    );

    // 2. Active Tab Workspace (BSP Split Panes)
    let ws_top = TAB_BAR_H + HORIZON_RULE_H;
    let ws_h = height.saturating_sub(ws_top + STATUS_HUD_H);
    let ws_rect = Rect {
        x: 0,
        y: ws_top,
        w: width,
        h: ws_h,
    };

    if let Some(tab) = tabs.get(active_tab) {
        let layout_rects = tab.layout(ws_rect, 1);
        let multi_pane = layout_rects.len() > 1;
        // Draw 1px split divider background under workspace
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
                let is_focused = pane_id == tab.focused && window_focused && !palette_modal.open;
                let show_header = multi_pane
                    || pane.target_tag.is_some()
                    || pane.recorder.is_recording()
                    || tab.zoomed;
                let info = render_pane(
                    &mut canvas,
                    fonts,
                    palette,
                    metrics,
                    pane,
                    rect,
                    is_focused,
                    pane_id == tab.focused,
                    show_header,
                    tab.zoomed,
                    snapshot,
                    highlighter,
                    if search.open && !search.query.is_empty() {
                        Some(search.query.as_str())
                    } else {
                        None
                    },
                    padding_px,
                );
                hit.panes.push(info);
            }
        }
    }

    // 3. Bottom Live `pwn-broker` Status HUD
    let focused_pane = tabs
        .get(active_tab)
        .and_then(|t| panes.get(&t.focused));
    render_status_hud(
        &mut canvas,
        fonts,
        palette,
        height - STATUS_HUD_H,
        width,
        snapshot,
        focused_pane,
        panes,
    );

    // 4. Floating Search Bar (Ctrl+Shift+F)
    if search.open {
        render_search_bar(&mut canvas, fonts, palette, width, ws_top + 8, search);
    }

    // 5. Quick-Insert Command Palette Modal (Ctrl+K / Ctrl+Shift+P)
    if palette_modal.open {
        render_palette_modal(&mut canvas, fonts, palette, width, height, palette_modal);
    }

    // 6. Toast Notification (always painted above backdrop so feedback stays legible)
    if let Some(t) = toast {
        render_toast(&mut canvas, fonts, palette, width, height - STATUS_HUD_H - 36, t);
    }

    hit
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
    hit: &mut FrameHitMap,
) {
    let w = canvas.width as i32;
    let h = TAB_BAR_H as i32;
    canvas.fill_rect(0, 0, w, h, palette.chrome_bg);

    let font_sz = 12.0f32;
    let badge_h = 22;
    let badge_y = (h - badge_h) / 2;

    // Right-side controls first so we know max_x for tabs
    let theme_lbl = palette.kind.label();
    let theme_w = (fonts.measure_text(FontFace::MonoRegular, theme_lbl, 11.0) as i32) + 18;
    let theme_x = w - theme_w - 8;
    canvas.fill_rounded_rect(
        theme_x,
        badge_y,
        theme_w,
        badge_h,
        4,
        palette.badge_bg,
        Some(palette.badge_border),
    );
    let asc = fonts.ui_ascent(11.0);
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        theme_lbl,
        theme_x + 9,
        badge_y + (badge_h + asc) / 2 - 1,
        11.0,
        palette.fg_dim,
        theme_x + theme_w - 4,
    );
    hit.theme_toggle_btn = Some(Rect {
        x: theme_x.max(0) as u32,
        y: badge_y as u32,
        w: theme_w.max(0) as u32,
        h: badge_h as u32,
    });

    let hl_w = 74;
    let hl_x = theme_x - hl_w - 6;
    canvas.draw_token_badge(
        fonts,
        hl_x,
        badge_y,
        badge_h,
        "[hl]",
        if hl_enabled {
            palette.ok_ink
        } else {
            palette.fg_dim
        },
        if hl_enabled { "ON" } else { "OFF" },
        if hl_enabled {
            palette.fg
        } else {
            palette.fg_dim
        },
        None,
        None,
        palette,
        11.0,
        hl_x + hl_w,
    );
    hit.hl_toggle_btn = Some(Rect {
        x: hl_x.max(0) as u32,
        y: badge_y as u32,
        w: hl_w as u32,
        h: badge_h as u32,
    });

    let tabs_max_x = (hl_x - 38).max(120);

    // Brand identifier token on far left
    let mut x = 8;
    let brand_w = canvas.draw_token_badge(
        fonts,
        x,
        badge_y,
        badge_h,
        ">_",
        palette.beacon_ink,
        "pwn-term",
        palette.fg,
        Some(palette.chrome_surface),
        Some(palette.border),
        palette,
        11.5,
        tabs_max_x,
    );
    x += brand_w + 10;

    // Tabs
    let max_tab_w = ((tabs_max_x - x) / (tabs.len().max(1) as i32)).clamp(90, 210);
    for (idx, tab) in tabs.iter().enumerate() {
        if x + 60 > tabs_max_x {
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
            .or_else(|| focused_pane.map(Pane::display_title))
            .unwrap_or_else(|| format!("tab {}", idx + 1));
        let label = if pane_ids.len() > 1 {
            format!("{} ({})", raw_title, pane_ids.len())
        } else {
            raw_title
        };

        let rec_extra = if any_rec { 32 } else { 0 };
        let tab_w = (fonts.measure_text(FontFace::UiBold, &label, font_sz) as i32 + 44 + rec_extra)
            .clamp(92, max_tab_w.max(240))
            .min(tabs_max_x - x);

        let bg = if is_active {
            palette.chrome_elevated
        } else {
            palette.chrome_surface
        };
        let border = if is_active {
            palette.border
        } else {
            palette.chrome_bg
        };
        canvas.fill_rounded_rect(x, 5, tab_w, h - 7, 4, bg, Some(border));
        if is_active {
            canvas.fill_rect(x + 2, h - 3, tab_w - 4, 2, palette.beacon_fill);
        }

        let num_str = format!("{}", idx + 1);
        let base_y = 5 + (h - 7 + fonts.ui_ascent(font_sz)) / 2 - 1;
        let num_end = canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &num_str,
            x + 8,
            base_y,
            11.0,
            if is_active {
                palette.beacon_ink
            } else {
                palette.fg_dim
            },
            x + tab_w - 6,
        );
        let mut text_x = num_end + 7;
        if any_rec {
            let rec_end = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                "REC",
                text_x,
                base_y,
                10.5,
                palette.fault_ink,
                x + tab_w - 6,
            );
            text_x = rec_end + 5;
        }
        canvas.draw_text(
            fonts,
            if is_active {
                FontFace::UiBold
            } else {
                FontFace::UiRegular
            },
            &label,
            text_x,
            base_y,
            font_sz,
            if is_active {
                palette.fg
            } else {
                palette.fg_dim
            },
            x + tab_w - 8,
        );

        hit.tabs.push((
            idx,
            Rect {
                x: x as u32,
                y: 4,
                w: tab_w as u32,
                h: (h - 6) as u32,
            },
        ));
        x += tab_w + 4;
    }

    // New tab `+` button
    let plus_w = 26;
    if x + plus_w <= hl_x - 6 {
        canvas.fill_rounded_rect(
            x,
            badge_y,
            plus_w,
            badge_h,
            4,
            palette.badge_bg,
            Some(palette.badge_border),
        );
        let base_y = badge_y + (badge_h + fonts.ui_ascent(14.0)) / 2 - 1;
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            "+",
            x + 8,
            base_y,
            14.0,
            palette.steel_ink,
            x + plus_w - 2,
        );
        hit.new_tab_btn = Some(Rect {
            x: x as u32,
            y: badge_y as u32,
            w: plus_w as u32,
            h: badge_h as u32,
        });
    }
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
    padding_px: u32,
) -> PaneRenderInfo {
    // Fill pane background
    canvas.fill_rect(
        outer.x as i32,
        outer.y as i32,
        outer.w as i32,
        outer.h as i32,
        palette.bg,
    );

    let header_h = if show_header { PANE_HEADER_H } else { 0 };
    if show_header && outer.h > header_h {
        let hx = outer.x as i32;
        let hy = outer.y as i32;
        let hw = outer.w as i32;
        let hh = header_h as i32;
        canvas.fill_rect(hx, hy, hw, hh, palette.chrome_surface);
        canvas.fill_rect(
            hx,
            hy + hh - 1,
            hw,
            1,
            if is_tab_active_pane {
                palette.border_active
            } else {
                palette.border
            },
        );

        let mut px = hx + 8;
        let base_y = hy + (hh + fonts.ui_ascent(11.0)) / 2 - 1;
        let max_x = hx + hw - 8;

        let backend_lbl = pane.backend.short_label();
        px = canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &backend_lbl,
            px,
            base_y,
            11.0,
            if is_tab_active_pane {
                palette.steel_ink
            } else {
                palette.fg_dim
            },
            max_x,
        ) + 10;

        if let Some(tag) = &pane.target_tag {
            let ip_suffix = snapshot
                .target_by_name(tag)
                .and_then(|t| t.primary_address())
                .map(|ip| format!(" {ip}"))
                .unwrap_or_default();
            px = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                &format!("[tgt:{tag}{ip_suffix}]"),
                px,
                base_y,
                11.0,
                palette.beacon_ink,
                max_x,
            ) + 10;
        }

        if let Some((rec_tgt, secs)) = pane.recorder.status() {
            px = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                &format!("[REC {rec_tgt} {}]", format_duration(secs)),
                px,
                base_y,
                11.0,
                palette.fault_ink,
                max_x,
            ) + 10;
        }

        if zoomed {
            let _ = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                "[ZOOM]",
                px,
                base_y,
                11.0,
                palette.warn_ink,
                max_x,
            );
        }

        // Display scrollback offset on right side of header
        let scroll_off = pane.term.lock().grid().display_offset();
        if scroll_off > 0 {
            let s = format!("[+{scroll_off}L]");
            let sw = fonts.measure_text(FontFace::MonoBold, &s, 11.0) as i32;
            canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                &s,
                (hx + hw - sw - 8).max(px),
                base_y,
                11.0,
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
    let (rows_count, cols_count, alt_screen, cursor_col, cursor_row, cursor_shape, cursor_visible, row_cells) = {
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
            let selected = selection.is_some_and(|sel| sel.contains_cell(&indexed, cur.point, cur.shape));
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
                for (row_off, row_cells_slice) in
                    row_cells[start_r..=end_r].iter().enumerate()
                {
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

    for (row_idx, cells) in row_cells.iter().enumerate() {
        let py = grid_rect.y as i32 + (row_idx as i32 * metrics.cell_h as i32);
        if py >= (outer.y + outer.h) as i32 {
            continue;
        }

        let (ref row_text, ref col_by_byte) = row_texts[row_idx];
        let spans = &row_highlights[row_idx];

        // Optional search matches on this row
        let search_ranges = search_lower
            .as_deref()
            .map(|needle| find_search_cols(row_text, col_by_byte, needle))
            .unwrap_or_default();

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

            let is_search_hit = search_ranges
                .iter()
                .any(|&(s, e)| col_idx >= s && col_idx < e);

            let mut fg = palette.resolve_vte(cell.fg);
            let mut bg = palette.resolve_vte(cell.bg);
            let mut bold = cell.flags.contains(CellFlags::BOLD);
            let mut underline = cell.flags.contains(CellFlags::UNDERLINE)
                || cell.flags.contains(CellFlags::DOUBLE_UNDERLINE);

            if cell.flags.contains(CellFlags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags.contains(CellFlags::DIM) {
                fg = fg.dim_toward(bg);
            }

            // Apply non-destructive semantic highlight overlay
            if let Some(sp) = hl_span {
                let default_fg = matches!(cell.fg, VteColor::Named(NamedColor::Foreground))
                    && !cell.flags.contains(CellFlags::INVERSE);
                let default_bg = matches!(cell.bg, VteColor::Named(NamedColor::Background))
                    && !cell.flags.contains(CellFlags::INVERSE);
                if default_fg || sp.style.override_ansi_fg {
                    fg = sp.style.fg;
                }
                if default_bg {
                    if let Some(hl_bg) = sp.style.bg {
                        bg = hl_bg;
                    }
                }
                if sp.style.bold {
                    bold = true;
                }
                if sp.style.underline {
                    underline = true;
                }
            }

            if is_search_hit {
                bg = palette.search_bg;
                fg = palette.search_fg;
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
                        canvas.fill_rect(px, py, 2, ch_h, palette.cursor_bg);
                    }
                    CursorShape::Underline => {
                        canvas.fill_rect(px, py + ch_h - 2, cw, 2, palette.cursor_bg);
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

            if underline {
                canvas.fill_rect(px, py + ch_h - 2, cw, 1, fg);
            }
            if cell.flags.contains(CellFlags::STRIKEOUT) {
                canvas.fill_rect(px, py + ch_h / 2, cw, 1, fg);
            }
        }
    }

    // Subtle left focus accent bar on active split pane
    if show_header && is_tab_active_pane {
        canvas.fill_rect(
            outer.x as i32,
            outer.y as i32,
            2,
            outer.h as i32,
            palette.border_active,
        );
    }

    PaneRenderInfo {
        pane_id: pane.id,
        outer,
        grid_rect,
        row_highlights,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_status_hud(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    y: u32,
    width: u32,
    snapshot: &BrokerSnapshot,
    focused_pane: Option<&Pane>,
    panes: &HashMap<u64, Pane>,
) {
    let w = width as i32;
    let h = STATUS_HUD_H as i32;
    let y0 = y as i32;
    canvas.fill_rect(0, y0, w, h, palette.chrome_bg);
    canvas.fill_rect(0, y0, w, 1, palette.border);

    let badge_h = 22;
    let badge_y = y0 + (h - badge_h) / 2 + 1;
    let sz = 11.0f32;

    // Right-side summary first (elapsed timer + palette hint)
    let mut right_x = w - 8;
    let hint = "Ctrl+K palette";
    let hint_w = fonts.measure_text(FontFace::MonoRegular, hint, sz) as i32 + 14;
    right_x -= hint_w;
    canvas.fill_rounded_rect(
        right_x,
        badge_y,
        hint_w,
        badge_h,
        4,
        palette.badge_bg,
        Some(palette.badge_border),
    );
    let asc = fonts.ui_ascent(sz);
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        hint,
        right_x + 7,
        badge_y + (badge_h + asc) / 2 - 1,
        sz,
        palette.fg_dim,
        right_x + hint_w - 4,
    );

    if let Some(elapsed) = snapshot.elapsed_hhmm() {
        let ew = fonts.measure_text(FontFace::MonoBold, &elapsed, sz) as i32 + 16;
        right_x -= ew + 6;
        canvas.draw_token_badge(
            fonts,
            right_x,
            badge_y,
            badge_h,
            &elapsed,
            palette.fg,
            "",
            palette.fg,
            None,
            None,
            palette,
            sz,
            right_x + ew,
        );
    }

    if !snapshot.creds.is_empty() {
        let lbl = format!("{}", snapshot.creds.len());
        let cw = fonts.measure_text(FontFace::MonoBold, "[cred]", sz) as i32
            + fonts.measure_text(FontFace::MonoRegular, &lbl, sz) as i32
            + 19;
        right_x -= cw + 6;
        canvas.draw_token_badge(
            fonts,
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
            right_x + cw,
        );
    }

    if !snapshot.playbooks.is_empty() {
        let lbl = format!("{}", snapshot.playbooks.len());
        let pw = fonts.measure_text(FontFace::MonoBold, "[pb]", sz) as i32
            + fonts.measure_text(FontFace::MonoRegular, &lbl, sz) as i32
            + 19;
        right_x -= pw + 6;
        canvas.draw_token_badge(
            fonts,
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
            right_x + pw,
        );
    }

    let left_max = (right_x - 8).max(200);
    let mut x = 8;

    // 1. Box badge
    if let Some(b) = &snapshot.active_box {
        let lbl = format!("{} ({})", b.name, b.platform);
        let bw = canvas.draw_token_badge(
            fonts,
            x,
            badge_y,
            badge_h,
            "[box]",
            palette.beacon_ink,
            &lbl,
            palette.fg,
            None,
            None,
            palette,
            sz,
            left_max,
        );
        x += bw + 6;
    } else {
        let lbl = if snapshot.broker_available {
            "no open box"
        } else {
            "standalone"
        };
        let bw = canvas.draw_token_badge(
            fonts,
            x,
            badge_y,
            badge_h,
            "[box]",
            palette.fg_dim,
            lbl,
            palette.fg_dim,
            None,
            None,
            palette,
            sz,
            left_max,
        );
        x += bw + 6;
    }

    // 2. Active target badge (pane override > box last_target)
    let active_target = focused_pane
        .and_then(|p| p.target_tag.as_deref())
        .and_then(|name| snapshot.target_by_name(name))
        .or_else(|| snapshot.current_target());
    if let Some(tgt) = active_target {
        let lbl = match tgt.primary_address() {
            Some(addr) => format!("{}  {}", tgt.name, addr),
            None => tgt.name.clone(),
        };
        let tw = canvas.draw_token_badge(
            fonts,
            x,
            badge_y,
            badge_h,
            "[tgt]",
            palette.steel_ink,
            &lbl,
            palette.fg,
            None,
            None,
            palette,
            sz,
            left_max,
        );
        x += tw + 6;
    }

    // 3. VPN status badge
    let (vpn_tag, vpn_tag_col, vpn_lbl, vpn_lbl_col) = if let Some(ip) = &snapshot.vpn.address {
        ("[vpn]", palette.ok_ink, ip.as_str(), palette.fg)
    } else if snapshot.vpn.running {
        ("[vpn]", palette.warn_ink, "connecting", palette.warn_ink)
    } else {
        ("[!]", palette.warn_ink, "no vpn", palette.fg_dim)
    };
    let vw = canvas.draw_token_badge(
        fonts,
        x,
        badge_y,
        badge_h,
        vpn_tag,
        vpn_tag_col,
        vpn_lbl,
        vpn_lbl_col,
        None,
        None,
        palette,
        sz,
        left_max,
    );
    x += vw + 6;

    // 4. Running scans badge
    if !snapshot.scans.is_empty() {
        let lbl = if snapshot.scans.len() == 1 {
            format!("{} {}", snapshot.scans[0].target, snapshot.scans[0].plan)
        } else {
            format!("{} active", snapshot.scans.len())
        };
        let sw = canvas.draw_token_badge(
            fonts,
            x,
            badge_y,
            badge_h,
            "[scan]",
            palette.warn_ink,
            &lbl,
            palette.fg,
            None,
            None,
            palette,
            sz,
            left_max,
        );
        x += sw + 6;
    }

    // 5. HTTP serve badge
    if let Some(srv) = &snapshot.serve {
        let lbl = format!(":{} ({})", srv.port, srv.offered.len());
        let sw = canvas.draw_token_badge(
            fonts,
            x,
            badge_y,
            badge_h,
            "[srv]",
            palette.steel_ink,
            &lbl,
            palette.fg,
            None,
            None,
            palette,
            sz,
            left_max,
        );
        x += sw + 6;
    }

    // 6. Recording count badge (local panes + external `record` markers)
    let local_recs = panes.values().filter(|p| p.recorder.is_recording()).count();
    let total_recs = local_recs.max(snapshot.recordings.len());
    if total_recs > 0 {
        let lbl = if let Some((tgt, secs)) = focused_pane.and_then(|p| p.recorder.status()) {
            format!("{total_recs} · {tgt} {}", format_duration(secs))
        } else {
            format!("{total_recs} active")
        };
        let rw = canvas.draw_token_badge(
            fonts,
            x,
            badge_y,
            badge_h,
            "[rec]",
            palette.fault_ink,
            &lbl,
            palette.fg,
            Some(palette.hl_fault_bg),
            Some(palette.fault_ink),
            palette,
            sz,
            left_max,
        );
        x += rw + 6;
    }

    // 7. Co-evolved IPC connected badge
    if snapshot.ipc_connected {
        let _ = canvas.draw_token_badge(
            fonts,
            x,
            badge_y,
            badge_h,
            "[ipc]",
            palette.ok_ink,
            "live",
            palette.fg_dim,
            None,
            None,
            palette,
            sz,
            left_max,
        );
    }
}

fn render_search_bar(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    width: u32,
    y: u32,
    search: &SearchState,
) {
    let bw = 320i32.min(width as i32 - 24);
    let bh = 32;
    let bx = width as i32 - bw - 14;
    let by = y as i32;
    canvas.fill_rounded_rect(
        bx,
        by,
        bw,
        bh,
        4,
        palette.chrome_elevated,
        Some(palette.border_active),
    );
    let asc = fonts.ui_ascent(12.5);
    let base_y = by + (bh + asc) / 2 - 1;
    let end = canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        "[find]",
        bx + 8,
        base_y,
        11.5,
        palette.beacon_ink,
        bx + bw - 8,
    );
    let text = if search.query.is_empty() {
        "type to search viewport..."
    } else {
        search.query.as_str()
    };
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        text,
        end + 8,
        base_y,
        12.0,
        if search.query.is_empty() {
            palette.fg_dim
        } else {
            palette.fg
        },
        bx + bw - 10,
    );
}

fn render_toast(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    width: u32,
    y: u32,
    toast: &Toast,
) {
    let (tag, col) = match toast.kind {
        ToastKind::Ok => ("[ok]", palette.ok_ink),
        ToastKind::Info => ("[i]", palette.steel_ink),
        ToastKind::Warn => ("[!]", palette.warn_ink),
        ToastKind::Fail => ("[x]", palette.fault_ink),
    };
    let sz = 12.0f32;
    let msg_w = fonts.measure_text(FontFace::MonoRegular, &toast.message, sz) as i32;
    let tag_w = fonts.measure_text(FontFace::MonoBold, tag, sz) as i32;
    let bw = (tag_w + msg_w + 26).min(width as i32 - 32);
    let bh = 28;
    let bx = width as i32 - bw - 12;
    let by = y as i32;
    canvas.fill_rounded_rect(bx, by, bw, bh, 4, palette.chrome_elevated, Some(col));
    let base_y = by + (bh + fonts.ui_ascent(sz)) / 2 - 1;
    let nx = canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        tag,
        bx + 9,
        base_y,
        sz,
        col,
        bx + bw - 6,
    );
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        &toast.message,
        nx + 7,
        base_y,
        sz,
        palette.fg,
        bx + bw - 8,
    );
}

fn render_palette_modal(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    width: u32,
    height: u32,
    modal: &CommandPalette,
) {
    // Dim backdrop
    canvas.fill_rect_alpha(0, 0, width as i32, height as i32, Rgb::from_hex(0x000000), 145);

    let mw = (width as i32 - 80).clamp(420, 780);
    let mh = (height as i32 - 120).clamp(260, 520);
    let mx = (width as i32 - mw) / 2;
    let my = ((height as i32 - mh) / 3).max(46);

    canvas.fill_rounded_rect(
        mx,
        my,
        mw,
        mh,
        6,
        palette.chrome_elevated,
        Some(palette.border),
    );
    canvas.draw_horizon_rule(mx + 2, my + 1, mw - 4, 2, palette);

    // Inline placeholder fill mode (when a playbook command still has `<Placeholder>`)
    if let Some(prompt) = &modal.placeholder_prompt {
        let base1 = my + 32;
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            &format!(
                "[fill {}/{}] {}",
                prompt.index + 1,
                prompt.pending.len(),
                prompt.current_placeholder()
            ),
            mx + 16,
            base1,
            13.5,
            palette.beacon_ink,
            mx + mw - 16,
        );
        // Input box
        let iy = my + 48;
        canvas.fill_rounded_rect(
            mx + 16,
            iy,
            mw - 32,
            34,
            4,
            palette.bg,
            Some(palette.border_active),
        );
        let input_txt = format!("{}_", prompt.current_input);
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            &input_txt,
            mx + 26,
            iy + 22,
            13.5,
            palette.fg,
            mx + mw - 24,
        );
        // Live preview
        canvas.draw_text(
            fonts,
            FontFace::UiBold,
            "Preview (Enter to confirm, Esc to cancel):",
            mx + 16,
            iy + 60,
            12.0,
            palette.fg_dim,
            mx + mw - 16,
        );
        let pv = prompt.preview();
        canvas.fill_rounded_rect(
            mx + 16,
            iy + 72,
            mw - 32,
            46,
            4,
            palette.badge_bg,
            Some(palette.badge_border),
        );
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            &pv,
            mx + 24,
            iy + 100,
            12.5,
            palette.ok_ink,
            mx + mw - 24,
        );
        return;
    }

    // Header input row
    let header_h = 44;
    let q_y = my + 10;
    canvas.fill_rounded_rect(
        mx + 12,
        q_y,
        mw - 24,
        34,
        4,
        palette.bg,
        Some(palette.border_active),
    );
    let prefix = if let Some(pb) = &modal.active_playbook {
        format!("[pb:{pb}]")
    } else {
        "[pwn]".to_string()
    };
    let px = canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        &prefix,
        mx + 22,
        q_y + 22,
        12.5,
        palette.beacon_ink,
        mx + mw - 20,
    );
    let display_q = if modal.query.is_empty() {
        "Search @targets  #creds  ?playbooks  /serve  >actions ..."
    } else {
        modal.query.as_str()
    };
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        display_q,
        px + 10,
        q_y + 22,
        13.0,
        if modal.query.is_empty() {
            palette.fg_dim
        } else {
            palette.fg
        },
        mx + mw - 24,
    );

    // Mode hint bar
    let hint_y = my + header_h + 6;
    let hint_str = if modal.active_playbook.is_some() {
        "Enter: insert command (prompts for missing <Placeholders>)   Backspace on empty: back   Esc: close"
    } else {
        "@ targets   # creds (Tab reveals)   ? playbooks   / serve   > actions   Enter: select"
    };
    canvas.draw_text(
        fonts,
        FontFace::MonoRegular,
        hint_str,
        mx + 16,
        hint_y + 13,
        10.5,
        palette.fg_dim,
        mx + mw - 16,
    );

    // Results list
    let list_top = hint_y + 22;
    let preview_h = 46;
    let list_bottom = my + mh - preview_h - 10;
    let row_h = 34;
    let max_rows = ((list_bottom - list_top) / row_h).max(1) as usize;

    if modal.items.is_empty() {
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            "[empty] no matching targets, creds, playbooks, or actions",
            mx + 20,
            list_top + 26,
            12.5,
            palette.fg_dim,
            mx + mw - 20,
        );
    } else {
        for (i, item) in modal
            .items
            .iter()
            .skip(modal.scroll)
            .take(max_rows)
            .enumerate()
        {
            let abs_idx = modal.scroll + i;
            let ry = list_top + (i as i32) * row_h;
            let is_sel = abs_idx == modal.selected;
            if is_sel {
                canvas.fill_rounded_rect(
                    mx + 12,
                    ry,
                    mw - 24,
                    row_h - 2,
                    4,
                    palette.chrome_surface,
                    Some(palette.border_active),
                );
            }

            let badge_col = match item.badge_kind {
                BadgeKind::Target => palette.beacon_ink,
                BadgeKind::Cred => palette.magenta_ink,
                BadgeKind::Playbook => palette.steel_ink,
                BadgeKind::Serve => palette.ok_ink,
                BadgeKind::Action => palette.warn_ink,
            };
            let nx = canvas.draw_text(
                fonts,
                FontFace::MonoBold,
                &item.badge,
                mx + 20,
                ry + 14,
                11.0,
                badge_col,
                mx + mw - 20,
            );
            canvas.draw_text(
                fonts,
                if is_sel {
                    FontFace::UiBold
                } else {
                    FontFace::UiRegular
                },
                &item.title,
                nx + 8,
                ry + 14,
                12.5,
                palette.fg,
                mx + mw - 20,
            );
            canvas.draw_text(
                fonts,
                FontFace::MonoRegular,
                &item.subtitle,
                mx + 20,
                ry + 28,
                10.5,
                palette.fg_dim,
                mx + mw - 20,
            );
        }
    }

    // Bottom preview footer
    let py = my + mh - preview_h - 4;
    canvas.fill_rect(mx + 12, py, mw - 24, 1, palette.border);
    if let Some(sel) = modal.selected_item() {
        canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            "PREVIEW",
            mx + 16,
            py + 16,
            10.0,
            palette.steel_ink,
            mx + mw - 16,
        );
        canvas.draw_text(
            fonts,
            FontFace::MonoRegular,
            &sel.preview,
            mx + 16,
            py + 34,
            11.5,
            palette.fg,
            mx + mw - 16,
        );
    }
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
            .unwrap_or_else(|i| {
                if i == 0 {
                    c0
                } else {
                    col_by_byte[i - 1].1 + 1
                }
            });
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
