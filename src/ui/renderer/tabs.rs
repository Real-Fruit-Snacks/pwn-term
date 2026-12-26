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

/// Sizes and places shared by the parts of the bar, in pixels.
struct Bar {
    scale: f64,
    /// Height of the whole bar. Every control can be clicked over this height.
    h: u32,
    /// Window width before scaling. Narrow windows get shorter labels.
    logical_w: u32,
    font_sz: f32,
    small_sz: f32,
    badge_y: i32,
    badge_h: i32,
    gap: i32,
    corner: i32,
    /// Width of the new-tab button.
    plus_w: i32,
}

impl Bar {
    fn new(width: u32, h: u32, scale: f64) -> Self {
        let badge_h = scaled_i32(30, scale);
        Self {
            scale,
            h,
            logical_w: (width as f64 / scale.clamp(1.0, 4.0)).round() as u32,
            font_sz: scaled_f32(13.0, scale),
            small_sz: scaled_f32(12.0, scale),
            badge_y: (h as i32 - badge_h) / 2,
            badge_h,
            gap: scaled_i32(6, scale),
            corner: scaled_i32(4, scale).clamp(4, 8),
            plus_w: scaled_i32(44, scale),
        }
    }

    fn px(&self, px: i32) -> i32 {
        scaled_i32(px, self.scale)
    }

    /// The clickable area of a control `w` wide at `x`.
    fn hit(&self, x: i32, w: i32) -> Rect {
        Rect {
            x: x.max(0) as u32,
            y: 0,
            w: w.max(0) as u32,
            h: self.h,
        }
    }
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
    let bar = Bar::new(canvas.width, tab_bar_h, scale);
    let w = canvas.width as i32;
    canvas.fill_rect(0, 0, w, tab_bar_h as i32, palette.chrome_bg);

    // Reserve the controls first. Compact labels leave room for the active tab
    // and overflow count even at the 480px minimum window width.
    let theme_x = render_theme_button(canvas, fonts, palette, &bar, w - bar.px(8), hit);
    let controls_x = render_highlight_button(
        canvas,
        fonts,
        palette,
        &bar,
        theme_x - bar.px(6),
        hl_enabled,
        hit,
    );
    let tabs_max_x = (controls_x - bar.px(6) - bar.plus_w - bar.gap).max(bar.px(140));

    let mut x = render_brand(canvas, fonts, palette, &bar, tabs_max_x);
    let strip = TabStrip::fit(fonts, &bar, (tabs_max_x - x).max(0), tabs.len(), active_tab);
    let tabs_end_x = x + strip.avail;
    for (idx, tab) in tabs.iter().enumerate().take(strip.end).skip(strip.start) {
        let rem_w = tabs_end_x - x;
        if rem_w < strip.narrowest {
            break;
        }
        let label = TabLabel::new(idx, tab, panes);
        let is_active = idx == active_tab;
        let tab_w = render_tab(
            canvas, fonts, palette, &bar, x, rem_w, &strip, &label, is_active,
        );
        hit.tabs.push((idx, bar.hit(x, tab_w)));
        x += tab_w + bar.gap;
    }

    if strip.hidden > 0 && x + strip.count_w <= controls_x - bar.px(6) - bar.plus_w - bar.gap {
        render_tab_count(canvas, fonts, palette, &bar, x, &strip);
        hit.tab_overflow_btn = Some(bar.hit(x, strip.count_w));
        x += strip.count_w + bar.gap;
    }
    if x + bar.plus_w <= controls_x - bar.px(6) {
        render_new_tab_button(canvas, palette, &bar, x);
        hit.new_tab_btn = Some(bar.hit(x, bar.plus_w));
    }
}

/// Draws the theme switch so that it ends at `right`. Returns where it starts.
fn render_theme_button(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    bar: &Bar,
    right: i32,
    hit: &mut FrameHitMap,
) -> i32 {
    let label = if bar.logical_w >= 720 {
        palette.kind.label()
    } else {
        match palette.kind {
            crate::theme::ThemeKind::CycloramaDawn => "Dawn",
            crate::theme::ThemeKind::CycloramaSteel => "Steel",
            crate::theme::ThemeKind::AlabasterDay => "Day",
        }
    };
    let (icon, icon_color) = if palette.kind.is_dark() {
        (IconKind::Moon, palette.steel_ink)
    } else {
        (IconKind::Sun, palette.beacon_ink)
    };
    let w = measure_icon_badge(fonts, Some(icon), "", label, bar.small_sz, bar.scale);
    let x = right - w;
    canvas.draw_icon_token_badge(
        fonts,
        Some(icon),
        x,
        bar.badge_y,
        bar.badge_h,
        "",
        icon_color,
        label,
        palette.fg_dim,
        None,
        None,
        palette,
        bar.small_sz,
        bar.scale,
        right,
    );
    hit.theme_toggle_btn = Some(bar.hit(x, w));
    x
}

/// Draws the highlight switch so that it ends at `right`. Returns where it starts.
fn render_highlight_button(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    bar: &Bar,
    right: i32,
    enabled: bool,
    hit: &mut FrameHitMap,
) -> i32 {
    let label = match (bar.logical_w >= 760, enabled) {
        (true, true) => "Highlights on",
        (true, false) => "Highlights off",
        (false, true) => "On",
        (false, false) => "Off",
    };
    let (icon, icon_color, text_color) = if enabled {
        (IconKind::Eye, palette.ok_ink, palette.fg)
    } else {
        (IconKind::EyeOff, palette.fg_dim, palette.fg_dim)
    };
    let w = measure_icon_badge(fonts, Some(icon), "", label, bar.small_sz, bar.scale);
    let x = right - w;
    canvas.draw_icon_token_badge(
        fonts,
        Some(icon),
        x,
        bar.badge_y,
        bar.badge_h,
        "",
        icon_color,
        label,
        text_color,
        None,
        None,
        palette,
        bar.small_sz,
        bar.scale,
        right,
    );
    hit.hl_toggle_btn = Some(bar.hit(x, w));
    x
}

/// `[dwg] rfs-06` Product Tile + `Big Shoulders Stencil` `PWN-TERM` header lockup and the line
/// after it. Returns where the first tab starts.
fn render_brand(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    bar: &Bar,
    tabs_max_x: i32,
) -> i32 {
    let h = bar.h as i32;
    let tile_x = bar.px(8);
    let tile_sz = scaled_u32(32, bar.scale);
    let tile_y = (h - tile_sz as i32) / 2;
    icons::draw_product_tile(canvas, tile_x, tile_y, tile_sz, palette.kind.is_dark());
    let tile_end = tile_x + tile_sz as i32;

    let wordmark_end = if bar.logical_w >= 620 {
        let stencil_sz = scaled_f32(20.0, bar.scale);
        let stencil_base = (h + fonts.display_ascent(stencil_sz)) / 2 - bar.px(1);
        canvas.draw_tracked_text(
            fonts,
            FontFace::DisplayStencil,
            "PWN-TERM",
            tile_end + bar.px(8),
            stencil_base,
            stencil_sz,
            0.045,
            palette.fg,
            tabs_max_x,
        )
    } else {
        tile_end
    };
    let div_x = wordmark_end + bar.px(10);
    if div_x < tabs_max_x {
        canvas.fill_rect(
            div_x,
            bar.px(8),
            bar.px(1).max(1),
            h - bar.px(16),
            palette.border,
        );
    }
    div_x + bar.px(10)
}

/// The tabs that are shown, chosen so the active tab AND the clickable `n/total` overflow
/// indicator BOTH fit cleanly even at the 480px minimum window width.
struct TabStrip {
    start: usize,
    end: usize,
    hidden: usize,
    /// Room for the tabs, without the overflow indicator.
    avail: i32,
    /// Widths of a tab: the least worth drawing, the usual least, and the most.
    narrowest: i32,
    min_tab_w: i32,
    max_tab_w: i32,
    count: String,
    count_text_w: i32,
    count_w: i32,
}

impl TabStrip {
    fn fit(fonts: &mut FontAtlas, bar: &Bar, avail: i32, total: usize, active_tab: usize) -> Self {
        let min_tab_w = bar.px(110);
        let narrowest = bar.px(48);
        let active = active_tab.min(total.saturating_sub(1));
        let count = format!("{}/{}", active + 1, total.max(1));
        let count_text_w = fonts.measure_text(FontFace::MonoBold, &count, bar.small_sz) as i32;
        let count_w = (count_text_w + bar.px(14)).max(bar.plus_w);

        let min_all = (total as i32) * min_tab_w + (total.saturating_sub(1) as i32) * bar.gap;
        let (start, end, avail) = if min_all <= avail {
            (0, total, avail)
        } else {
            // Reserve the full hit area for the active/total counter.
            let inner = (avail - count_w - bar.gap).max(narrowest.min(avail));
            let slots = (((inner + bar.gap) / (min_tab_w + bar.gap)).max(1) as usize).min(total);
            let start = active.saturating_sub(slots / 2).min(total - slots);
            (start, start + slots, inner)
        };

        let shown = (end - start) as i32;
        let cap = bar.px(220);
        let max_tab_w = if shown == 0 {
            cap
        } else {
            ((avail - bar.gap * (shown - 1)) / shown).clamp(narrowest.min(avail), cap)
        };
        Self {
            start,
            end,
            hidden: total - (end - start),
            avail,
            narrowest,
            min_tab_w: min_tab_w.min(max_tab_w),
            max_tab_w,
            count,
            count_text_w,
            count_w,
        }
    }
}

struct TabLabel {
    number: String,
    title: String,
    recording: bool,
}

impl TabLabel {
    fn new(idx: usize, tab: &Tab, panes: &HashMap<u64, Pane>) -> Self {
        let mut pane_ids = Vec::new();
        tab.root.pane_ids(&mut pane_ids);
        let title = tab
            .custom_title
            .clone()
            .or_else(|| panes.get(&tab.focused).map(tab_title))
            .unwrap_or_else(|| format!("tab {}", idx + 1));
        Self {
            number: format!("{}", idx + 1),
            title: if pane_ids.len() > 1 {
                format!("{} ({})", title, pane_ids.len())
            } else {
                title
            },
            recording: pane_ids
                .iter()
                .any(|pid| panes.get(pid).is_some_and(|p| p.recorder.is_recording())),
        }
    }
}

/// Draws one tab at `x`, at most `room` wide. Returns its width.
#[allow(clippy::too_many_arguments)]
fn render_tab(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    bar: &Bar,
    x: i32,
    room: i32,
    strip: &TabStrip,
    label: &TabLabel,
    is_active: bool,
) -> i32 {
    let rec_extra = if label.recording { bar.px(46) } else { 0 };
    let desired_w = fonts.measure_text(FontFace::UiBold, &label.title, bar.font_sz) as i32
        + bar.px(42)
        + rec_extra;
    let tab_w = desired_w.clamp(strip.min_tab_w, strip.max_tab_w).min(room);

    let (bg, border, number_color, title_face, title_color) = if is_active {
        (
            palette.chrome_elevated,
            palette.control_border,
            palette.beacon_ink,
            FontFace::UiBold,
            palette.fg,
        )
    } else {
        (
            palette.chrome_surface,
            palette.chrome_bg,
            palette.fg_dim,
            FontFace::UiRegular,
            palette.fg_dim,
        )
    };
    let (tab_top, tab_h) = (bar.badge_y, bar.badge_h);
    canvas.fill_rounded_rect(x, tab_top, tab_w, tab_h, bar.corner, bg, Some(border));
    if is_active {
        let ul_h = bar.px(2).max(2);
        let ul_inset = bar.px(2);
        canvas.fill_rect(
            x + ul_inset,
            tab_top + tab_h - ul_h,
            (tab_w - ul_inset * 2).max(1),
            ul_h,
            palette.border_active,
        );
    }

    let base_y = tab_top + (tab_h + fonts.ui_ascent(bar.font_sz)) / 2 - 1;
    let max_x = x + tab_w - bar.px(6);
    let num_end = canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        &label.number,
        x + bar.px(8),
        base_y,
        bar.small_sz,
        number_color,
        max_x,
    );
    let mut text_x = num_end + bar.px(6);
    if label.recording && text_x + bar.px(40) < x + tab_w {
        let ico = scaled_u32(12, bar.scale);
        let ico_y = tab_top + (tab_h - ico as i32) / 2;
        canvas.draw_icon(
            IconKind::Video,
            text_x,
            ico_y,
            ico,
            palette.fault_ink,
            max_x,
        );
        text_x += ico as i32 + bar.px(4);
        let rec_end = canvas.draw_text(
            fonts,
            FontFace::MonoBold,
            "rec",
            text_x,
            base_y,
            scaled_f32(10.5, bar.scale),
            palette.fault_ink,
            max_x,
        );
        text_x = rec_end + bar.px(6);
    }
    let title_max_x = x + tab_w - bar.px(8);
    let title_shown = truncate_with_ellipsis(
        fonts,
        title_face,
        &label.title,
        bar.font_sz,
        (title_max_x - text_x).max(0),
    );
    canvas.draw_text(
        fonts,
        title_face,
        &title_shown,
        text_x,
        base_y,
        bar.font_sz,
        title_color,
        title_max_x,
    );
    tab_w
}

/// Centers a short count in the same bezel as the new-tab control.
fn render_tab_count(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    bar: &Bar,
    x: i32,
    strip: &TabStrip,
) {
    canvas.fill_rounded_rect(
        x,
        bar.badge_y,
        strip.count_w,
        bar.badge_h,
        bar.corner,
        palette.badge_bg,
        Some(palette.badge_border),
    );
    let baseline = bar.badge_y + (bar.badge_h + fonts.mono_ascent(bar.small_sz)) / 2 - 1;
    canvas.draw_text(
        fonts,
        FontFace::MonoBold,
        &strip.count,
        x + (strip.count_w - strip.count_text_w) / 2,
        baseline,
        bar.small_sz,
        palette.steel_ink,
        x + strip.count_w,
    );
}

/// New tab `+` button (canonical Precision Silkscreen `plus` icon, full-bar hit height)
fn render_new_tab_button(canvas: &mut Canvas<'_>, palette: &Palette, bar: &Bar, x: i32) {
    canvas.fill_rounded_rect(
        x,
        bar.badge_y,
        bar.plus_w,
        bar.badge_h,
        bar.corner,
        palette.badge_bg,
        Some(palette.badge_border),
    );
    let ico = scaled_u32(16, bar.scale);
    canvas.draw_icon(
        IconKind::Plus,
        x + (bar.plus_w - ico as i32) / 2,
        bar.badge_y + (bar.badge_h - ico as i32) / 2,
        ico,
        palette.steel_ink,
        x + bar.plus_w - 2,
    );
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
