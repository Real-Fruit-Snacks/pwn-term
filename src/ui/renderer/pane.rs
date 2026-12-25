//! One terminal pane: header, cells, highlights, search matches and cursor.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::cell::Flags as CellFlags;
use alacritty_terminal::vte::ansi::{Color as VteColor, CursorShape, NamedColor};

use super::{scaled_f32, scaled_i32, scaled_u32, PaneRenderInfo, TextCursor, PANE_HEADER_H};
use crate::broker::model::BrokerSnapshot;
use crate::highlight::{HighlightSpan, SemanticHighlighter};
use crate::record::format_duration;
use crate::terminal::layout::Rect;
use crate::terminal::Pane;
use crate::theme::{Palette, Rgb};
use crate::ui::canvas::Canvas;
use crate::ui::font::{CellMetrics, FontAtlas, FontFace};
use crate::ui::icons::IconKind;

#[allow(clippy::too_many_arguments)]
pub(super) fn render_pane(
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
    if show_header && outer.h > header_h {
        render_pane_header(
            canvas,
            fonts,
            palette,
            pane,
            outer,
            header_h,
            is_tab_active_pane,
            zoomed,
            snapshot,
            scale,
        );
    }

    let pad = padding_px.min(outer.w / 8).min(outer.h / 8);
    let grid_rect = Rect {
        x: outer.x + pad,
        y: outer.y + header_h + pad,
        w: outer.w.saturating_sub(pad * 2),
        h: outer.h.saturating_sub(header_h + pad * 2),
    };

    let grid = GridSnapshot::read(pane);
    let apply_hl = pane.highlight_override.unwrap_or(highlighter.enabled())
        && !(grid.alt_screen && highlighter.pause_in_alt_screen());
    let search_lower = search_needle.map(|s| s.to_ascii_lowercase());

    let row_texts = grid.row_texts();
    let row_highlights = if apply_hl {
        highlight_rows(&grid, &row_texts, highlighter, palette)
    } else {
        vec![Vec::new(); grid.rows]
    };

    // Precompute search matches ONLY on visible rows inside `outer` so `[i/N]` never counts
    // offscreen rows during transient resize frames.
    let mut row_search_ranges: Vec<Vec<(usize, usize)>> = Vec::with_capacity(grid.rows);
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
    for (row_idx, cells) in grid.cells.iter().enumerate() {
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

            let cursor =
                (grid.cursor_visible && row_idx == grid.cursor_row && col_idx == grid.cursor_col)
                    .then_some(grid.cursor_shape);
            draw_cell(
                canvas,
                fonts,
                palette,
                metrics,
                CellView {
                    cell,
                    px,
                    py,
                    cw,
                    ch_h,
                    right: (outer.x + outer.w) as i32,
                    hl_span,
                    search_hit: search_hit_idx.map(|hit| Some(hit) == focused_match),
                    cursor,
                    is_focused,
                },
                scale,
            );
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

    let text_cursor = TextCursor {
        rect: Rect {
            x: grid_rect.x + grid.cursor_col as u32 * metrics.cell_w,
            y: grid_rect.y + grid.cursor_row.min(grid.rows.max(1) - 1) as u32 * metrics.cell_h,
            w: metrics.cell_w,
            h: metrics.cell_h,
        },
        font_px: metrics.font_px,
    };
    (
        PaneRenderInfo {
            pane_id: pane.id,
            outer,
            grid_rect,
            row_highlights,
            text_cursor,
        },
        total_search_matches,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_pane_header(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    pane: &Pane,
    outer: Rect,
    header_h: u32,
    is_tab_active_pane: bool,
    zoomed: bool,
    snapshot: &BrokerSnapshot,
    scale: f64,
) {
    let hdr_sz = scaled_f32(12.0, scale);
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

/// A row's text, and which column each byte offset belongs to.
type RowText = (String, Vec<(usize, usize)>);

/// The visible part of a terminal, copied so its lock is held only briefly.
struct GridSnapshot {
    rows: usize,
    cols: usize,
    alt_screen: bool,
    cursor_col: usize,
    cursor_row: usize,
    cursor_shape: CursorShape,
    cursor_visible: bool,
    cells: Vec<Vec<CellDraw>>,
}

impl GridSnapshot {
    fn read(pane: &Pane) -> Self {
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

        Self {
            rows,
            cols,
            alt_screen: alt,
            cursor_col: cur_col,
            cursor_row: cur_row.max(0) as usize,
            cursor_shape: cur.shape,
            cursor_visible: cur_visible,
            cells: grid_rows,
        }
    }

    fn row_texts(&self) -> Vec<RowText> {
        let mut row_texts: Vec<RowText> = Vec::with_capacity(self.rows);
        for cells in &self.cells {
            let mut text = String::with_capacity(self.cols);
            let mut col_by_byte: Vec<(usize, usize)> = Vec::with_capacity(self.cols);
            for (col_idx, cell) in cells.iter().enumerate() {
                if cell.flags.contains(CellFlags::WIDE_CHAR_SPACER) {
                    continue;
                }
                col_by_byte.push((text.len(), col_idx));
                text.push(if cell.ch == '\0' { ' ' } else { cell.ch });
            }
            row_texts.push((text, col_by_byte));
        }
        row_texts
    }
}

/// Pre-compute semantic highlights across soft-wrapped logical lines (`CellFlags::WRAPLINE`),
/// so long NTLM/Kerberos hashes, URLs, and keywords stay highlighted and Ctrl+Click-copyable
/// even when wrapped across narrow split panes.
fn highlight_rows(
    grid: &GridSnapshot,
    row_texts: &[RowText],
    highlighter: &mut SemanticHighlighter,
    palette: &Palette,
) -> Vec<Vec<HighlightSpan>> {
    let mut row_highlights: Vec<Vec<HighlightSpan>> = vec![Vec::new(); grid.rows];
    if grid.cols == 0 {
        return row_highlights;
    }
    let mut r = 0usize;
    while r < grid.rows {
        let start_r = r;
        while r + 1 < grid.rows
            && grid.cells[r]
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
            // Join soft-wrapped physical rows into one logical line indexed by linear column `row_off * grid.cols + col`.
            let mut logical = String::new();
            let mut map: Vec<(usize, usize)> = Vec::new();
            for (row_off, row_cells) in grid.cells[start_r..=end_r].iter().enumerate() {
                let base_col = row_off * grid.cols;
                for (col_idx, cell) in row_cells.iter().enumerate() {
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
                    let seg_start = row_off * grid.cols;
                    let seg_end = seg_start + grid.cols;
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
    row_highlights
}

/// One cell with everything that changes how it is painted.
struct CellView<'a> {
    cell: &'a CellDraw,
    px: i32,
    py: i32,
    cw: i32,
    ch_h: i32,
    /// Right edge of the pane, where glyphs are cut off.
    right: i32,
    hl_span: Option<&'a HighlightSpan>,
    /// `Some(true)` on the current search match, `Some(false)` on any other.
    search_hit: Option<bool>,
    cursor: Option<CursorShape>,
    is_focused: bool,
}

fn draw_cell(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    palette: &Palette,
    metrics: CellMetrics,
    view: CellView<'_>,
    scale: f64,
) {
    let CellView {
        cell,
        px,
        py,
        cw,
        ch_h,
        hl_span,
        search_hit,
        cursor,
        is_focused,
        ..
    } = view;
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

    if let Some(focused) = search_hit {
        if focused {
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

    if let Some(cursor_shape) = cursor {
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

    draw_cell_glyphs(canvas, fonts, metrics, &view, fg, bold);

    let line_t = scaled_i32(1, scale).max(1);
    if underline {
        canvas.fill_rect(px, py + ch_h - line_t * 2, cw, line_t, fg);
    }
    if cell.flags.contains(CellFlags::STRIKEOUT) {
        canvas.fill_rect(px, py + ch_h / 2, cw, line_t, fg);
    }
}

/// Draw the cell's character, as a glyph or as an exact box-drawing shape.
fn draw_cell_glyphs(
    canvas: &mut Canvas<'_>,
    fonts: &mut FontAtlas,
    metrics: CellMetrics,
    view: &CellView<'_>,
    fg: Rgb,
    bold: bool,
) {
    let &CellView {
        cell,
        px,
        py,
        cw,
        ch_h,
        right,
        ..
    } = view;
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
        let (drawn_base, rest_zw): (char, &[char]) = if let Some(&first_zw) = cell.zerowidth.first()
        {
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
            canvas.draw_glyph(px, py + metrics.baseline, &glyph, fg, right);
        }
        for &zw in rest_zw {
            let zg = fonts.rasterize(face, zw, metrics.font_px);
            let mark_pen_x = if zg.metrics.xmin < 0 {
                px + (cw - zg.metrics.width as i32) / 2 - zg.metrics.xmin
            } else {
                px
            };
            canvas.draw_glyph(mark_pen_x, py + metrics.baseline, &zg, fg, right);
        }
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
