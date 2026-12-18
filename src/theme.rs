//! Cyclorama Dawn (LX 263 Dark default), Cyclorama Steel, and Alabaster Day (LX 512 Light)
//! palettes matching `Real-Fruit-Snacks/rfs-brand` and `Real-Fruit-Snacks/rfs-themes`.

use serde::{Deserialize, Serialize};

/// Linear RGB packed color (`0x00RRGGBB` matches `softbuffer` native u32 pixel layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn from_hex(hex: u32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as u8,
            g: ((hex >> 8) & 0xFF) as u8,
            b: (hex & 0xFF) as u8,
        }
    }

    /// Pack into `0x00RRGGBB` as required by `softbuffer`.
    #[inline]
    pub const fn to_u32(self) -> u32 {
        ((self.r as u32) << 16) | ((self.g as u32) << 8) | (self.b as u32)
    }

    /// Pack into Windows COLORREF (`0x00BBGGRR`) for DWM titlebar caption color.
    #[inline]
    pub const fn to_bgr_u32(self) -> u32 {
        ((self.b as u32) << 16) | ((self.g as u32) << 8) | (self.r as u32)
    }

    /// Parse `#RRGGBB` or `RRGGBB`.
    pub fn parse_hex(s: &str) -> Option<Self> {
        let clean = s.trim().strip_prefix('#').unwrap_or(s.trim());
        if clean.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(clean, 16).ok()?;
        Some(Self::from_hex(v))
    }

    /// Fast linear alpha blend of `fg` over `self` (`alpha` in `0..=255`).
    #[inline]
    pub fn blend(self, fg: Rgb, alpha: u8) -> Self {
        if alpha == 0 {
            return self;
        }
        if alpha == 255 {
            return fg;
        }
        let a = alpha as u32;
        let inv = 255 - a;
        Self {
            r: ((fg.r as u32 * a + self.r as u32 * inv + 127) / 255) as u8,
            g: ((fg.g as u32 * a + self.g as u32 * inv + 127) / 255) as u8,
            b: ((fg.b as u32 * a + self.b as u32 * inv + 127) / 255) as u8,
        }
    }

    /// Dim color by multiplying channels toward a background.
    pub fn dim_toward(self, bg: Rgb) -> Self {
        bg.blend(self, 168)
    }
}

/// Cartesian Oklab interpolation between two sRGB colors (`in oklab`, never polar `in oklch`).
pub fn lerp_oklab(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let t = f64::from(t.clamp(0.0, 1.0));
    let (l1, a1, b1) = rgb_to_oklab(a);
    let (l2, a2, b2) = rgb_to_oklab(b);
    oklab_to_rgb(
        l1 + (l2 - l1) * t,
        a1 + (a2 - a1) * t,
        b1 + (b2 - b1) * t,
    )
}

fn srgb_to_linear(u: u8) -> f64 {
    let x = f64::from(u) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(x: f64) -> u8 {
    let x = x.clamp(0.0, 1.0);
    let s = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

fn rgb_to_oklab(c: Rgb) -> (f64, f64, f64) {
    let r = srgb_to_linear(c.r);
    let g = srgb_to_linear(c.g);
    let b = srgb_to_linear(c.b);

    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();

    (
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    )
}

fn oklab_to_rgb(l: f64, a: f64, b: f64) -> Rgb {
    let l_ = (l + 0.3963377774 * a + 0.2158037573 * b).powi(3);
    let m_ = (l - 0.1055613458 * a - 0.0638541728 * b).powi(3);
    let s_ = (l - 0.0894841775 * a - 1.2914855480 * b).powi(3);

    let r = 4.0767416621 * l_ - 3.3077115913 * m_ + 0.2309699292 * s_;
    let g = -1.2684380046 * l_ + 2.6097574011 * m_ - 0.3413193965 * s_;
    let b = -0.0041960863 * l_ - 0.7034186147 * m_ + 1.7076147010 * s_;

    Rgb::new(linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeKind {
    /// LX 263 Dark default — Glacial Steel & Maritime Beacon Orange.
    #[default]
    CycloramaDawn,
    /// LX 263 Dark variant — Glacial Steel cursor & selection focus.
    CycloramaSteel,
    /// LX 512 Light opt-in — Alabaster Day.
    AlabasterDay,
}

impl ThemeKind {
    pub fn next(self) -> Self {
        match self {
            Self::CycloramaDawn => Self::CycloramaSteel,
            Self::CycloramaSteel => Self::AlabasterDay,
            Self::AlabasterDay => Self::CycloramaDawn,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CycloramaDawn => "LX 263 Dawn",
            Self::CycloramaSteel => "LX 263 Steel",
            Self::AlabasterDay => "LX 512 Day",
        }
    }

    pub fn is_dark(self) -> bool {
        !matches!(self, Self::AlabasterDay)
    }

    pub fn palette(self) -> Palette {
        match self {
            Self::CycloramaDawn => Palette::cyclorama_dawn(),
            Self::CycloramaSteel => Palette::cyclorama_steel(),
            Self::AlabasterDay => Palette::alabaster_day(),
        }
    }
}

/// Complete terminal + UI chrome + semantic highlight palette.
#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub kind: ThemeKind,
    // Primary terminal surfaces
    pub bg: Rgb,
    pub fg: Rgb,
    pub fg_dim: Rgb,
    pub fg_bright: Rgb,
    pub cursor_bg: Rgb,
    pub cursor_fg: Rgb,
    pub selection_bg: Rgb,
    pub selection_fg: Rgb,
    pub search_bg: Rgb,
    pub search_fg: Rgb,
    pub search_focus_bg: Rgb,
    pub search_focus_fg: Rgb,

    // Chrome surfaces (zero blue-slate mud; neutral matte dark / alabaster light)
    pub chrome_bg: Rgb,
    pub chrome_surface: Rgb,
    pub chrome_elevated: Rgb,
    pub border: Rgb,
    pub control_border: Rgb,
    pub border_active: Rgb,
    pub badge_bg: Rgb,
    pub badge_border: Rgb,

    // Brand chromatic poles & status tokens
    pub steel_fill: Rgb,
    pub steel_ink: Rgb,
    pub beacon_fill: Rgb,
    pub beacon_ink: Rgb,
    pub ok_ink: Rgb,
    pub warn_ink: Rgb,
    pub fault_ink: Rgb,
    pub fault_fill: Rgb,
    pub magenta_ink: Rgb,
    pub cyan_ink: Rgb,

    // Semantic highlight subtle pill backgrounds
    pub hl_target_bg: Rgb,
    pub hl_vpn_bg: Rgb,
    pub hl_ok_bg: Rgb,
    pub hl_warn_bg: Rgb,
    pub hl_fault_bg: Rgb,
    pub hl_hash_bg: Rgb,

    // ANSI 16 colors (0..8 normal, 8..16 bright)
    pub ansi: [Rgb; 16],
}

impl Palette {
    /// Cyclorama Dawn (LX 263 Dark default) — exact hex values from `rfs-themes/apps/alacritty/cyclorama-dawn.toml`.
    pub const fn cyclorama_dawn() -> Self {
        Self {
            kind: ThemeKind::CycloramaDawn,
            bg: Rgb::from_hex(0x050507),
            fg: Rgb::from_hex(0xF4F5F8),
            fg_dim: Rgb::from_hex(0xB3B5C0),
            fg_bright: Rgb::from_hex(0xF4F5F8),
            cursor_bg: Rgb::from_hex(0xF06E2B),
            cursor_fg: Rgb::from_hex(0x050507),
            selection_bg: Rgb::from_hex(0x3D2B24),
            selection_fg: Rgb::from_hex(0xF4F5F8),
            search_bg: Rgb::from_hex(0x4A3619),
            search_fg: Rgb::from_hex(0xF4F5F8),
            search_focus_bg: Rgb::from_hex(0xBD4811),
            search_focus_fg: Rgb::from_hex(0xFFFFFF),

            chrome_bg: Rgb::from_hex(0x0B0B0F),
            chrome_surface: Rgb::from_hex(0x111117),
            chrome_elevated: Rgb::from_hex(0x17171F),
            border: Rgb::from_hex(0x252630),
            control_border: Rgb::from_hex(0x5A5E70),
            border_active: Rgb::from_hex(0xF06E2B),
            badge_bg: Rgb::from_hex(0x0E0E13),
            badge_border: Rgb::from_hex(0x5A5E70),

            steel_fill: Rgb::from_hex(0x18496B),
            steel_ink: Rgb::from_hex(0x74B8E8),
            beacon_fill: Rgb::from_hex(0xF06E2B),
            beacon_ink: Rgb::from_hex(0xFF9254),
            ok_ink: Rgb::from_hex(0x3DDC97),
            warn_ink: Rgb::from_hex(0xFFC247),
            fault_ink: Rgb::from_hex(0xFF5C6C),
            fault_fill: Rgb::from_hex(0xC92438),
            magenta_ink: Rgb::from_hex(0xC996F5),
            cyan_ink: Rgb::from_hex(0x56D4E0),

            hl_target_bg: Rgb::from_hex(0x2B1910),
            hl_vpn_bg: Rgb::from_hex(0x102333),
            hl_ok_bg: Rgb::from_hex(0x0D271C),
            hl_warn_bg: Rgb::from_hex(0x2A200C),
            hl_fault_bg: Rgb::from_hex(0x2C1015),
            hl_hash_bg: Rgb::from_hex(0x20152B),

            ansi: [
                Rgb::from_hex(0x0C0C10), // 0 black
                Rgb::from_hex(0xFF5C6C), // 1 red
                Rgb::from_hex(0x3DDC97), // 2 green
                Rgb::from_hex(0xFFC247), // 3 yellow
                Rgb::from_hex(0x74B8E8), // 4 blue
                Rgb::from_hex(0xC996F5), // 5 magenta
                Rgb::from_hex(0x56D4E0), // 6 cyan
                Rgb::from_hex(0xD6D8E0), // 7 white
                Rgb::from_hex(0x8C8F9D), // 8 bright black
                Rgb::from_hex(0xFF9254), // 9 bright red (Beacon Orange)
                Rgb::from_hex(0x6CE8B2), // 10 bright green
                Rgb::from_hex(0xFFD475), // 11 bright yellow
                Rgb::from_hex(0x99CDF2), // 12 bright blue
                Rgb::from_hex(0xDCB8FA), // 13 bright magenta
                Rgb::from_hex(0x85E3EC), // 14 bright cyan
                Rgb::from_hex(0xF4F5F8), // 15 bright white
            ],
        }
    }

    /// Cyclorama Steel (LX 263 Dark · Steel Blue focus).
    pub const fn cyclorama_steel() -> Self {
        let mut p = Self::cyclorama_dawn();
        p.kind = ThemeKind::CycloramaSteel;
        p.cursor_bg = Rgb::from_hex(0x74B8E8);
        p.selection_bg = Rgb::from_hex(0x1D3B57);
        p.search_bg = Rgb::from_hex(0x3B3117);
        p.search_focus_bg = Rgb::from_hex(0x18496B);
        p.border_active = Rgb::from_hex(0x74B8E8);
        p.ansi[8] = Rgb::from_hex(0x8C96A6);
        p
    }

    /// Alabaster Day (LX 512 Light opt-in) — exact hex values from `rfs-themes/apps/alacritty/cyclorama-day.toml`.
    pub const fn alabaster_day() -> Self {
        Self {
            kind: ThemeKind::AlabasterDay,
            bg: Rgb::from_hex(0xF5F7F9),
            fg: Rgb::from_hex(0x0D1016),
            fg_dim: Rgb::from_hex(0x474D59),
            fg_bright: Rgb::from_hex(0x0D1016),
            cursor_bg: Rgb::from_hex(0xAD3D0A),
            cursor_fg: Rgb::from_hex(0xFFFFFF),
            selection_bg: Rgb::from_hex(0xC6DAEB),
            selection_fg: Rgb::from_hex(0x0D1016),
            search_bg: Rgb::from_hex(0xF5DFB0),
            search_fg: Rgb::from_hex(0x0D1016),
            search_focus_bg: Rgb::from_hex(0x18496B),
            search_focus_fg: Rgb::from_hex(0xFFFFFF),

            chrome_bg: Rgb::from_hex(0xEAEEF2),
            chrome_surface: Rgb::from_hex(0xE3E8EE),
            chrome_elevated: Rgb::from_hex(0xFFFFFF),
            border: Rgb::from_hex(0xCFD5DC),
            control_border: Rgb::from_hex(0x78818F),
            border_active: Rgb::from_hex(0xAD3D0A),
            badge_bg: Rgb::from_hex(0xFFFFFF),
            badge_border: Rgb::from_hex(0x78818F),

            steel_fill: Rgb::from_hex(0x18496B),
            steel_ink: Rgb::from_hex(0x164669),
            beacon_fill: Rgb::from_hex(0xF06E2B),
            beacon_ink: Rgb::from_hex(0xAD3D0A),
            ok_ink: Rgb::from_hex(0x127247),
            warn_ink: Rgb::from_hex(0x885800),
            fault_ink: Rgb::from_hex(0xB91C2E),
            fault_fill: Rgb::from_hex(0xB91C2E),
            magenta_ink: Rgb::from_hex(0x6B38B8),
            cyan_ink: Rgb::from_hex(0x0E6674),

            hl_target_bg: Rgb::from_hex(0xFCE6D9),
            hl_vpn_bg: Rgb::from_hex(0xDCEBF7),
            hl_ok_bg: Rgb::from_hex(0xD8F2E6),
            hl_warn_bg: Rgb::from_hex(0xF7EBCC),
            hl_fault_bg: Rgb::from_hex(0xFADCE0),
            hl_hash_bg: Rgb::from_hex(0xECE1FA),

            ansi: [
                Rgb::from_hex(0x0D1016), // 0 black
                Rgb::from_hex(0xB91C2E), // 1 red
                Rgb::from_hex(0x127247), // 2 green
                Rgb::from_hex(0x885800), // 3 yellow
                Rgb::from_hex(0x164669), // 4 blue
                Rgb::from_hex(0x6B38B8), // 5 magenta
                Rgb::from_hex(0x0E6674), // 6 cyan
                Rgb::from_hex(0xE3E8EE), // 7 white
                Rgb::from_hex(0x58606E), // 8 bright black
                Rgb::from_hex(0xAD3D0A), // 9 bright red (Beacon Orange light ink)
                Rgb::from_hex(0x0D5A37), // 10 bright green
                Rgb::from_hex(0x704700), // 11 bright yellow
                Rgb::from_hex(0x1F547A), // 12 bright blue
                Rgb::from_hex(0x572A9E), // 13 bright magenta
                Rgb::from_hex(0x0A525E), // 14 bright cyan
                Rgb::from_hex(0xFFFFFF), // 15 bright white
            ],
        }
    }

    /// Resolve a standard 256-color index (0..=255) to `Rgb`.
    pub fn indexed(&self, idx: u8) -> Rgb {
        if idx < 16 {
            return self.ansi[idx as usize];
        }
        if idx < 232 {
            let n = idx - 16;
            let r = n / 36;
            let g = (n % 36) / 6;
            let b = n % 6;
            let lut = [0u8, 95, 135, 175, 215, 255];
            return Rgb::new(lut[r as usize], lut[g as usize], lut[b as usize]);
        }
        let gray = 8 + (idx - 232) * 10;
        Rgb::new(gray, gray, gray)
    }

    /// Resolve `alacritty_terminal::vte::ansi::Color` into concrete `Rgb`.
    pub fn resolve_vte(&self, color: alacritty_terminal::vte::ansi::Color) -> Rgb {
        use alacritty_terminal::vte::ansi::{Color, NamedColor};
        match color {
            Color::Spec(rgb) => Rgb::new(rgb.r, rgb.g, rgb.b),
            Color::Indexed(idx) => self.indexed(idx),
            Color::Named(named) => match named {
                NamedColor::Black => self.ansi[0],
                NamedColor::Red => self.ansi[1],
                NamedColor::Green => self.ansi[2],
                NamedColor::Yellow => self.ansi[3],
                NamedColor::Blue => self.ansi[4],
                NamedColor::Magenta => self.ansi[5],
                NamedColor::Cyan => self.ansi[6],
                NamedColor::White => self.ansi[7],
                NamedColor::BrightBlack => self.ansi[8],
                NamedColor::BrightRed => self.ansi[9],
                NamedColor::BrightGreen => self.ansi[10],
                NamedColor::BrightYellow => self.ansi[11],
                NamedColor::BrightBlue => self.ansi[12],
                NamedColor::BrightMagenta => self.ansi[13],
                NamedColor::BrightCyan => self.ansi[14],
                NamedColor::BrightWhite => self.ansi[15],
                NamedColor::Foreground => self.fg,
                NamedColor::Background => self.bg,
                NamedColor::Cursor => self.cursor_bg,
                NamedColor::DimForeground => self.fg_dim,
                NamedColor::BrightForeground => self.fg_bright,
                NamedColor::DimBlack => self.ansi[0].dim_toward(self.bg),
                NamedColor::DimRed => self.ansi[1].dim_toward(self.bg),
                NamedColor::DimGreen => self.ansi[2].dim_toward(self.bg),
                NamedColor::DimYellow => self.ansi[3].dim_toward(self.bg),
                NamedColor::DimBlue => self.ansi[4].dim_toward(self.bg),
                NamedColor::DimMagenta => self.ansi[5].dim_toward(self.bg),
                NamedColor::DimCyan => self.ansi[6].dim_toward(self.bg),
                NamedColor::DimWhite => self.ansi[7].dim_toward(self.bg),
            },
        }
    }

    /// Horizon gradient (`--rfs-horizon-rule`) interpolated strictly in Cartesian Oklab.
    /// Dark/Steel uses `#1F547A -> #F06E2B`; Alabaster Day calibrates to `#18496B -> #AD3D0A`.
    pub fn horizon_at(&self, t: f32) -> Rgb {
        if self.kind.is_dark() {
            lerp_oklab(Rgb::from_hex(0x1F547A), Rgb::from_hex(0xF06E2B), t)
        } else {
            lerp_oklab(Rgb::from_hex(0x18496B), Rgb::from_hex(0xAD3D0A), t)
        }
    }

    /// Windows DWM caption color (`0x00BBGGRR`).
    pub fn dwm_caption_color(&self) -> u32 {
        if self.kind.is_dark() {
            0x00070505 // #050507 in BGR
        } else {
            0x00F2EEEA // #EAEEF2 in BGR
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cyclorama_dawn_invariants() {
        let p = Palette::cyclorama_dawn();
        assert_eq!(p.bg, Rgb::from_hex(0x050507));
        assert_eq!(p.cursor_bg, Rgb::from_hex(0xF06E2B));
        assert_eq!(p.steel_ink, Rgb::from_hex(0x74B8E8));
        assert_eq!(p.dwm_caption_color(), 0x00070505);
    }

    #[test]
    fn alabaster_day_invariants() {
        let p = Palette::alabaster_day();
        assert_eq!(p.bg, Rgb::from_hex(0xF5F7F9));
        assert_eq!(p.dwm_caption_color(), 0x00F2EEEA);
    }

    #[test]
    fn oklab_endpoints_match() {
        let a = Rgb::from_hex(0x1F547A);
        let b = Rgb::from_hex(0xF06E2B);
        let start = lerp_oklab(a, b, 0.0);
        let end = lerp_oklab(a, b, 1.0);
        assert!((start.r as i16 - a.r as i16).abs() <= 1);
        assert!((start.g as i16 - a.g as i16).abs() <= 1);
        assert!((start.b as i16 - a.b as i16).abs() <= 1);
        assert!((end.r as i16 - b.r as i16).abs() <= 1);
        assert!((end.g as i16 - b.g as i16).abs() <= 1);
        assert!((end.b as i16 - b.b as i16).abs() <= 1);
    }
}
