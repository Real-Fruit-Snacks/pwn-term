//! Fast CPU pixel framebuffer primitives (`0x00RRGGBB` layout for `softbuffer`)
//! with RFS `D · Terminal Token` 4px badges, `in oklab` horizon rules, alpha glyph blitting,
//! and pixel-exact geometric box-drawing (`U+2500..U+259F`).

use crate::theme::{Palette, Rgb};
use crate::ui::font::{FontAtlas, FontFace, RasterGlyph};

pub struct Canvas<'a> {
    pub buf: &'a mut [u32],
    pub width: u32,
    pub height: u32,
    clip_x0: i32,
    clip_y0: i32,
    clip_x1: i32,
    clip_y1: i32,
}

impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut [u32], width: u32, height: u32) -> Self {
        Self {
            buf,
            width,
            height,
            clip_x0: 0,
            clip_y0: 0,
            clip_x1: width as i32,
            clip_y1: height as i32,
        }
    }

    pub fn set_clip(&mut self, x: i32, y: i32, w: i32, h: i32) {
        self.clip_x0 = x.clamp(0, self.width as i32);
        self.clip_y0 = y.clamp(0, self.height as i32);
        self.clip_x1 = (x + w).clamp(self.clip_x0, self.width as i32);
        self.clip_y1 = (y + h).clamp(self.clip_y0, self.height as i32);
    }

    pub fn reset_clip(&mut self) {
        self.clip_x0 = 0;
        self.clip_y0 = 0;
        self.clip_x1 = self.width as i32;
        self.clip_y1 = self.height as i32;
    }

    pub fn clear(&mut self, color: Rgb) {
        self.buf.fill(color.to_u32());
    }

    #[inline]
    pub fn set_pixel(&mut self, x: i32, y: i32, color: Rgb) {
        if x < self.clip_x0 || y < self.clip_y0 || x >= self.clip_x1 || y >= self.clip_y1 {
            return;
        }
        self.buf[y as usize * self.width as usize + x as usize] = color.to_u32();
    }

    #[inline]
    pub fn blend_pixel(&mut self, x: i32, y: i32, fg: Rgb, alpha: u8) {
        if alpha == 0
            || x < self.clip_x0
            || y < self.clip_y0
            || x >= self.clip_x1
            || y >= self.clip_y1
        {
            return;
        }
        let idx = y as usize * self.width as usize + x as usize;
        if alpha == 255 {
            self.buf[idx] = fg.to_u32();
            return;
        }
        let dst = Rgb::from_hex(self.buf[idx]);
        self.buf[idx] = dst.blend(fg, alpha).to_u32();
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        if w <= 0 || h <= 0 {
            return;
        }
        let x0 = x.max(self.clip_x0).min(self.clip_x1) as usize;
        let y0 = y.max(self.clip_y0).min(self.clip_y1) as usize;
        let x1 = (x + w).max(self.clip_x0).min(self.clip_x1) as usize;
        let y1 = (y + h).max(self.clip_y0).min(self.clip_y1) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let px = color.to_u32();
        let stride = self.width as usize;
        for row in y0..y1 {
            let start = row * stride + x0;
            self.buf[start..start + (x1 - x0)].fill(px);
        }
    }

    pub fn fill_rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb, alpha: u8) {
        if w <= 0 || h <= 0 || alpha == 0 {
            return;
        }
        if alpha == 255 {
            self.fill_rect(x, y, w, h, color);
            return;
        }
        let x0 = x.max(self.clip_x0).min(self.clip_x1) as usize;
        let y0 = y.max(self.clip_y0).min(self.clip_y1) as usize;
        let x1 = (x + w).max(self.clip_x0).min(self.clip_x1) as usize;
        let y1 = (y + h).max(self.clip_y0).min(self.clip_y1) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let stride = self.width as usize;
        for row in y0..y1 {
            let base = row * stride;
            for col in x0..x1 {
                let dst = Rgb::from_hex(self.buf[base + col]);
                self.buf[base + col] = dst.blend(color, alpha).to_u32();
            }
        }
    }

    pub fn stroke_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, color);
        self.fill_rect(x, y + h - 1, w, 1, color);
        self.fill_rect(x, y, 1, h, color);
        self.fill_rect(x + w - 1, y, 1, h, color);
    }

    /// Draw a crisp 4px-radius hardware panel or `D · Terminal Token` badge.
    #[allow(clippy::too_many_arguments)]
    pub fn fill_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        fill: Rgb,
        border: Option<Rgb>,
    ) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = radius.min(w / 2).min(h / 2).max(0);
        for dy in 0..h {
            let inset = corner_inset(dy, h, r);
            let rx0 = x + inset;
            let rw = w - inset * 2;
            if rw <= 0 {
                continue;
            }
            self.fill_rect(rx0, y + dy, rw, 1, fill);
            if let Some(b) = border {
                if dy == 0 || dy == h - 1 {
                    self.fill_rect(rx0, y + dy, rw, 1, b);
                } else {
                    let prev_inset = corner_inset(dy - 1, h, r);
                    let next_inset = corner_inset(dy + 1, h, r);
                    let edge_w = (prev_inset.max(next_inset) - inset).max(1);
                    self.fill_rect(rx0, y + dy, edge_w, 1, b);
                    self.fill_rect(rx0 + rw - edge_w, y + dy, edge_w, 1, b);
                }
            }
        }
    }

    /// Draw the signature Cyclorama Dawn `in oklab` horizon rule (`#1F547A` -> `#F06E2B`).
    pub fn draw_horizon_rule(&mut self, x: i32, y: i32, w: i32, h: i32, palette: &Palette) {
        if w <= 0 || h <= 0 {
            return;
        }
        let denom = (w - 1).max(1) as f32;
        for dx in 0..w {
            let color = palette.horizon_at(dx as f32 / denom);
            self.fill_rect(x + dx, y, 1, h, color);
        }
    }

    /// Blit a pre-rasterized `fontdue` glyph bitmap relative to `(pen_x, baseline_y)`.
    pub fn draw_glyph(
        &mut self,
        pen_x: i32,
        baseline_y: i32,
        glyph: &RasterGlyph,
        fg: Rgb,
        clip_x1: i32,
    ) {
        let m = &glyph.metrics;
        if m.width == 0 || m.height == 0 {
            return;
        }
        let gx0 = pen_x + m.xmin;
        let gy0 = baseline_y - (m.height as i32 + m.ymin);
        let stride = self.width as usize;

        let max_x = clip_x1.min(self.clip_x1);
        for row in 0..m.height {
            let py = gy0 + row as i32;
            if py < self.clip_y0 || py >= self.clip_y1 {
                continue;
            }
            let src_row = row * m.width;
            let dst_row = py as usize * stride;
            for col in 0..m.width {
                let px = gx0 + col as i32;
                if px < self.clip_x0 || px >= max_x {
                    continue;
                }
                let alpha = glyph.bitmap[src_row + col];
                if alpha == 0 {
                    continue;
                }
                let idx = dst_row + px as usize;
                if alpha == 255 {
                    self.buf[idx] = fg.to_u32();
                } else {
                    let dst = Rgb::from_hex(self.buf[idx]);
                    self.buf[idx] = dst.blend(fg, alpha).to_u32();
                }
            }
        }
    }

    /// Draw a single-line string in `face` at `(x, baseline_y)`, clipped cleanly at `max_x`.
    /// Returns the final horizontal pen position.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        fonts: &mut FontAtlas,
        face: FontFace,
        text: &str,
        x: i32,
        baseline_y: i32,
        size_px: f32,
        fg: Rgb,
        max_x: i32,
    ) -> i32 {
        let mut pen = x as f32;
        for ch in text.chars() {
            if pen as i32 >= max_x {
                break;
            }
            let g = fonts.rasterize(face, ch, size_px);
            self.draw_glyph(pen.round() as i32, baseline_y, &g, fg, max_x);
            pen += g.metrics.advance_width;
        }
        pen.round() as i32
    }

    /// Draw an RFS `D · Terminal Token` badge (`4px` radius, `badge_bg`, `1px` `badge_border`,
    /// colored `[tag]` prefix + neutral label). Returns total rendered badge width.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_token_badge(
        &mut self,
        fonts: &mut FontAtlas,
        x: i32,
        y: i32,
        h: i32,
        tag: &str,
        tag_color: Rgb,
        label: &str,
        label_color: Rgb,
        bg_override: Option<Rgb>,
        border_override: Option<Rgb>,
        palette: &Palette,
        font_size: f32,
        max_x: i32,
    ) -> i32 {
        let pad_x = 7;
        let gap = if label.is_empty() { 0 } else { 5 };
        let tag_w = fonts.measure_text(FontFace::MonoBold, tag, font_size) as i32;
        let lbl_w = if label.is_empty() {
            0
        } else {
            fonts.measure_text(FontFace::MonoRegular, label, font_size) as i32
        };
        let total_w = (pad_x * 2 + tag_w + gap + lbl_w).min((max_x - x).max(0));
        if total_w < 14 {
            return 0;
        }

        self.fill_rounded_rect(
            x,
            y,
            total_w,
            h,
            4,
            bg_override.unwrap_or(palette.badge_bg),
            Some(border_override.unwrap_or(palette.badge_border)),
        );

        let ascent = fonts.ui_ascent(font_size);
        let baseline = y + (h + ascent) / 2 - 1;
        let inner_max = x + total_w - 4;
        let next_x = self.draw_text(
            fonts,
            FontFace::MonoBold,
            tag,
            x + pad_x,
            baseline,
            font_size,
            tag_color,
            inner_max,
        );
        if !label.is_empty() && next_x + gap < inner_max {
            self.draw_text(
                fonts,
                FontFace::MonoRegular,
                label,
                next_x + gap,
                baseline,
                font_size,
                label_color,
                inner_max,
            );
        }
        total_w
    }

    /// Pixel-exact geometric rendering for Unicode box-drawing (`U+2500..U+257F`)
    /// and block elements (`U+2580..U+259F`). Returns `true` if handled geometrically.
    pub fn draw_box_or_block(&mut self, ch: char, x: i32, y: i32, w: i32, h: i32, fg: Rgb) -> bool {
        let code = ch as u32;
        if !(0x2500..=0x259F).contains(&code) {
            return false;
        }

        let cx = x + w / 2;
        let cy = y + h / 2;
        let t = ((w.min(h)) / 8).max(1); // light stroke thickness
        let heavy = (t * 2).max(2);

        // Block elements
        match ch {
            '▀' => {
                self.fill_rect(x, y, w, h / 2, fg);
                return true;
            }
            '▄' => {
                self.fill_rect(x, y + h / 2, w, h - h / 2, fg);
                return true;
            }
            '█' => {
                self.fill_rect(x, y, w, h, fg);
                return true;
            }
            '▌' => {
                self.fill_rect(x, y, w / 2, h, fg);
                return true;
            }
            '▐' => {
                self.fill_rect(x + w / 2, y, w - w / 2, h, fg);
                return true;
            }
            '░' => {
                self.fill_rect_alpha(x, y, w, h, fg, 64);
                return true;
            }
            '▒' => {
                self.fill_rect_alpha(x, y, w, h, fg, 128);
                return true;
            }
            '▓' => {
                self.fill_rect_alpha(x, y, w, h, fg, 192);
                return true;
            }
            '▁'..='▇' => {
                let eighths = (code - 0x2580) as i32;
                let bh = (h * eighths + 4) / 8;
                self.fill_rect(x, y + h - bh, w, bh, fg);
                return true;
            }
            '▉'..='▏' => {
                let eighths = (0x2590 - code) as i32;
                let bw = (w * eighths + 4) / 8;
                self.fill_rect(x, y, bw, h, fg);
                return true;
            }
            _ => {}
        }

        // Box drawing lines (up, right, down, left) weights: 0=none, 1=light, 2=heavy
        let (u, r, d, l): (u8, u8, u8, u8) = match ch {
            '─' | '╌' | '┄' => (0, 1, 0, 1),
            '━' | '╍' | '┅' => (0, 2, 0, 2),
            '│' | '╎' | '┆' => (1, 0, 1, 0),
            '┃' | '╏' | '┇' => (2, 0, 2, 0),
            '┌' | '╭' => (0, 1, 1, 0),
            '┏' => (0, 2, 2, 0),
            '┐' | '╮' => (0, 0, 1, 1),
            '┓' => (0, 0, 2, 2),
            '└' | '╰' => (1, 1, 0, 0),
            '┗' => (2, 2, 0, 0),
            '┘' | '╯' => (1, 0, 0, 1),
            '┛' => (2, 0, 0, 2),
            '├' => (1, 1, 1, 0),
            '┣' => (2, 2, 2, 0),
            '┤' => (1, 0, 1, 1),
            '┫' => (2, 0, 2, 2),
            '┬' => (0, 1, 1, 1),
            '┳' => (0, 2, 2, 2),
            '┴' => (1, 1, 0, 1),
            '┻' => (2, 2, 0, 2),
            '┼' => (1, 1, 1, 1),
            '╋' => (2, 2, 2, 2),
            '╴' => (0, 0, 0, 1),
            '╵' => (1, 0, 0, 0),
            '╶' => (0, 1, 0, 0),
            '╷' => (0, 0, 1, 0),
            '═' => {
                self.fill_rect(x, cy - t, w, t, fg);
                self.fill_rect(x, cy + t, w, t, fg);
                return true;
            }
            '║' => {
                self.fill_rect(cx - t, y, t, h, fg);
                self.fill_rect(cx + t, y, t, h, fg);
                return true;
            }
            '╔' => (0, 2, 2, 0),
            '╗' => (0, 0, 2, 2),
            '╚' => (2, 2, 0, 0),
            '╝' => (2, 0, 0, 2),
            '╠' => (2, 2, 2, 0),
            '╣' => (2, 0, 2, 2),
            '╦' => (0, 2, 2, 2),
            '╩' => (2, 2, 0, 2),
            '╬' => (2, 2, 2, 2),
            _ => return false,
        };

        let stroke = |w_kind: u8| if w_kind == 2 { heavy } else { t };
        let max_v = stroke(u.max(d));
        let max_h = stroke(l.max(r));
        if u > 0 {
            let sw = stroke(u);
            self.fill_rect(cx - sw / 2, y, sw, cy - y + max_h / 2 + 1, fg);
        }
        if d > 0 {
            let sw = stroke(d);
            self.fill_rect(cx - sw / 2, cy - max_h / 2, sw, (y + h) - (cy - max_h / 2), fg);
        }
        if l > 0 {
            let sh = stroke(l);
            self.fill_rect(x, cy - sh / 2, cx - x + max_v / 2 + 1, sh, fg);
        }
        if r > 0 {
            let sh = stroke(r);
            self.fill_rect(cx - max_v / 2, cy - sh / 2, (x + w) - (cx - max_v / 2), sh, fg);
        }
        true
    }
}

fn corner_inset(dy: i32, h: i32, r: i32) -> i32 {
    if r <= 0 {
        return 0;
    }
    let dist = if dy < r {
        r - dy
    } else if dy >= h - r {
        dy - (h - r - 1)
    } else {
        return 0;
    };
    let rf = r as f32;
    let df = (dist as f32 - 0.5).max(0.0);
    let chord = (rf * rf - df * df).max(0.0).sqrt();
    (rf - chord).round() as i32
}
