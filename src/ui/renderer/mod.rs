//! Full-frame Cyclorama Dawn terminal & HUD renderer.

mod hud;
mod modal;
mod pane;
mod preedit;
mod search;
mod tabs;
mod text;
mod toast;

use std::collections::HashMap;

use crate::broker::model::BrokerSnapshot;
use crate::highlight::{HighlightSpan, SemanticHighlighter};
use crate::terminal::layout::{Rect, Tab};
use crate::terminal::Pane;
use crate::theme::Palette;
use crate::ui::canvas::Canvas;
use crate::ui::font::{CellMetrics, FontAtlas};
use crate::ui::palette::CommandPalette;

pub use preedit::render_preedit;

use hud::render_status_hud;
use modal::render_palette_modal;
use pane::render_pane;
use search::render_search_bar;
use tabs::render_tab_bar;
use toast::render_toast;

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
    /// The input that takes typed text: the palette, the search bar or the focused pane.
    pub text_cursor: Option<TextCursor>,
}

/// Where typed text appears.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextCursor {
    pub rect: Rect,
    pub font_px: f32,
}

#[derive(Debug, Clone)]
pub struct PaneRenderInfo {
    pub pane_id: u64,
    pub outer: Rect,
    pub grid_rect: Rect,
    /// Per visible viewport row semantic highlight spans (for Ctrl+Click copy).
    pub row_highlights: Vec<Vec<HighlightSpan>>,
    pub text_cursor: TextCursor,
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
                    hit.text_cursor = Some(info.text_cursor);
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
        let text_cursor = render_search_bar(
            &mut canvas,
            fonts,
            palette,
            metrics,
            anchor,
            search,
            active_search_matches,
            scale,
        );
        hit.text_cursor = text_cursor.or(hit.text_cursor);
    }

    // 5. Quick-Insert Command Palette Modal (Ctrl+K / Ctrl+Shift+P)
    if palette_modal.open {
        let (visible_rows, text_cursor) = render_palette_modal(
            &mut canvas,
            fonts,
            palette,
            width,
            height,
            palette_modal,
            scale,
        );
        hit.palette_visible_rows = visible_rows;
        hit.text_cursor = Some(text_cursor);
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
