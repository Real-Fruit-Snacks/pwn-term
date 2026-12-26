//! `pwn-broker`-compatible timed plain-text transcript renderer (`casttext.py` contract).
//!
//! Replays an asciicast v3 `.cast` file through a bounded VT state machine (`vte::Parser`) and
//! writes a sibling `<name>.txt` file with exact `pwn-broker` header fields, per-line timestamps
//! (`HH:MM:SS  <line>`), day-rollover dividers (`---- YYYY-MM-DD ----`), and alternate-screen
//! markers (`[full-screen program until HH:MM:SS, see the cast]`).

use std::collections::{BTreeSet, VecDeque};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use alacritty_terminal::vte::{Params, Parser, Perform};
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use thiserror::Error;

use crate::record::create_exclusive_temp_file;

const MAX_SIZE: usize = 1000;
/// Matches `pwn-broker/src/pwn_broker/cast.py::MAX_LINE_BYTES` (4 MiB).
const MAX_LINE_BYTES: usize = 4 * 1024 * 1024;
/// Hard ceiling on emitted transcript lines to prevent memory exhaustion on hostile casts.
const MAX_TAKEN_LINES: usize = 250_000;
/// Hard time budget per transcript render.
const RENDER_DEADLINE: Duration = Duration::from_secs(30);

#[derive(Debug, Error)]
pub enum CastTextError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid asciicast v3 header in {path}: {reason}")]
    InvalidHeader { path: PathBuf, reason: String },
    #[error("cast {path} exceeded safety limit: {reason}")]
    LimitExceeded { path: PathBuf, reason: String },
}

#[derive(Debug, Clone)]
pub struct CastHeader {
    pub cols: usize,
    pub rows: usize,
    pub timestamp: Option<i64>,
    pub title: String,
}

#[derive(Debug, Clone)]
struct TakenLine {
    time: Option<f64>,
    text: String,
    alt_until: Option<f64>,
}

/// Bounded VT screen mirroring `pwn-broker/src/pwn_broker/casttext.py::_TextScreen`.
struct TextScreen {
    cols: usize,
    rows: usize,
    grid: VecDeque<Vec<char>>,
    times: VecDeque<Option<f64>>,
    wrapped: BTreeSet<usize>,
    spent: BTreeSet<usize>,
    cursor_x: usize,
    cursor_y: usize,
    saved_cursor: (usize, usize),
    margin_top: usize,
    margin_bottom: usize,
    now: f64,
    alternate: bool,
    alt_since: f64,
    saved_main: Option<SavedMain>,
    pending: Vec<String>,
    pending_times: Vec<f64>,
    taken: Vec<TakenLine>,
    truncated: bool,
}

struct SavedMain {
    grid: VecDeque<Vec<char>>,
    times: VecDeque<Option<f64>>,
    wrapped: BTreeSet<usize>,
    spent: BTreeSet<usize>,
    cursor: (usize, usize),
    rows: usize,
    cols: usize,
}

impl TextScreen {
    fn new(cols: usize, rows: usize) -> Self {
        let cols = cols.clamp(1, MAX_SIZE);
        let rows = rows.clamp(1, MAX_SIZE);
        Self {
            cols,
            rows,
            grid: VecDeque::from(vec![vec![' '; cols]; rows]),
            times: VecDeque::from(vec![None; rows]),
            wrapped: BTreeSet::new(),
            spent: BTreeSet::new(),
            cursor_x: 0,
            cursor_y: 0,
            saved_cursor: (0, 0),
            margin_top: 0,
            margin_bottom: rows - 1,
            now: 0.0,
            alternate: false,
            alt_since: 0.0,
            saved_main: None,
            pending: Vec::new(),
            pending_times: Vec::new(),
            taken: Vec::new(),
            truncated: false,
        }
    }

    fn row_text(&self, y: usize, full: bool) -> String {
        let Some(row) = self.grid.get(y) else {
            return String::new();
        };
        if full {
            return row.iter().copied().filter(|&c| c != '\0').collect();
        }
        let end = row
            .iter()
            .rposition(|&c| c != ' ' && c != '\0')
            .map(|i| i + 1)
            .unwrap_or(0);
        row[..end].iter().copied().filter(|&c| c != '\0').collect()
    }

    fn row_end(&self, y: usize) -> Option<usize> {
        self.grid
            .get(y)?
            .iter()
            .rposition(|&c| c != ' ' && c != '\0')
    }

    fn row_has_text(&self, y: usize) -> bool {
        self.row_end(y).is_some()
    }

    fn last_text_row(&self) -> Option<usize> {
        (0..self.rows).rev().find(|&y| self.row_has_text(y))
    }

    fn push_taken(&mut self, line: TakenLine) {
        if self.taken.len() >= MAX_TAKEN_LINES {
            self.truncated = true;
            return;
        }
        self.taken.push(line);
    }

    fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let text = self.pending.concat().trim_end_matches(' ').to_string();
        if text.is_empty() {
            self.push_taken(TakenLine {
                time: None,
                text: String::new(),
                alt_until: None,
            });
        } else {
            let when = self
                .pending_times
                .iter()
                .copied()
                .fold(None::<f64>, |acc, t| Some(acc.map_or(t, |a| a.max(t))))
                .unwrap_or(self.now);
            self.push_taken(TakenLine {
                time: Some(when),
                text,
                alt_until: None,
            });
        }
        self.pending.clear();
        self.pending_times.clear();
    }

    fn take_row(&mut self, y: usize) {
        if self.alternate || self.spent.contains(&y) {
            return;
        }
        if !self.wrapped.contains(&y) {
            self.flush_pending();
        }
        let next_wrapped = self.wrapped.contains(&(y + 1));
        self.pending.push(self.row_text(y, next_wrapped));
        if let Some(t) = self.times.get(y).copied().flatten() {
            self.pending_times.push(t);
        }
    }

    fn take_rows(&mut self, count: usize) {
        let Some(last) = self.last_text_row() else {
            return;
        };
        for y in 0..count.min(last + 1) {
            self.take_row(y);
        }
    }

    fn take_and_clear(&mut self, count: usize) {
        for y in 0..count.min(self.rows) {
            self.take_row(y);
        }
        self.flush_pending();
        for y in 0..count.min(self.rows) {
            self.grid[y].fill(' ');
            self.times[y] = None;
            self.wrapped.remove(&y);
            self.spent.insert(y);
        }
        self.wrapped.remove(&count);
    }

    fn scroll_up(&mut self, top: usize, bottom: usize, count: usize) {
        if top > bottom || bottom >= self.rows {
            return;
        }
        let region_len = bottom - top + 1;
        let count = count.min(region_len);
        if count == 0 {
            return;
        }
        if top == 0 {
            for y in 0..count {
                self.take_row(y);
            }
        }
        if top == 0 && bottom + 1 == self.rows {
            // O(count) VecDeque pop/push without cloning rows.
            for _ in 0..count {
                let mut recycled = self
                    .grid
                    .pop_front()
                    .unwrap_or_else(|| vec![' '; self.cols]);
                recycled.fill(' ');
                self.grid.push_back(recycled);
                self.times.pop_front();
                self.times.push_back(None);
            }
        } else {
            // Bounded O(region_len) swap rotation inside sub-region (safe when count == region_len).
            for y in top..(bottom + 1 - count) {
                self.grid.swap(y, y + count);
                self.times.swap(y, y + count);
            }
            for y in (bottom + 1 - count)..=bottom {
                self.grid[y].fill(' ');
                self.times[y] = None;
            }
        }

        let shift_set = |set: &BTreeSet<usize>| -> BTreeSet<usize> {
            set.iter()
                .filter_map(|&y| {
                    if y < top || y > bottom {
                        Some(y)
                    } else if y >= top + count {
                        Some(y - count)
                    } else {
                        None
                    }
                })
                .collect()
        };
        self.wrapped = shift_set(&self.wrapped);
        self.spent = shift_set(&self.spent);
        if top != 0 {
            self.wrapped.remove(&top);
        }
        self.wrapped.remove(&(bottom + 1));
    }

    fn scroll_down(&mut self, top: usize, bottom: usize, count: usize) {
        if top > bottom || bottom >= self.rows {
            return;
        }
        let region_len = bottom - top + 1;
        let count = count.min(region_len);
        if count == 0 {
            return;
        }
        if top == 0 && bottom + 1 == self.rows {
            for _ in 0..count {
                let mut recycled = self.grid.pop_back().unwrap_or_else(|| vec![' '; self.cols]);
                recycled.fill(' ');
                self.grid.push_front(recycled);
                self.times.pop_back();
                self.times.push_front(None);
            }
        } else {
            for y in (top + count..=bottom).rev() {
                self.grid.swap(y, y - count);
                self.times.swap(y, y - count);
            }
            for y in top..(top + count) {
                self.grid[y].fill(' ');
                self.times[y] = None;
            }
        }

        let shift_set = |set: &BTreeSet<usize>| -> BTreeSet<usize> {
            set.iter()
                .filter_map(|&y| {
                    if y < top || y > bottom {
                        Some(y)
                    } else if y + count <= bottom {
                        Some(y + count)
                    } else {
                        None
                    }
                })
                .collect()
        };
        self.wrapped = shift_set(&self.wrapped);
        self.spent = shift_set(&self.spent);
        self.wrapped.remove(&(top + count));
        self.wrapped.remove(&(bottom + 1));
    }

    fn newline(&mut self, from_wrap: bool) {
        if self.cursor_y == self.margin_bottom {
            self.scroll_up(self.margin_top, self.margin_bottom, 1);
        } else if self.cursor_y + 1 < self.rows {
            self.cursor_y += 1;
        }
        self.spent.remove(&self.cursor_y);
        if from_wrap {
            self.wrapped.insert(self.cursor_y);
            self.times[self.cursor_y] = Some(self.now);
        }
    }

    /// Mirrors `pwn-broker/src/pwn_broker/casttext.py::_TextScreen.resize`:
    /// before narrowing columns, captures rows that would lose text so content is never truncated.
    fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.clamp(1, MAX_SIZE);
        let new_rows = new_rows.clamp(1, MAX_SIZE);
        if new_cols < self.cols && !self.alternate {
            if let Some(mut last) = (0..self.rows)
                .rev()
                .find(|&y| self.row_end(y).is_some_and(|end| end >= new_cols))
            {
                while last + 1 < self.rows && self.wrapped.contains(&(last + 1)) {
                    last += 1;
                }
                self.take_and_clear(last + 1);
            }
        }
        if new_rows < self.rows && !self.alternate {
            let drop = self.rows - new_rows;
            self.take_rows(drop);
            for _ in 0..drop {
                self.grid.pop_front();
                self.times.pop_front();
            }
            self.cursor_y = self.cursor_y.saturating_sub(drop);
            self.wrapped = self
                .wrapped
                .iter()
                .filter_map(|&y| y.checked_sub(drop))
                .collect();
            self.spent = self
                .spent
                .iter()
                .filter_map(|&y| y.checked_sub(drop))
                .collect();
        } else if new_rows < self.rows {
            self.grid.truncate(new_rows);
            self.times.truncate(new_rows);
        } else if new_rows > self.rows {
            for _ in self.rows..new_rows {
                self.grid.push_back(vec![' '; new_cols]);
                self.times.push_back(None);
            }
        }
        for row in &mut self.grid {
            row.resize(new_cols, ' ');
        }
        self.cols = new_cols;
        self.rows = new_rows;
        self.margin_top = 0;
        self.margin_bottom = new_rows - 1;
        self.cursor_x = self.cursor_x.min(new_cols - 1);
        self.cursor_y = self.cursor_y.min(new_rows - 1);
    }

    fn enter_alternate(&mut self) {
        if self.alternate {
            return;
        }
        let y = self.cursor_y;
        let take_n = if self.row_has_text(y) { y + 1 } else { y };
        self.take_and_clear(take_n);
        self.saved_main = Some(SavedMain {
            grid: std::mem::replace(
                &mut self.grid,
                VecDeque::from(vec![vec![' '; self.cols]; self.rows]),
            ),
            times: std::mem::replace(&mut self.times, VecDeque::from(vec![None; self.rows])),
            wrapped: std::mem::take(&mut self.wrapped),
            spent: std::mem::take(&mut self.spent),
            cursor: (self.cursor_x, self.cursor_y),
            rows: self.rows,
            cols: self.cols,
        });
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.alternate = true;
        self.alt_since = self.now;
    }

    fn leave_alternate(&mut self, until: f64) {
        if !self.alternate {
            return;
        }
        self.alternate = false;
        if let Some(saved) = self.saved_main.take() {
            let cur_cols = self.cols;
            let cur_rows = self.rows;
            self.grid = saved.grid;
            self.times = saved.times;
            self.wrapped = saved.wrapped;
            self.spent = saved.spent;
            self.cursor_x = saved.cursor.0;
            self.cursor_y = saved.cursor.1;
            self.cols = saved.cols;
            self.rows = saved.rows;
            if cur_cols != self.cols || cur_rows != self.rows {
                self.resize(cur_cols, cur_rows);
            }
        }
        self.flush_pending();
        self.push_taken(TakenLine {
            time: Some(self.alt_since),
            text: String::new(),
            alt_until: Some(until),
        });
    }

    fn finish(mut self, last_elapsed: f64) -> (Vec<TakenLine>, bool) {
        if self.alternate {
            self.leave_alternate(last_elapsed);
        }
        self.take_rows(self.rows);
        self.flush_pending();
        (self.taken, self.truncated)
    }
}

impl Perform for TextScreen {
    fn print(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        // Combining diacritics and zero-width marks must not advance the cursor or overwrite cells.
        if is_zero_width_mark(c) {
            return;
        }
        let width = if is_wide_cjk(c) { 2 } else { 1 };
        if self.cursor_x + width > self.cols {
            self.cursor_x = 0;
            self.newline(true);
        }
        self.spent.remove(&self.cursor_y);
        self.times[self.cursor_y] = Some(self.now);
        self.grid[self.cursor_y][self.cursor_x] = c;
        if width == 2 && self.cursor_x + 1 < self.cols {
            self.grid[self.cursor_y][self.cursor_x + 1] = '\0';
        }
        self.cursor_x += width;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x08 => self.cursor_x = self.cursor_x.saturating_sub(1),
            0x09 => {
                let next = ((self.cursor_x / 8) + 1) * 8;
                self.cursor_x = next.min(self.cols - 1);
            }
            0x0A..=0x0C => {
                self.newline(false);
            }
            0x0D => self.cursor_x = 0,
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        // Only the last letter is shared with the sequences below: `CSI > 1 u` sets a keyboard mode.
        if !matches!(intermediates, [] | [b'?']) {
            return;
        }
        let p = |idx: usize, default: usize| -> usize {
            params
                .iter()
                .nth(idx)
                .and_then(|s| s.first().copied())
                .map(|v| if v == 0 { default } else { v as usize })
                .unwrap_or(default)
        };
        // With a `?` the window knows only `h` and `l`, which switch modes. `CSI ? 1;1;0 S` asks for a
        // size, and `CSI ? K` leaves the text on screen.
        let private = intermediates.first() == Some(&b'?');
        if private && !matches!(action, 'h' | 'l') {
            return;
        }

        match action {
            'A' => self.cursor_y = self.cursor_y.saturating_sub(p(0, 1).min(self.rows)),
            'B' | 'e' => {
                self.cursor_y = (self.cursor_y + p(0, 1).min(self.rows)).min(self.rows - 1)
            }
            'C' | 'a' => {
                self.cursor_x = (self.cursor_x + p(0, 1).min(self.cols)).min(self.cols - 1)
            }
            'D' => self.cursor_x = self.cursor_x.saturating_sub(p(0, 1).min(self.cols)),
            'E' => {
                self.cursor_y = (self.cursor_y + p(0, 1).min(self.rows)).min(self.rows - 1);
                self.cursor_x = 0;
            }
            'F' => {
                self.cursor_y = self.cursor_y.saturating_sub(p(0, 1).min(self.rows));
                self.cursor_x = 0;
            }
            'G' | '`' => self.cursor_x = p(0, 1).saturating_sub(1).min(self.cols - 1),
            'd' => self.cursor_y = p(0, 1).saturating_sub(1).min(self.rows - 1),
            'H' | 'f' => {
                self.cursor_y = p(0, 1).saturating_sub(1).min(self.rows - 1);
                self.cursor_x = p(1, 1).saturating_sub(1).min(self.cols - 1);
            }
            'J' => {
                let mode = params
                    .iter()
                    .next()
                    .and_then(|s| s.first().copied())
                    .unwrap_or(0);
                match mode {
                    2 | 3 => {
                        self.take_rows(self.rows);
                        self.flush_pending();
                        for row in &mut self.grid {
                            row.fill(' ');
                        }
                        for t in &mut self.times {
                            *t = None;
                        }
                        self.wrapped.clear();
                        self.spent.clear();
                    }
                    0 => {
                        let y = self.cursor_y;
                        let x = self.cursor_x.min(self.cols);
                        for cell in &mut self.grid[y][x..] {
                            *cell = ' ';
                        }
                        for r in (y + 1)..self.rows {
                            self.grid[r].fill(' ');
                            self.times[r] = None;
                            self.wrapped.remove(&r);
                        }
                    }
                    1 => {
                        let y = self.cursor_y;
                        let x = (self.cursor_x + 1).min(self.cols);
                        for cell in &mut self.grid[y][..x] {
                            *cell = ' ';
                        }
                        for r in 0..y {
                            self.grid[r].fill(' ');
                            self.times[r] = None;
                            self.wrapped.remove(&r);
                        }
                    }
                    _ => {}
                }
            }
            'K' => {
                let mode = params
                    .iter()
                    .next()
                    .and_then(|s| s.first().copied())
                    .unwrap_or(0);
                let y = self.cursor_y;
                match mode {
                    0 => {
                        if self.cursor_x == 0 {
                            self.wrapped.remove(&y);
                        }
                        let x = self.cursor_x.min(self.cols);
                        for cell in &mut self.grid[y][x..] {
                            *cell = ' ';
                        }
                    }
                    1 => {
                        let x = (self.cursor_x + 1).min(self.cols);
                        for cell in &mut self.grid[y][..x] {
                            *cell = ' ';
                        }
                    }
                    2 => {
                        self.wrapped.remove(&y);
                        self.grid[y].fill(' ');
                    }
                    _ => {}
                }
            }
            'X' => {
                let n = p(0, 1).min(self.cols);
                let y = self.cursor_y;
                let start = self.cursor_x.min(self.cols);
                let end = (start + n).min(self.cols);
                for cell in &mut self.grid[y][start..end] {
                    *cell = ' ';
                }
            }
            'P' => {
                let n = p(0, 1).min(self.cols);
                let y = self.cursor_y;
                let x = self.cursor_x.min(self.cols);
                let end = (x + n).min(self.cols);
                self.grid[y].drain(x..end);
                self.grid[y].resize(self.cols, ' ');
            }
            '@' => {
                let n = p(0, 1).min(self.cols);
                let y = self.cursor_y;
                let x = self.cursor_x.min(self.cols);
                let insert_n = n.min(self.cols.saturating_sub(x));
                for _ in 0..insert_n {
                    self.grid[y].insert(x, ' ');
                }
                self.grid[y].truncate(self.cols);
            }
            'L' => {
                if self.cursor_y >= self.margin_top && self.cursor_y <= self.margin_bottom {
                    self.scroll_down(self.cursor_y, self.margin_bottom, p(0, 1));
                }
            }
            'M' => {
                if self.cursor_y >= self.margin_top && self.cursor_y <= self.margin_bottom {
                    self.scroll_up(self.cursor_y, self.margin_bottom, p(0, 1));
                }
            }
            'S' => self.scroll_up(self.margin_top, self.margin_bottom, p(0, 1)),
            'T' => self.scroll_down(self.margin_top, self.margin_bottom, p(0, 1)),
            'r' => {
                let top = p(0, 1).saturating_sub(1).min(self.rows - 1);
                let bottom = p(1, self.rows).saturating_sub(1).min(self.rows - 1);
                if top < bottom {
                    self.margin_top = top;
                    self.margin_bottom = bottom;
                    self.cursor_x = 0;
                    self.cursor_y = 0;
                }
            }
            's' => self.saved_cursor = (self.cursor_x, self.cursor_y),
            'u' => {
                self.cursor_x = self.saved_cursor.0.min(self.cols - 1);
                self.cursor_y = self.saved_cursor.1.min(self.rows - 1);
            }
            'h' if private => {
                for sub in params.iter() {
                    if let Some(&mode) = sub.first() {
                        if matches!(mode, 1049 | 1047 | 47) {
                            self.enter_alternate();
                        }
                    }
                }
            }
            'l' if private => {
                for sub in params.iter() {
                    if let Some(&mode) = sub.first() {
                        if matches!(mode, 1049 | 1047 | 47) {
                            self.leave_alternate(self.now);
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], _ignore: bool, byte: u8) {
        if !intermediates.is_empty() {
            return;
        }
        match byte {
            b'7' => self.saved_cursor = (self.cursor_x, self.cursor_y),
            b'8' => {
                self.cursor_x = self.saved_cursor.0.min(self.cols - 1);
                self.cursor_y = self.saved_cursor.1.min(self.rows - 1);
            }
            b'D' => self.newline(false),
            b'M' => {
                if self.cursor_y == self.margin_top {
                    self.scroll_down(self.margin_top, self.margin_bottom, 1);
                } else {
                    self.cursor_y = self.cursor_y.saturating_sub(1);
                }
            }
            b'c' => {
                self.take_rows(self.rows);
                self.flush_pending();
                for row in &mut self.grid {
                    row.fill(' ');
                }
                for t in &mut self.times {
                    *t = None;
                }
                self.wrapped.clear();
                self.spent.clear();
                self.cursor_x = 0;
                self.cursor_y = 0;
            }
            _ => {}
        }
    }
}

/// Read an asciicast v3 `.cast` file and write its `.txt` companion WITHOUT overwriting an
/// existing file or following symlinks (used by automatic recording teardown and non-`--force` CLI).
pub fn write_text_copy_exclusive(
    cast_path: &Path,
    box_name: &str,
    box_id: &str,
    target: &str,
) -> Result<PathBuf, CastTextError> {
    let out_path = cast_path.with_extension("txt");
    let text = render_text_copy(cast_path, box_name, box_id, target)?;
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&out_path).map_err(|source| CastTextError::Io {
        path: out_path.clone(),
        source,
    })?;
    if let Err(source) = file.write_all(text.as_bytes()).and_then(|()| file.flush()) {
        drop(file);
        let _ = fs::remove_file(&out_path);
        return Err(CastTextError::Io {
            path: out_path,
            source,
        });
    }
    Ok(out_path)
}

/// Read an asciicast v3 `.cast` file and safely write (or overwrite) its `pwn-broker`-compatible `.txt` companion.
pub fn write_text_copy(
    cast_path: &Path,
    box_name: &str,
    box_id: &str,
    target: &str,
) -> Result<PathBuf, CastTextError> {
    let out_path = cast_path.with_extension("txt");
    if let Ok(meta) = fs::symlink_metadata(&out_path) {
        if !meta.file_type().is_file() {
            return Err(CastTextError::InvalidHeader {
                path: out_path,
                reason: "destination transcript path is a symlink or non-regular file".into(),
            });
        }
    }
    let text = render_text_copy(cast_path, box_name, box_id, target)?;
    let parent = out_path.parent().unwrap_or_else(|| Path::new("."));
    let (tmp_path, mut tmp_file) =
        create_exclusive_temp_file(parent, "casttext").map_err(|source| CastTextError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    if let Err(source) = tmp_file
        .write_all(text.as_bytes())
        .and_then(|()| tmp_file.flush())
    {
        drop(tmp_file);
        let _ = fs::remove_file(&tmp_path);
        return Err(CastTextError::Io {
            path: tmp_path,
            source,
        });
    }
    drop(tmp_file);
    if let Err(source) = fs::rename(&tmp_path, &out_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(CastTextError::Io {
            path: out_path,
            source,
        });
    }
    Ok(out_path)
}

/// Read one newline-terminated line bounded to `MAX_LINE_BYTES`.
fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    cast_path: &Path,
) -> Result<usize, CastTextError> {
    buf.clear();
    let n = reader
        .take((MAX_LINE_BYTES + 1) as u64)
        .read_until(b'\n', buf)
        .map_err(|source| CastTextError::Io {
            path: cast_path.to_path_buf(),
            source,
        })?;
    if n > MAX_LINE_BYTES {
        return Err(CastTextError::LimitExceeded {
            path: cast_path.to_path_buf(),
            reason: format!("line exceeds {} MiB limit", MAX_LINE_BYTES / (1024 * 1024)),
        });
    }
    Ok(n)
}

/// Render the full plain-text content for `cast_path` into a String.
pub fn render_text_copy(
    cast_path: &Path,
    box_name: &str,
    box_id: &str,
    target: &str,
) -> Result<String, CastTextError> {
    let deadline = Instant::now() + RENDER_DEADLINE;
    let file = File::open(cast_path).map_err(|source| CastTextError::Io {
        path: cast_path.to_path_buf(),
        source,
    })?;
    let mut reader = BufReader::new(file);
    let mut raw_line = Vec::new();
    read_bounded_line(&mut reader, &mut raw_line, cast_path)?;
    let first_line = String::from_utf8_lossy(&raw_line).into_owned();
    let header = parse_header(cast_path, &first_line)?;

    let mut screen = TextScreen::new(header.cols, header.rows);
    let mut parser: Parser = Parser::new();
    let mut elapsed = 0.0f64;
    let mut events_seen = 0u64;

    loop {
        if events_seen.is_multiple_of(64) && Instant::now() > deadline {
            return Err(CastTextError::LimitExceeded {
                path: cast_path.to_path_buf(),
                reason: "transcript render exceeded time budget".into(),
            });
        }
        let n = read_bounded_line(&mut reader, &mut raw_line, cast_path)?;
        if n == 0 {
            break;
        }
        if !raw_line.ends_with(b"\n") {
            break; // incomplete tail line while recording is still active
        }
        let line = String::from_utf8_lossy(&raw_line);
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Ok(arr) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let Some(items) = arr.as_array() else {
            continue;
        };
        if items.len() != 3 {
            continue;
        }
        let Some(interval) = items[0].as_f64() else {
            continue;
        };
        let Some(code) = items[1].as_str() else {
            continue;
        };
        let Some(data) = items[2].as_str() else {
            continue;
        };
        if !interval.is_finite() || interval < 0.0 {
            continue;
        }
        // Clamp elapsed time to a safe finite ceiling (~1000 years) so crafted intervals like 1e308 never overflow.
        const MAX_ELAPSED_SECS: f64 = 3.15e10;
        elapsed = (elapsed + interval).min(MAX_ELAPSED_SECS);
        screen.now = elapsed;
        events_seen += 1;

        if code == "o" {
            for chunk in data.as_bytes().chunks(4096) {
                if Instant::now() > deadline {
                    return Err(CastTextError::LimitExceeded {
                        path: cast_path.to_path_buf(),
                        reason: "transcript render exceeded time budget".into(),
                    });
                }
                parser.advance(&mut screen, chunk);
            }
        } else if code == "r" {
            if let Some((c, r)) = parse_resize(data) {
                screen.resize(c, r);
            }
        }
    }

    let (taken, truncated) = screen.finish(elapsed);
    let cast_name = cast_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "recording.cast".to_string());
    let started_str = header
        .timestamp
        .and_then(|ts| Local.timestamp_opt(ts, 0).earliest())
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let mut out = String::new();
    out.push_str(&format!("box      {box_name}  {box_id}\n"));
    out.push_str(&format!("target   {target}\n"));
    out.push_str(&format!("started  {started_str}\n"));
    out.push_str(&format!("cast     {cast_name}\n\n"));

    let mut last_date: Option<NaiveDate> = header
        .timestamp
        .and_then(|ts| Local.timestamp_opt(ts, 0).earliest())
        .map(|dt| dt.date_naive());

    for row in taken {
        let Some(t) = row.time else {
            out.push('\n');
            continue;
        };
        if let Some(day) = date_of(header.timestamp, t) {
            if last_date.is_some_and(|prev| day > prev) {
                out.push_str(&format!("---- {} ----\n", day.format("%Y-%m-%d")));
                last_date = Some(day);
            }
        }
        let stamp = time_of(header.timestamp, t);
        if let Some(until) = row.alt_until {
            let until_str = time_of(header.timestamp, until);
            out.push_str(&format!(
                "{stamp}  [full-screen program until {until_str}, see the cast]\n"
            ));
        } else {
            out.push_str(&format!("{stamp}  {}\n", row.text));
        }
    }
    if truncated {
        out.push_str("[transcript truncated at safety line limit; replay plays the cast]\n");
    }

    Ok(out)
}

fn parse_header(path: &Path, first_line: &str) -> Result<CastHeader, CastTextError> {
    let val: serde_json::Value =
        serde_json::from_str(first_line).map_err(|_| CastTextError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "first line is not JSON".into(),
        })?;
    if val.get("version").and_then(|v| v.as_u64()) != Some(3) {
        return Err(CastTextError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "expected asciicast version 3".into(),
        });
    }
    let term = val
        .get("term")
        .ok_or_else(|| CastTextError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "header has no term object".into(),
        })?;
    let cols = term
        .get("cols")
        .and_then(|v| v.as_u64())
        .filter(|&v| (1..=MAX_SIZE as u64).contains(&v))
        .ok_or_else(|| CastTextError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "missing or out-of-range term.cols".into(),
        })? as usize;
    let rows = term
        .get("rows")
        .and_then(|v| v.as_u64())
        .filter(|&v| (1..=MAX_SIZE as u64).contains(&v))
        .ok_or_else(|| CastTextError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "missing or out-of-range term.rows".into(),
        })? as usize;
    let timestamp = val.get("timestamp").and_then(|v| v.as_i64());
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok(CastHeader {
        cols,
        rows,
        timestamp,
        title,
    })
}

fn parse_resize(data: &str) -> Option<(usize, usize)> {
    let (c, r) = data.split_once('x')?;
    let cols: usize = c.parse().ok()?;
    let rows: usize = r.parse().ok()?;
    if (1..=MAX_SIZE).contains(&cols) && (1..=MAX_SIZE).contains(&rows) {
        Some((cols, rows))
    } else {
        None
    }
}

/// Parse `(box_name, target, box_id)` from the asciicast v3 header title (`"<box> <target> [box_id]"`).
pub fn infer_cast_metadata(cast_path: &Path) -> Option<(String, String, String)> {
    let file = File::open(cast_path).ok()?;
    let mut reader = BufReader::new(file);
    let mut raw_line = Vec::new();
    read_bounded_line(&mut reader, &mut raw_line, cast_path).ok()?;
    let first_line = String::from_utf8_lossy(&raw_line);
    let header = parse_header(cast_path, &first_line).ok()?;
    let parts: Vec<&str> = header.title.split_whitespace().collect();
    if parts.len() >= 2 {
        let box_name = parts[0].to_string();
        let target = parts[1].to_string();
        let box_id = parts.get(2).copied().unwrap_or("").to_string();
        Some((box_name, target, box_id))
    } else {
        None
    }
}

fn is_zero_width_mark(c: char) -> bool {
    matches!(
        c,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
            | '\u{200B}'..='\u{200F}'
            | '\u{FE00}'..='\u{FE0F}'
    )
}

fn is_wide_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
    )
}

fn safe_add_timestamp(base: i64, elapsed: f64) -> Option<i64> {
    if !elapsed.is_finite() || elapsed < 0.0 || elapsed > 3.15e10 {
        return None;
    }
    base.checked_add(elapsed as i64)
}

fn date_of(base_ts: Option<i64>, elapsed: f64) -> Option<NaiveDate> {
    let ts = safe_add_timestamp(base_ts?, elapsed)?;
    let dt: DateTime<Local> = Local.timestamp_opt(ts, 0).earliest()?;
    Some(dt.date_naive())
}

fn time_of(base_ts: Option<i64>, elapsed: f64) -> String {
    if let Some(base) = base_ts {
        if let Some(ts) = safe_add_timestamp(base, elapsed) {
            if let Some(dt) = Local.timestamp_opt(ts, 0).earliest() {
                return dt.format("%H:%M:%S").to_string();
            }
        }
    }
    let secs = if elapsed.is_finite() && elapsed >= 0.0 {
        elapsed.min(3.15e10) as u64
    } else {
        0
    };
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::cast::CastWriter;
    use tempfile::TempDir;

    #[test]
    fn renders_pwn_broker_compatible_timed_text_copy() {
        let tmp = TempDir::new().unwrap();
        let cast = tmp.path().join("2026-12-17_0532.cast");
        let mut w =
            CastWriter::create(cast.clone(), 80, 24, "forest dc01 box-1", Local::now()).unwrap();
        w.write_output(b"\x1b[32m$ nmap -sV 10.10.10.161\x1b[0m\r\n")
            .unwrap();
        w.write_output(b"445/tcp open microsoft-ds\r\n").unwrap();
        w.write_output(b"\x1b[?1049hVIM SCREEN\x1b[?1049l").unwrap();
        w.write_output(b"done\r\n").unwrap();
        w.finish().unwrap();

        let txt = write_text_copy(&cast, "forest", "box-1", "dc01").unwrap();
        let rendered = fs::read_to_string(&txt).unwrap();
        assert!(rendered.contains("box      forest  box-1\n"));
        assert!(rendered.contains("target   dc01\n"));
        assert!(rendered.contains("cast     2026-12-17_0532.cast\n"));
        assert!(rendered.contains("$ nmap -sV 10.10.10.161"));
        assert!(rendered.contains("445/tcp open microsoft-ds"));
        assert!(rendered.contains("[full-screen program until "));
        assert!(rendered.contains("done"));
    }

    #[test]
    fn narrowing_resize_preserves_full_line_content() {
        let tmp = TempDir::new().unwrap();
        let cast = tmp.path().join("resize.cast");
        let mut w = CastWriter::create(cast.clone(), 10, 5, "forest dc01", Local::now()).unwrap();
        w.write_output(b"abcdefghij").unwrap();
        w.write_resize(5, 5).unwrap();
        w.write_output(b"after\r\n").unwrap();
        w.finish().unwrap();

        let rendered = render_text_copy(&cast, "forest", "box-1", "dc01").unwrap();
        assert!(
            rendered.contains("abcdefghij"),
            "expected full line preserved on narrow resize, got:\n{rendered}"
        );
        assert!(rendered.contains("after"));
    }

    #[test]
    fn huge_csi_scroll_count_is_bounded_and_fast() {
        let tmp = TempDir::new().unwrap();
        let cast = tmp.path().join("scroll.cast");
        let mut w = CastWriter::create(cast.clone(), 80, 24, "forest dc01", Local::now()).unwrap();
        w.write_output(b"hello\r\n\x1b[999999S\x1b[999999Tworld\r\n")
            .unwrap();
        w.finish().unwrap();

        let start = Instant::now();
        let rendered = render_text_copy(&cast, "forest", "box-1", "dc01").unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
        assert!(rendered.contains("hello"));
        assert!(rendered.contains("world"));
    }

    /// The lines a transcript gets from `output` on a screen of this size.
    fn replay(cols: usize, rows: usize, output: &str) -> Vec<String> {
        let mut screen = TextScreen::new(cols, rows);
        Parser::new().advance(&mut screen, output.as_bytes());
        let (taken, _) = screen.finish(0.0);
        taken.into_iter().map(|line| line.text).collect()
    }

    /// The last column holds what the line reads after a shell or a tool has edited it.
    #[test]
    fn edited_lines_read_as_they_did_on_screen() {
        for (what, output, line) in [
            ("typo", "nmpa\x08\x08\x1b[Kap -sV", "nmap -sV"),
            ("progress", " 10%\r 55%\r100%", "100%"),
            ("erased", "scanning...\r\x1b[2Kdone", "done"),
            ("erased start", "abcdef\x1b[3D\x1b[1Kx", "   xef"),
            ("delete", "echo helllo\x1b[3D\x1b[P", "echo hello"),
            ("insert", "echo hllo\x1b[3D\x1b[@e", "echo hello"),
            ("blanked", "secret\x1b[6D\x1b[3X", "   ret"),
            ("column", "abc\x1b[2GX\x1b[10`Y", "aXc      Y"),
            ("moves", "abc\x1b[2D-\x1b[C+", "a-c+"),
            ("tab", "a\tb", "a       b"),
            ("saved", "ab\x1b7cd\x1b8X\x1b[sY\x1b[uZ", "abXZ"),
        ] {
            assert_eq!(replay(40, 4, output), [line], "{what}");
        }
    }

    #[test]
    fn lines_follow_the_cursor_between_rows() {
        for (what, output, lines) in [
            ("up", "one\r\ntwo\x1b[A!", vec!["one!", "two"]),
            ("down", "one\x1b[Btwo", vec!["one", "   two"]),
            ("next", "one\x1b[Etwo\x1b[F1", vec!["1ne", "two"]),
            ("place", "\x1b[2;3Hb\x1b[1da\x1b[Hc", vec!["c  a", "  b"]),
            ("index", "one\x1bDtwo\x1bM!", vec!["one   !", "   two"]),
            ("erase below", "a\r\nb\r\nc\x1b[2;1H\x1b[J", vec!["a"]),
            (
                "erase above",
                "a\r\nb\r\nc\x1b[2H\x1b[1J",
                vec!["", "", "c"],
            ),
            ("new line", "a\r\nb\x1b[H\x1b[Lx", vec!["x", "a", "b"]),
            ("cut line", "a\r\nb\r\nc\x1b[2H\x1b[M", vec!["a", "c"]),
        ] {
            assert_eq!(replay(20, 4, output), lines, "{what}");
        }
    }

    #[test]
    fn clearing_the_screen_keeps_what_was_on_it() {
        for clear in ["\x1b[2J\x1b[H", "\x1b[H\x1b[3J", "\x1bc"] {
            let output = format!("creds: admin\r\nmore{clear}next");
            assert_eq!(replay(20, 4, &output), ["creds: admin", "more", "next"]);
        }
        let status_line = "\x1b[1;3ra\r\nb\r\nc\r\nd\x1b[4Hstatus";
        assert_eq!(replay(20, 4, status_line), ["a", "b", "c", "d", "status"]);
    }

    /// `CSI u` puts the cursor back where it was saved. With one of `< = > ?` in front it switches
    /// the keyboard mode, which fish, Neovim and others do at every prompt.
    #[test]
    fn keyboard_mode_switches_do_not_move_the_cursor() {
        for switch in ["\x1b[>1u", "\x1b[<u", "\x1b[<1u", "\x1b[=5u", "\x1b[?u"] {
            let output = format!("first\r\n$ {switch}ls");
            assert_eq!(replay(20, 4, &output), ["first", "$ ls"], "{switch:?}");
        }
        // The same goes for the other sequences that only share their last letter with one we know.
        for other in [
            "\x1b[>0;1s",
            "\x1b[>2T",
            "\x1b[3 @",
            "\x1b[1;1;2;2$r",
            "\x1b[?1;1;0S",
            "\x1b[?1A",
            "\x1b[?2@",
            "\x1b[?1T",
            "\x1b[?s",
            "\x1b[?2J",
            "\x1b[?K",
            "\x1b[?1;2r",
            "\x1b#8",
        ] {
            let output = format!("first\r\n$ {other}ls");
            assert_eq!(replay(20, 4, &output), ["first", "$ ls"], "{other:?}");
            // Nor do they erase or push along the text after the cursor.
            let output = format!("first\r\n$ cat notes\r$ {other}ls");
            assert_eq!(
                replay(20, 4, &output),
                ["first", "$ lst notes"],
                "{other:?}"
            );
        }
        // A saved place shows only when the cursor goes back to it.
        let output = "ab\x1b[s cd\x1b[?s ef\x1b[uX";
        assert_eq!(replay(20, 4, output), ["abXcd ef"]);
    }

    /// The text comes from the machine on the other end, and a panic would close every tab.
    #[test]
    fn no_output_can_crash_the_transcript() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        const FINAL: &[u8] = b"ABCDEFGHJKLMPSTX@`adefhlrsu";
        const TEXT: [&str; 6] = ["a", "word ", "\u{6f22}", "e\u{301}", "\t", "long text "];
        const ESC: [&str; 6] = ["7", "8", "D", "M", "c", "#8"];
        const MODE: [&str; 4] = ["?1049h", "?1049l", "?47h", "?47l"];
        for _ in 0..400 {
            let mut screen = TextScreen::new(1 + next(12), 1 + next(6));
            let mut parser: Parser = Parser::new();
            for _ in 0..200 {
                let piece = match next(8) {
                    0 | 1 => TEXT[next(6)].to_string(),
                    2 => ["\r", "\n", "\x08", "\r\n"][next(4)].to_string(),
                    3 => format!("\x1b{}", ESC[next(6)]),
                    4 => format!("\x1b[{}", MODE[next(4)]),
                    5 => {
                        screen.resize(1 + next(12), 1 + next(6));
                        continue;
                    }
                    _ => {
                        let n = [0, 1, 2, 5, 7, 65535][next(6)];
                        let m = [0, 1, 3, 6, 12, 65535][next(6)];
                        format!("\x1b[{n};{m}{}", FINAL[next(FINAL.len())] as char)
                    }
                };
                parser.advance(&mut screen, piece.as_bytes());
                assert_eq!(screen.grid.len(), screen.rows);
                assert!(screen.grid.iter().all(|row| row.len() == screen.cols));
            }
            screen.finish(1.0);
        }
    }

    fn render(cast: &str) -> Result<String, CastTextError> {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("a.cast");
        fs::write(&path, cast).unwrap();
        render_text_copy(&path, "forest", "box-1", "dc01")
    }

    #[test]
    fn a_damaged_recording_keeps_its_good_lines() {
        let text = render(concat!(
            "{\"version\":3,\"term\":{\"cols\":40,\"rows\":10}}\n",
            "[1, \"o\", \"one\\r\\n\"]\n",
            "\n# comment\nnot json\n{}\n[1, \"o\"]\n[\"1\", \"o\", \"x\"]\n[1, 2, \"x\"]\n",
            "[1, \"o\", 5]\n[-1, \"o\", \"x\"]\n[1, \"i\", \"typed\"]\n[0, \"r\", \"0x9999\"]\n",
            "[3661.5, \"o\", \"two\\r\\n\"]\n",
            "[1, \"o\", \"cut off",
        ))
        .unwrap();
        let (header, lines) = text.split_once("\n\n").unwrap();
        assert!(header.contains("started  unknown\n"), "{header}");
        assert_eq!(lines, "00:00:01  one\n01:01:03  two\n");
    }

    #[test]
    fn a_file_that_is_no_recording_is_refused() {
        for (header, reason) in [
            ("", "not JSON"),
            ("hello", "not JSON"),
            ("{\"version\":2,\"width\":80,\"height\":24}", "version 3"),
            ("{\"version\":3}", "no term"),
            ("{\"version\":3,\"term\":{\"cols\":0,\"rows\":5}}", "cols"),
            (
                "{\"version\":3,\"term\":{\"cols\":5,\"rows\":1001}}",
                "rows",
            ),
        ] {
            let err = render(&format!("{header}\n")).unwrap_err().to_string();
            assert!(err.contains(reason), "{header}: {err}");
        }
        let long = format!("{}\n", "a".repeat(MAX_LINE_BYTES + 1));
        let err = render(&long).unwrap_err();
        assert!(matches!(err, CastTextError::LimitExceeded { .. }), "{err}");
    }
}
