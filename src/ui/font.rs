//! Embedded RFS typography (`Big Shoulders Stencil` + `Albert Sans` + `Azeret Mono`)
//! with pre-rasterized alpha glyph cache and lazy system font fallback via `fontdb`.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use fontdue::{Font, FontSettings, Metrics};

static AZERET_REGULAR: &[u8] = include_bytes!("../../assets/fonts/azeret-mono-regular.ttf");
static AZERET_BOLD: &[u8] = include_bytes!("../../assets/fonts/azeret-mono-bold.ttf");
static ALBERT_REGULAR: &[u8] = include_bytes!("../../assets/fonts/albert-sans-regular.ttf");
static ALBERT_BOLD: &[u8] = include_bytes!("../../assets/fonts/albert-sans-bold.ttf");
static STENCIL_EXTRABOLD: &[u8] =
    include_bytes!("../../assets/fonts/big-shoulders-stencil-extrabold.ttf");

const MAX_CACHED_GLYPHS: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFace {
    MonoRegular,
    MonoBold,
    UiRegular,
    UiBold,
    DisplayStencil,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: FontFace,
    ch: char,
    size_tenths: u16,
}

#[derive(Debug, Clone)]
pub struct RasterGlyph {
    pub metrics: Metrics,
    pub bitmap: Arc<[u8]>,
}

#[derive(Debug, Clone, Copy)]
pub struct CellMetrics {
    pub cell_w: u32,
    pub cell_h: u32,
    pub baseline: i32,
    pub font_px: f32,
}

pub struct FontAtlas {
    mono_regular: Font,
    mono_bold: Font,
    ui_regular: Font,
    ui_bold: Font,
    display_stencil: Font,
    fallback_db: Option<fontdb::Database>,
    fallback_candidates: Vec<fontdb::ID>,
    tried_fallback_ids: HashSet<fontdb::ID>,
    fallback_fonts: Vec<Font>,
    missing_chars: HashSet<char>,
    cache: HashMap<GlyphKey, RasterGlyph>,
}

impl FontAtlas {
    pub fn new(custom_mono_path: Option<&Path>) -> Self {
        let settings = FontSettings {
            scale: 40.0,
            ..FontSettings::default()
        };
        let custom = custom_mono_path
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| Font::from_bytes(bytes, settings).ok());

        let mono_regular = custom.unwrap_or_else(|| {
            Font::from_bytes(AZERET_REGULAR, settings).expect("embedded Azeret Mono regular")
        });
        let mono_bold = Font::from_bytes(AZERET_BOLD, settings).expect("embedded Azeret Mono bold");
        let ui_regular =
            Font::from_bytes(ALBERT_REGULAR, settings).expect("embedded Albert Sans regular");
        let ui_bold = Font::from_bytes(ALBERT_BOLD, settings).expect("embedded Albert Sans bold");
        let display_stencil = Font::from_bytes(STENCIL_EXTRABOLD, settings)
            .expect("embedded Big Shoulders Stencil extrabold");

        Self {
            mono_regular,
            mono_bold,
            ui_regular,
            ui_bold,
            display_stencil,
            fallback_db: None,
            fallback_candidates: Vec::new(),
            tried_fallback_ids: HashSet::new(),
            fallback_fonts: Vec::new(),
            missing_chars: HashSet::new(),
            cache: HashMap::with_capacity(1024),
        }
    }

    pub fn cell_metrics(&self, font_px: f32, line_height: f32) -> CellMetrics {
        let font_px = font_px.clamp(8.0, 48.0);
        let m = self.mono_regular.metrics('M', font_px);
        let cell_w = (m.advance_width.ceil() as u32).max(5);
        let (ascent, descent, raw_h) = self
            .mono_regular
            .horizontal_line_metrics(font_px)
            .map(|lm| (lm.ascent, lm.descent.abs(), lm.ascent + lm.descent.abs()))
            .unwrap_or((font_px * 0.8, font_px * 0.25, font_px * 1.05));
        let cell_h = ((raw_h * line_height).ceil() as u32).max(8);
        let extra = (cell_h as f32 - (ascent + descent)).max(0.0);
        let baseline = (ascent + extra * 0.5).round() as i32;
        CellMetrics {
            cell_w,
            cell_h,
            baseline,
            font_px,
        }
    }

    pub fn ui_ascent(&self, size_px: f32) -> i32 {
        self.ui_regular
            .horizontal_line_metrics(size_px)
            .map(|lm| lm.ascent.ceil() as i32)
            .unwrap_or((size_px * 0.8) as i32)
    }

    pub fn mono_ascent(&self, size_px: f32) -> i32 {
        self.mono_regular
            .horizontal_line_metrics(size_px)
            .map(|lm| lm.ascent.ceil() as i32)
            .unwrap_or((size_px * 0.78) as i32)
    }

    pub fn display_ascent(&self, size_px: f32) -> i32 {
        self.display_stencil
            .horizontal_line_metrics(size_px)
            .map(|lm| lm.ascent.ceil() as i32)
            .unwrap_or((size_px * 0.82) as i32)
    }

    pub fn measure_text(&mut self, face: FontFace, text: &str, size_px: f32) -> u32 {
        self.measure_tracked_text(face, text, size_px, 0.0)
    }

    pub fn measure_tracked_text(
        &mut self,
        face: FontFace,
        text: &str,
        size_px: f32,
        tracking_em: f32,
    ) -> u32 {
        let extra = size_px * tracking_em;
        let mut width = 0.0f32;
        let mut count = 0usize;
        for ch in text.chars() {
            let g = self.rasterize(face, ch, size_px);
            width += g.metrics.advance_width;
            count += 1;
        }
        if count > 1 {
            width += extra * (count - 1) as f32;
        }
        width.ceil() as u32
    }

    pub fn rasterize(&mut self, face: FontFace, ch: char, size_px: f32) -> RasterGlyph {
        let size_tenths = (size_px * 10.0).round().clamp(60.0, 640.0) as u16;
        let key = GlyphKey {
            face,
            ch,
            size_tenths,
        };
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }

        let in_primary = ch.is_ascii()
            || match face {
                FontFace::MonoRegular => self.mono_regular.lookup_glyph_index(ch) != 0,
                FontFace::MonoBold => self.mono_bold.lookup_glyph_index(ch) != 0,
                FontFace::UiRegular => self.ui_regular.lookup_glyph_index(ch) != 0,
                FontFace::UiBold => self.ui_bold.lookup_glyph_index(ch) != 0,
                FontFace::DisplayStencil => self.display_stencil.lookup_glyph_index(ch) != 0,
            };

        let (metrics, bitmap) = if in_primary {
            self.face_font(face).rasterize(ch, size_px)
        } else if let Some(fb) = self.find_fallback(ch) {
            fb.rasterize(ch, size_px)
        } else {
            self.face_font(face).rasterize(ch, size_px)
        };

        let glyph = RasterGlyph {
            metrics,
            bitmap: Arc::from(bitmap),
        };
        if self.cache.len() >= MAX_CACHED_GLYPHS {
            self.cache.clear();
        }
        self.cache.insert(key, glyph.clone());
        glyph
    }

    fn face_font(&self, face: FontFace) -> &Font {
        match face {
            FontFace::MonoRegular => &self.mono_regular,
            FontFace::MonoBold => &self.mono_bold,
            FontFace::UiRegular => &self.ui_regular,
            FontFace::UiBold => &self.ui_bold,
            FontFace::DisplayStencil => &self.display_stencil,
        }
    }

    /// Look for glyphs the embedded fonts lack in `db`, instead of in every installed font.
    pub fn set_fallback_fonts(&mut self, db: fontdb::Database) {
        let mut mono_pref = Vec::new();
        let mut symbol_and_cjk = Vec::new();
        let mut other_mono = Vec::new();
        for face in db.faces() {
            if face.weight != fontdb::Weight::NORMAL || face.style != fontdb::Style::Normal {
                continue;
            }
            let family = face
                .families
                .first()
                .map(|(n, _)| n.to_ascii_lowercase())
                .unwrap_or_default();
            if family.contains("cascadia")
                || family.contains("dejavu sans mono")
                || family.contains("jetbrains")
                || family.contains("noto sans mono")
                || family.contains("liberation mono")
                || family.contains("consolas")
            {
                if mono_pref.len() < 8 {
                    mono_pref.push(face.id);
                }
            } else if family.contains("segoe ui symbol")
                || family.contains("noto sans symbols")
                || family.contains("microsoft yahei")
                || family.contains("yu gothic")
                || family.contains("malgun gothic")
                || family.contains("meiryo")
                || family.contains("noto sans cjk")
                || family.contains("dejavu sans")
                || family.contains("segoe ui")
            {
                if symbol_and_cjk.len() < 12 {
                    symbol_and_cjk.push(face.id);
                }
            } else if other_mono.len() < 8 && face.monospaced {
                other_mono.push(face.id);
            }
        }
        mono_pref.extend(symbol_and_cjk);
        mono_pref.extend(other_mono);
        self.fallback_candidates = mono_pref;
        self.fallback_db = Some(db);
    }

    fn find_fallback(&mut self, ch: char) -> Option<&Font> {
        if self.missing_chars.contains(&ch) {
            return None;
        }
        if let Some(idx) = self
            .fallback_fonts
            .iter()
            .position(|f| f.lookup_glyph_index(ch) != 0)
        {
            return self.fallback_fonts.get(idx);
        }

        // Lazy-load system font index once on the first missing non-ASCII glyph.
        if self.fallback_db.is_none() {
            let mut db = fontdb::Database::new();
            db.load_system_fonts();
            self.set_fallback_fonts(db);
        }

        // Load each candidate face at most once per process and retain it so we never re-parse
        // TTF bytes repeatedly on future glyphs.
        let mut found_idx: Option<usize> = None;
        for id in self.fallback_candidates.clone() {
            if !self.tried_fallback_ids.insert(id) {
                continue;
            }
            let loaded = {
                let db = self.fallback_db.as_ref()?;
                let mut font_opt = None;
                db.with_face_data(id, |data, index| {
                    let settings = FontSettings {
                        collection_index: index,
                        scale: 40.0,
                        ..FontSettings::default()
                    };
                    if let Ok(f) = Font::from_bytes(data, settings) {
                        font_opt = Some(f);
                    }
                });
                font_opt
            };
            if let Some(font) = loaded {
                let has_glyph = font.lookup_glyph_index(ch) != 0;
                self.fallback_fonts.push(font);
                if has_glyph {
                    found_idx = Some(self.fallback_fonts.len() - 1);
                    break;
                }
            }
        }

        if let Some(idx) = found_idx {
            return self.fallback_fonts.get(idx);
        }

        if self.missing_chars.len() < 4096 {
            self.missing_chars.insert(ch);
        }
        None
    }
}
