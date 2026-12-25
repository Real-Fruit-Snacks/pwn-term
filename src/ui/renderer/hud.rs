//! Status bar: box, target, VPN, recording and scan badges, counts and the palette hint.

use std::collections::HashMap;

use super::text::measure_icon_badge;
use super::{scaled_f32, scaled_i32};
use crate::broker::model::BrokerSnapshot;
use crate::record::format_duration;
use crate::terminal::Pane;
use crate::theme::{Palette, Rgb};
use crate::ui::canvas::Canvas;
use crate::ui::font::FontAtlas;
use crate::ui::icons::IconKind;

/// Sizes every badge of one frame shares.
struct HudLayout {
    badge_y: i32,
    badge_h: i32,
    sz: f32,
    gap: i32,
    logical_w: u32,
    scale: f64,
}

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

#[allow(clippy::too_many_arguments)]
pub(super) fn render_status_hud(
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
    let layout = HudLayout {
        badge_y: y0 + (h - badge_h) / 2,
        badge_h,
        sz: scaled_f32(11.5, scale),
        gap: scaled_i32(6, scale),
        logical_w: (width as f64 / scale.clamp(1.0, 4.0)).round() as u32,
        scale,
    };

    let right_x = render_hud_summary(canvas, fonts, palette, snapshot, w, &layout);

    let start_x = scaled_i32(8, scale);
    let left_max = (right_x - scaled_i32(8, scale)).max(start_x);
    let avail = (left_max - start_x).max(0);

    let mut badges = hud_badges(fonts, palette, snapshot, focused_pane, panes, &layout);
    let hidden_count = fit_hud_badges(fonts, &mut badges, avail, &layout);
    draw_hud_badges(
        canvas,
        fonts,
        palette,
        &badges,
        hidden_count,
        start_x,
        left_max,
        &layout,
    );
}

/// Draw the right side and return where it starts.
///
/// Right-side summary first (elapsed box uptime + counts + palette hint), progressively
/// compacting at narrow widths so left-side mission telemetry never collides or overlaps.
fn render_hud_summary(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    snapshot: &BrokerSnapshot,
    w: i32,
    layout: &HudLayout,
) -> i32 {
    let HudLayout {
        badge_y,
        badge_h,
        sz,
        gap,
        logical_w,
        scale,
    } = *layout;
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
    right_x
}

/// The left-side badges this state calls for, in display order.
fn hud_badges(
    fonts: &mut FontAtlas,
    palette: &Palette,
    snapshot: &BrokerSnapshot,
    focused_pane: Option<&Pane>,
    panes: &HashMap<u64, Pane>,
    layout: &HudLayout,
) -> Vec<HudBadge> {
    let HudLayout { sz, scale, .. } = *layout;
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
    badges
}

/// Fit the badges into `avail` pixels in 3 passes:
///   Pass 1: full labels when everything fits.
///   Pass 2: compact suffixes before dropping ANY badge (preserving `[vpn]` and `[rec]`).
///   Pass 3: drop lowest-priority badges and display a `+{hidden}` overflow pill.
/// Returns how many were dropped.
fn fit_hud_badges(
    fonts: &mut FontAtlas,
    badges: &mut [HudBadge],
    avail: i32,
    layout: &HudLayout,
) -> usize {
    let HudLayout { sz, gap, scale, .. } = *layout;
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
    if total_width(badges) > avail {
        let mut order: Vec<usize> = (0..badges.len()).collect();
        order.sort_by_key(|&i| {
            std::cmp::Reverse((badges[i].priority, badges[i].full_w - badges[i].compact_w))
        });
        for idx in order {
            if total_width(badges) <= avail {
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
        let cur_w = total_width(badges);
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
    hidden_count
}

#[allow(clippy::too_many_arguments)]
fn draw_hud_badges(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    badges: &[HudBadge],
    mut hidden_count: usize,
    start_x: i32,
    left_max: i32,
    layout: &HudLayout,
) {
    let HudLayout {
        badge_y,
        badge_h,
        sz,
        gap,
        scale,
        ..
    } = *layout;
    let mut x = start_x;
    for b in badges {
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
