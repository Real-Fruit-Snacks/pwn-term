//! Measuring, clipping and wrapping text for the renderer.

use crate::ui::font::{FontAtlas, FontFace};
use crate::ui::icons::IconKind;

pub(super) fn measure_icon_badge(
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

/// Truncate `text` at a clean character boundary with `…` when wider than `max_w`.
pub(super) fn truncate_with_ellipsis(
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
pub(super) fn tail_slice_for_width<'a>(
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
pub(super) fn wrap_mono_lines(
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
