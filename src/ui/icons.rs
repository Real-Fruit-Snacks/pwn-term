//! Canonical RFS Precision Silkscreen vector icons (`24×24u`, `1.75px` `square`/`miter`)
//! and the embedded `[dwg] rfs-06` bespoke Product Icon tile (`assets/icon-64.png`).
//!
//! All icon coordinates match `Real-Fruit-Snacks/rfs-brand/brand/icons/*.svg` verbatim and
//! rasterize with 4×4 supersampled anti-aliasing into a bounded per-size alpha cache.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::theme::Rgb;
use crate::ui::canvas::Canvas;

const PRODUCT_TILE_SIZE: u32 = 64;
static PRODUCT_TILE_RGBA: &[u8] = include_bytes!("../../assets/icon-64.rgba");
static PRODUCT_TILE_LIGHT_RGBA: &[u8] = include_bytes!("../../assets/icon-light-64.rgba");
type IconCacheMap = HashMap<(IconKind, u32), Arc<[u8]>>;
static ICON_CACHE: OnceLock<Mutex<IconCacheMap>> = OnceLock::new();

const MAX_CACHED_ICONS: usize = 512;
const STROKE_W: f32 = 1.75;
const HALF_W: f32 = STROKE_W * 0.5;

/// Subset of the canonical 60 RFS Precision Silkscreen icons used across `pwn-term`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconKind {
    Plus,
    Sun,
    Moon,
    Eye,
    EyeOff,
    Search,
    Package,
    Capture,
    Wifi,
    Sliders,
    Server,
    Video,
    Book,
    Key,
    Clock,
    Terminal,
    Link,
    CheckCircle,
    Info,
    AlertTriangle,
    XCircle,
}

impl IconKind {
    pub const ALL: &'static [IconKind] = &[
        Self::Plus,
        Self::Sun,
        Self::Moon,
        Self::Eye,
        Self::EyeOff,
        Self::Search,
        Self::Package,
        Self::Capture,
        Self::Wifi,
        Self::Sliders,
        Self::Server,
        Self::Video,
        Self::Book,
        Self::Key,
        Self::Clock,
        Self::Terminal,
        Self::Link,
        Self::CheckCircle,
        Self::Info,
        Self::AlertTriangle,
        Self::XCircle,
    ];
}

enum Prim<'a> {
    /// Open or closed polyline stroked with `1.75u` square caps / miter joins.
    Poly(&'a [(f32, f32)], bool),
    /// Single line segment stroked with `1.75u` square caps.
    Line(f32, f32, f32, f32),
    /// Filled axis-aligned rectangle (`stroke="none"`).
    FillRect(f32, f32, f32, f32),
    /// Circle stroked with `1.75u` width.
    Circle(f32, f32, f32),
    /// Circular arc from `start_deg` sweeping `sweep_deg` (clockwise in screen Y-down space).
    Arc(f32, f32, f32, f32, f32),
    /// Quadratic Bezier curve stroked with `1.75u` width.
    Quad(f32, f32, f32, f32, f32, f32),
    /// Closed two-arc Moon crescent contour matching `moon.svg` with mitered tips (zero protruding caps).
    MoonCrescent,
}

/// Raw 64×64 RGBA bytes of the dark `[dwg] rfs-06` Product Icon (shared by header lockup and OS window icon).
pub fn product_tile_rgba() -> (u32, u32, &'static [u8]) {
    (PRODUCT_TILE_SIZE, PRODUCT_TILE_SIZE, PRODUCT_TILE_RGBA)
}

/// Blit the embedded `[dwg] rfs-06` `pwn-term` Product Icon tile (dark chassis for LX 263,
/// light chassis for LX 512 Day) at `(x, y)` scaled cleanly to `size_px × size_px`.
pub fn draw_product_tile(canvas: &mut Canvas<'_>, x: i32, y: i32, size_px: u32, is_dark: bool) {
    if size_px == 0 {
        return;
    }
    let (sw, sh, src) = if is_dark {
        (PRODUCT_TILE_SIZE, PRODUCT_TILE_SIZE, PRODUCT_TILE_RGBA)
    } else {
        (
            PRODUCT_TILE_SIZE,
            PRODUCT_TILE_SIZE,
            PRODUCT_TILE_LIGHT_RGBA,
        )
    };
    let sw_f = sw as f32;
    let sh_f = sh as f32;
    let dst_f = size_px as f32;
    for dy in 0..size_px {
        let sy0 = (dy as f32 * sh_f / dst_f).floor() as u32;
        let sy1 = (((dy + 1) as f32 * sh_f / dst_f).ceil() as u32)
            .min(sh)
            .max(sy0 + 1);
        for dx in 0..size_px {
            let sx0 = (dx as f32 * sw_f / dst_f).floor() as u32;
            let sx1 = (((dx + 1) as f32 * sw_f / dst_f).ceil() as u32)
                .min(sw)
                .max(sx0 + 1);
            let mut r_acc = 0u32;
            let mut g_acc = 0u32;
            let mut b_acc = 0u32;
            let mut a_acc = 0u32;
            let mut n = 0u32;
            for sy in sy0..sy1 {
                let row = (sy * sw) as usize;
                for sx in sx0..sx1 {
                    let i = (row + sx as usize) * 4;
                    let a = src[i + 3] as u32;
                    r_acc += src[i] as u32 * a;
                    g_acc += src[i + 1] as u32 * a;
                    b_acc += src[i + 2] as u32 * a;
                    a_acc += a;
                    n += 1;
                }
            }
            if a_acc == 0 || n == 0 {
                continue;
            }
            let alpha = ((a_acc + n / 2) / n).min(255) as u8;
            let fg = Rgb::new(
                ((r_acc + a_acc / 2) / a_acc).min(255) as u8,
                ((g_acc + a_acc / 2) / a_acc).min(255) as u8,
                ((b_acc + a_acc / 2) / a_acc).min(255) as u8,
            );
            canvas.blend_pixel(x + dx as i32, y + dy as i32, fg, alpha);
        }
    }
}

/// Rasterize (or retrieve from cache) a `size_px × size_px` alpha coverage mask for `kind`.
pub fn rasterize_icon(kind: IconKind, size_px: u32) -> Arc<[u8]> {
    let size = size_px.clamp(8, 64);
    let cache = ICON_CACHE.get_or_init(|| Mutex::new(HashMap::with_capacity(64)));
    {
        let guard = cache.lock().unwrap();
        if let Some(hit) = guard.get(&(kind, size)) {
            return Arc::clone(hit);
        }
    }

    let prims = icon_primitives(kind);
    let mut mask = vec![0u8; (size * size) as usize];
    let scale = 24.0 / size as f32;
    // Keep exact canonical 1.75u Silkscreen stroke width across all sizes so internal negative
    // space (`Eye`, `Key`, `Server`, `Search`, `Package`) stays sharp at 1x DPI.
    let half_w = HALF_W;

    for py in 0..size {
        for px in 0..size {
            let mut hits = 0u32;
            for sy in 0..4 {
                let uy = (py as f32 + (sy as f32 + 0.5) * 0.25) * scale;
                for sx in 0..4 {
                    let ux = (px as f32 + (sx as f32 + 0.5) * 0.25) * scale;
                    if sample_prims(&prims, ux, uy, half_w) {
                        hits += 1;
                    }
                }
            }
            if hits > 0 {
                mask[(py * size + px) as usize] = ((hits * 255 + 8) / 16).min(255) as u8;
            }
        }
    }

    let arc: Arc<[u8]> = Arc::from(mask);
    let mut guard = cache.lock().unwrap();
    if guard.len() >= MAX_CACHED_ICONS {
        guard.clear();
    }
    guard.insert((kind, size), Arc::clone(&arc));
    arc
}

fn sample_prims(prims: &[Prim<'_>], x: f32, y: f32, half_w: f32) -> bool {
    for p in prims {
        match *p {
            Prim::Line(x1, y1, x2, y2) => {
                if hit_square_segment(x, y, x1, y1, x2, y2, half_w, true, true) {
                    return true;
                }
            }
            Prim::Poly(pts, closed) => {
                if hit_polyline(x, y, pts, closed, half_w) {
                    return true;
                }
            }
            Prim::FillRect(rx, ry, rw, rh) => {
                if x >= rx && x <= rx + rw && y >= ry && y <= ry + rh {
                    return true;
                }
            }
            Prim::Circle(cx, cy, r) => {
                let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                if (d - r).abs() <= half_w {
                    return true;
                }
            }
            Prim::Arc(cx, cy, r, start_deg, sweep_deg) => {
                if hit_arc(x, y, cx, cy, r, start_deg, sweep_deg, half_w) {
                    return true;
                }
            }
            Prim::Quad(x0, y0, cx, cy, x1, y1) => {
                const STEPS: usize = 14;
                let mut pts = [(0.0f32, 0.0f32); STEPS + 1];
                for (i, slot) in pts.iter_mut().enumerate() {
                    let t = i as f32 / STEPS as f32;
                    let inv = 1.0 - t;
                    *slot = (
                        inv * inv * x0 + 2.0 * inv * t * cx + t * t * x1,
                        inv * inv * y0 + 2.0 * inv * t * cy + t * t * y1,
                    );
                }
                if hit_polyline(x, y, &pts, false, half_w) {
                    return true;
                }
            }
            Prim::MoonCrescent => {
                // Closed two-arc contour matching `M20.25 14A8 8 0 0 1 10 3.75 8.5 8.5 0 1 0 20.25 14Z`
                // sampled into a single closed mitered polyline with sharp crescent tips.
                const OUTER_N: usize = 20;
                const INNER_N: usize = 14;
                let mut pts = [(0.0f32, 0.0f32); OUTER_N + INNER_N];
                let a_start = (14.0f32 - 12.0).atan2(20.25 - 12.0); // ~+13.6 deg
                let a_end = (3.75f32 - 12.0).atan2(10.0 - 12.0) + std::f32::consts::TAU; // ~+256.4 deg
                for (i, slot) in pts.iter_mut().take(OUTER_N).enumerate() {
                    let t = i as f32 / OUTER_N as f32;
                    let ang = a_start + (a_end - a_start) * t;
                    *slot = (12.0 + 8.5 * ang.cos(), 12.0 + 8.5 * ang.sin());
                }
                let b_start = (3.75f32 - 6.5).atan2(10.0 - 17.5) + std::f32::consts::TAU; // ~+200.1 deg
                let b_end = (14.0f32 - 6.5).atan2(20.25 - 17.5); // ~+69.8 deg
                for i in 0..INNER_N {
                    let t = i as f32 / INNER_N as f32;
                    let ang = b_start + (b_end - b_start) * t;
                    pts[OUTER_N + i] = (17.5 + 8.0 * ang.cos(), 6.5 + 8.0 * ang.sin());
                }
                if hit_polyline(x, y, &pts, true, half_w) {
                    return true;
                }
            }
        }
    }
    false
}

/// Square-cap stroked segment test (oriented rectangle extended by `half_w` on enabled ends).
#[allow(clippy::too_many_arguments)]
fn hit_square_segment(
    px: f32,
    py: f32,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    half_w: f32,
    cap_start: bool,
    cap_end: bool,
) -> bool {
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-4 {
        return (px - x1).abs() <= half_w && (py - y1).abs() <= half_w;
    }
    let tx = dx / len;
    let ty = dy / len;
    let rx = px - x1;
    let ry = py - y1;
    let along = rx * tx + ry * ty;
    let perp = (rx * -ty + ry * tx).abs();
    let min_along = if cap_start { -half_w } else { 0.0 };
    let max_along = if cap_end { len + half_w } else { len };
    along >= min_along && along <= max_along && perp <= half_w
}

fn hit_polyline(px: f32, py: f32, pts: &[(f32, f32)], closed: bool, half_w: f32) -> bool {
    let n = pts.len();
    if n < 2 {
        return false;
    }
    let seg_count = if closed { n } else { n - 1 };
    for i in 0..seg_count {
        let a = pts[i];
        let b = pts[(i + 1) % n];
        let cap_s = !closed && i == 0;
        let cap_e = !closed && i == seg_count - 1;
        if hit_square_segment(px, py, a.0, a.1, b.0, b.1, half_w, cap_s, cap_e) {
            return true;
        }
    }
    // Miter joins at interior (or all closed) vertices
    let join_start = if closed { 0 } else { 1 };
    let join_end = if closed { n } else { n - 1 };
    for i in join_start..join_end {
        let prev = pts[(i + n - 1) % n];
        let cur = pts[i];
        let next = pts[(i + 1) % n];
        if hit_miter_join(px, py, prev, cur, next, half_w) {
            return true;
        }
    }
    false
}

fn hit_miter_join(
    px: f32,
    py: f32,
    prev: (f32, f32),
    cur: (f32, f32),
    next: (f32, f32),
    half_w: f32,
) -> bool {
    let dx = px - cur.0;
    let dy = py - cur.1;
    // Fast bounding reject (SVG default miter limit = 4)
    if dx * dx + dy * dy > (half_w * 2.5).powi(2) {
        return false;
    }
    let v1x = prev.0 - cur.0;
    let v1y = prev.1 - cur.1;
    let l1 = (v1x * v1x + v1y * v1y).sqrt();
    let v2x = next.0 - cur.0;
    let v2y = next.1 - cur.1;
    let l2 = (v2x * v2x + v2y * v2y).sqrt();
    if l1 < 1e-4 || l2 < 1e-4 {
        return dx * dx + dy * dy <= half_w * half_w;
    }
    let u1x = v1x / l1;
    let u1y = v1y / l1;
    let u2x = v2x / l2;
    let u2y = v2y / l2;
    // Point lies inside the intersection of the two segment half-strips around `cur`
    let p1 = (dx * -u1y + dy * u1x).abs();
    let p2 = (dx * -u2y + dy * u2x).abs();
    if p1 <= half_w && p2 <= half_w {
        let a1 = dx * u1x + dy * u1y;
        let a2 = dx * u2x + dy * u2y;
        if a1 <= half_w && a2 <= half_w {
            return true;
        }
    }
    dx * dx + dy * dy <= half_w * half_w
}

#[allow(clippy::too_many_arguments)]
fn hit_arc(
    px: f32,
    py: f32,
    cx: f32,
    cy: f32,
    r: f32,
    start_deg: f32,
    sweep_deg: f32,
    half_w: f32,
) -> bool {
    let dx = px - cx;
    let dy = py - cy;
    let dist = (dx * dx + dy * dy).sqrt();
    if (dist - r).abs() > half_w * 1.45 {
        return false;
    }
    let mut ang = dy.atan2(dx).to_degrees();
    if ang < 0.0 {
        ang += 360.0;
    }
    let start = start_deg.rem_euclid(360.0);
    let rel = (ang - start).rem_euclid(360.0);
    if (dist - r).abs() <= half_w && rel <= sweep_deg {
        return true;
    }
    // Square endcaps along arc tangents
    let end_rad = (start + sweep_deg).to_radians();
    let start_rad = start.to_radians();
    for &(rad, dir) in &[(start_rad, -1.0f32), (end_rad, 1.0f32)] {
        let ex = cx + r * rad.cos();
        let ey = cy + r * rad.sin();
        let tx = -rad.sin() * dir;
        let ty = rad.cos() * dir;
        let rx = px - ex;
        let ry = py - ey;
        let along = rx * tx + ry * ty;
        let perp = (rx * -ty + ry * tx).abs();
        if along >= 0.0 && along <= half_w && perp <= half_w {
            return true;
        }
    }
    false
}

/// Exact canonical 24×24u Silkscreen coordinates copied from `rfs-brand/brand/icons/*.svg`.
fn icon_primitives(kind: IconKind) -> Vec<Prim<'static>> {
    match kind {
        IconKind::Plus => vec![
            Prim::Line(4.0, 12.0, 20.0, 12.0),
            Prim::Line(12.0, 4.0, 12.0, 20.0),
        ],
        IconKind::Sun => vec![
            Prim::Circle(12.0, 12.0, 4.0),
            Prim::Line(12.0, 3.0, 12.0, 5.0),
            Prim::Line(12.0, 19.0, 12.0, 21.0),
            Prim::Line(3.0, 12.0, 5.0, 12.0),
            Prim::Line(19.0, 12.0, 21.0, 12.0),
            Prim::Line(5.75, 5.75, 7.0, 7.0),
            Prim::Line(17.0, 17.0, 18.25, 18.25),
            Prim::Line(18.25, 5.75, 17.0, 7.0),
            Prim::Line(7.0, 17.0, 5.75, 18.25),
        ],
        // `M20.25 14A8 8 0 0 1 10 3.75 8.5 8.5 0 1 0 20.25 14Z`
        IconKind::Moon => vec![Prim::MoonCrescent],
        IconKind::Eye => vec![
            Prim::Poly(
                &[
                    (3.25, 12.0),
                    (7.0, 7.5),
                    (10.0, 6.25),
                    (14.0, 6.25),
                    (17.0, 7.5),
                    (20.75, 12.0),
                    (17.0, 16.5),
                    (14.0, 17.75),
                    (10.0, 17.75),
                    (7.0, 16.5),
                ],
                true,
            ),
            Prim::Circle(12.0, 12.0, 2.75),
        ],
        IconKind::EyeOff => vec![
            Prim::Poly(
                &[
                    (10.75, 6.25),
                    (14.0, 6.25),
                    (17.0, 7.5),
                    (20.75, 12.0),
                    (18.75, 14.5),
                ],
                false,
            ),
            Prim::Poly(
                &[
                    (13.25, 17.75),
                    (10.0, 17.75),
                    (7.0, 16.5),
                    (3.25, 12.0),
                    (5.25, 9.5),
                ],
                false,
            ),
            Prim::Line(4.0, 4.0, 20.0, 20.0),
        ],
        IconKind::Search => vec![
            Prim::Circle(10.0, 10.0, 6.75),
            Prim::Line(15.0, 15.0, 20.0, 20.0),
            Prim::Arc(10.0, 10.0, 2.75, 180.0, 90.0),
        ],
        IconKind::Package => vec![
            Prim::Poly(
                &[
                    (12.0, 3.25),
                    (20.5, 7.75),
                    (20.5, 16.25),
                    (12.0, 20.75),
                    (3.5, 16.25),
                    (3.5, 7.75),
                ],
                true,
            ),
            Prim::Poly(&[(4.25, 8.1), (12.0, 12.25), (19.75, 8.1)], false),
            Prim::Line(12.0, 12.5, 12.0, 20.0),
            Prim::Poly(&[(8.25, 5.75), (16.25, 10.0), (16.25, 13.0)], false),
        ],
        IconKind::Capture => vec![
            Prim::Poly(&[(3.5, 8.5), (3.5, 3.5), (8.5, 3.5)], false),
            Prim::Poly(&[(15.5, 20.5), (20.5, 20.5), (20.5, 15.5)], false),
            Prim::Poly(&[(15.5, 3.5), (20.5, 3.5), (20.5, 8.5)], false),
            Prim::Poly(&[(8.5, 20.5), (3.5, 20.5), (3.5, 15.5)], false),
            Prim::Circle(12.0, 12.0, 3.75),
        ],
        IconKind::Wifi => vec![
            Prim::Quad(3.5, 8.75, 12.0, 1.5, 20.5, 8.75),
            Prim::Quad(6.5, 12.25, 12.0, 7.5, 17.5, 12.25),
            Prim::Quad(9.5, 15.75, 12.0, 13.5, 14.5, 15.75),
            Prim::FillRect(10.75, 18.0, 2.5, 2.5),
        ],
        IconKind::Sliders => vec![
            Prim::Line(5.0, 3.5, 5.0, 20.5),
            Prim::Line(12.0, 3.5, 12.0, 20.5),
            Prim::Line(19.0, 3.5, 19.0, 20.5),
            Prim::FillRect(2.5, 6.0, 5.0, 3.5),
            Prim::FillRect(9.5, 13.5, 5.0, 3.5),
            Prim::FillRect(16.5, 9.0, 5.0, 3.5),
        ],
        IconKind::Server => vec![
            Prim::Poly(
                &[
                    (3.25, 3.75),
                    (18.75, 3.75),
                    (20.75, 5.75),
                    (20.75, 10.0),
                    (3.25, 10.0),
                ],
                true,
            ),
            Prim::Poly(
                &[
                    (3.25, 14.0),
                    (20.75, 14.0),
                    (20.75, 20.25),
                    (5.25, 20.25),
                    (3.25, 18.25),
                ],
                true,
            ),
            Prim::FillRect(6.0, 5.75, 2.25, 2.25),
            Prim::FillRect(6.0, 16.0, 2.25, 2.25),
            Prim::Line(12.0, 7.0, 17.0, 7.0),
            Prim::Line(12.0, 17.0, 17.0, 17.0),
        ],
        IconKind::Video => vec![
            Prim::Poly(
                &[
                    (3.25, 5.5),
                    (13.0, 5.5),
                    (15.5, 8.0),
                    (15.5, 18.5),
                    (5.75, 18.5),
                    (3.25, 16.0),
                ],
                true,
            ),
            Prim::Poly(
                &[(16.0, 10.5), (20.75, 7.75), (20.75, 16.25), (16.0, 13.5)],
                false,
            ),
            Prim::FillRect(6.5, 8.75, 2.5, 2.5),
        ],
        IconKind::Book => vec![
            Prim::Poly(
                &[
                    (12.0, 20.0),
                    (9.0, 18.0),
                    (3.0, 18.0),
                    (3.0, 4.5),
                    (9.0, 4.5),
                    (12.0, 6.5),
                ],
                true,
            ),
            Prim::Poly(
                &[
                    (12.0, 20.0),
                    (15.0, 18.0),
                    (21.0, 18.0),
                    (21.0, 4.5),
                    (15.0, 4.5),
                    (12.0, 6.5),
                ],
                true,
            ),
            Prim::Line(17.0, 5.0, 17.0, 10.0),
        ],
        IconKind::Key => vec![
            Prim::Poly(
                &[
                    (10.5, 10.5),
                    (17.5, 3.5),
                    (20.5, 3.5),
                    (20.5, 7.0),
                    (18.0, 7.0),
                    (18.0, 10.0),
                    (15.0, 10.0),
                    (13.5, 11.5),
                    (13.5, 17.5),
                    (10.5, 20.5),
                    (6.5, 20.5),
                    (3.5, 17.5),
                    (3.5, 13.5),
                    (6.5, 10.5),
                ],
                true,
            ),
            Prim::FillRect(6.5, 15.0, 2.0, 2.0),
        ],
        // Broken ring `M18.65 6.7A8.5 8.5 0 1 1 14.2 3.79` -> center (12, 12), r=8.5, start=-38.5°, sweep=323.5°
        IconKind::Clock => vec![
            Prim::Arc(12.0, 12.0, 8.5, 321.5, 323.5),
            Prim::Line(12.0, 12.0, 12.0, 7.0),
            Prim::Line(12.0, 12.0, 15.25, 14.25),
        ],
        IconKind::Terminal => vec![
            Prim::Poly(
                &[
                    (3.0, 4.5),
                    (18.5, 4.5),
                    (21.0, 7.0),
                    (21.0, 19.5),
                    (5.5, 19.5),
                    (3.0, 17.0),
                ],
                true,
            ),
            Prim::Poly(&[(7.0, 9.0), (10.25, 12.0), (7.0, 15.0)], false),
            Prim::Line(13.5, 15.0, 17.0, 15.0),
        ],
        IconKind::Link => vec![
            Prim::Line(9.0, 15.0, 15.0, 9.0),
            Prim::Poly(
                &[
                    (10.0, 8.0),
                    (14.5, 3.5),
                    (18.0, 3.5),
                    (20.5, 6.0),
                    (20.5, 9.5),
                    (16.0, 14.0),
                ],
                false,
            ),
            Prim::Poly(
                &[
                    (14.0, 16.0),
                    (9.5, 20.5),
                    (6.0, 20.5),
                    (3.5, 18.0),
                    (3.5, 14.5),
                    (8.0, 10.0),
                ],
                false,
            ),
        ],
        IconKind::CheckCircle => vec![
            Prim::Arc(12.0, 12.0, 8.5, 321.5, 323.5),
            Prim::Poly(&[(8.25, 12.0), (10.75, 14.5), (15.75, 9.5)], false),
        ],
        IconKind::Info => vec![
            Prim::Arc(12.0, 12.0, 8.5, 321.5, 323.5),
            Prim::Poly(
                &[(10.75, 11.25), (12.0, 11.25), (12.0, 16.0), (13.5, 16.0)],
                false,
            ),
            Prim::FillRect(10.75, 6.5, 2.5, 2.5),
        ],
        IconKind::AlertTriangle => vec![
            Prim::Poly(
                &[
                    (11.25, 4.0),
                    (12.75, 4.0),
                    (20.75, 18.0),
                    (20.75, 19.5),
                    (3.25, 19.5),
                    (3.25, 18.0),
                ],
                true,
            ),
            Prim::Line(12.0, 9.0, 12.0, 12.25),
            Prim::FillRect(10.875, 14.75, 2.25, 2.25),
        ],
        IconKind::XCircle => vec![
            Prim::Arc(12.0, 12.0, 8.5, 321.5, 323.5),
            Prim::Line(9.25, 9.25, 14.75, 14.75),
            Prim::Line(14.75, 9.25, 9.25, 14.75),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_silkscreen_icons_and_product_tile_rasterize_cleanly() {
        let (w, h, rgba) = product_tile_rgba();
        assert_eq!((w, h), (64, 64));
        assert_eq!(rgba.len(), 64 * 64 * 4);
        assert!(rgba.iter().skip(3).step_by(4).any(|&a| a > 200));
        assert_eq!(PRODUCT_TILE_LIGHT_RGBA.len(), 64 * 64 * 4);

        let mut dark_buf = vec![0u32; 32 * 32];
        let mut light_buf = vec![0u32; 32 * 32];
        let mut dc = Canvas::new(&mut dark_buf, 32, 32);
        let mut lc = Canvas::new(&mut light_buf, 32, 32);
        draw_product_tile(&mut dc, 4, 4, 24, true);
        draw_product_tile(&mut lc, 4, 4, 24, false);
        assert_ne!(dark_buf, light_buf);
        // Dark chassis has low average luminance; light chassis has high Alabaster luminance.
        let avg_luma = |buf: &[u32]| -> u64 {
            let mut sum = 0u64;
            for y in 6..26 {
                for x in 6..26 {
                    let px = buf[y * 32 + x];
                    sum += (((px >> 16) & 0xFF) + ((px >> 8) & 0xFF) + (px & 0xFF)) as u64;
                }
            }
            sum / (20 * 20 * 3)
        };
        assert!(avg_luma(&dark_buf) < 85);
        assert!(avg_luma(&light_buf) > 185);

        for &kind in IconKind::ALL {
            for size in [13u32, 24u32] {
                let mask = rasterize_icon(kind, size);
                assert_eq!(mask.len(), (size * size) as usize);
                let lit = mask.iter().filter(|&&a| a > 32).count();
                assert!(
                    lit >= 10,
                    "icon {kind:?} at {size}px had only {lit} lit pixels"
                );
            }
        }
    }
}
