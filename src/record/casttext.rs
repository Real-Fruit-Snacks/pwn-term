//! `pwn-broker`-compatible timed plain-text transcript renderer (`casttext.py` contract).
//!
//! Replays an asciicast v3 `.cast` file through a VT state machine (`vte::Parser`) and writes
//! a sibling `<name>.txt` file with exact `pwn-broker` header fields, per-line timestamps
//! (`HH:MM:SS  <line>`), day-rollover dividers (`---- YYYY-MM-DD ----`), and alternate-screen
//! markers (`[full-screen program until HH:MM:SS, see the cast]`).

use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use alacritty_terminal::vte::{Params, Parser, Perform};
use chrono::{DateTime, Local, NaiveDate, TimeZone};
use thiserror::Error;

const MAX_SIZE: usize = 1000;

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

/// Lightweight VT screen specifically for timed plain-text line extraction.
/// Mirrors `pwn-broker/src/pwn_broker/casttext.py::_TextScreen`.
struct TextScreen {
    cols: usize,
    rows: usize,
    grid: Vec<Vec<char>>,
    times: Vec<Option<f64>>,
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
}

struct SavedMain {
    grid: Vec<Vec<char>>,
    times: Vec<Option<f64>>,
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
            grid: vec![vec![' '; cols]; rows],
            times: vec![None; rows],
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
        }
    }

    fn row_text(&self, y: usize, full: bool) -> String {
        let Some(row) = self.grid.get(y) else {
            return String::new();
        };
        if full {
            return row.iter().collect();
        }
        let end = row
            .iter()
            .rposition(|&c| c != ' ')
            .map(|i| i + 1)
            .unwrap_or(0);
        row[..end].iter().collect()
    }

    fn row_has_text(&self, y: usize) -> bool {
        self.grid
            .get(y)
            .is_some_and(|r| r.iter().any(|&c| c != ' '))
    }

    fn last_text_row(&self) -> Option<usize> {
        (0..self.rows).rev().find(|&y| self.row_has_text(y))
    }

    fn flush_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let text = self.pending.concat().trim_end_matches(' ').to_string();
        if text.is_empty() {
            self.taken.push(TakenLine {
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
            self.taken.push(TakenLine {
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
        for _ in 0..count {
            if top == 0 {
                self.take_row(0);
            }
            for y in top..bottom {
                self.grid[y] = self.grid[y + 1].clone();
                self.times[y] = self.times[y + 1];
            }
            self.grid[bottom].fill(' ');
            self.times[bottom] = None;

            let move_set = |set: &BTreeSet<usize>| -> BTreeSet<usize> {
                set.iter()
                    .filter_map(|&y| {
                        if y < top || y > bottom {
                            Some(y)
                        } else if y > top {
                            Some(y - 1)
                        } else {
                            None
                        }
                    })
                    .collect()
            };
            self.wrapped = move_set(&self.wrapped);
            self.spent = move_set(&self.spent);
            if top != 0 {
                self.wrapped.remove(&top);
            }
            self.wrapped.remove(&(bottom + 1));
        }
    }

    fn scroll_down(&mut self, top: usize, bottom: usize, count: usize) {
        for _ in 0..count {
            for y in (top + 1..=bottom).rev() {
                self.grid[y] = self.grid[y - 1].clone();
                self.times[y] = self.times[y - 1];
            }
            self.grid[top].fill(' ');
            self.times[top] = None;

            let move_set = |set: &BTreeSet<usize>| -> BTreeSet<usize> {
                set.iter()
                    .filter_map(|&y| {
                        if y < top || y > bottom {
                            Some(y)
                        } else if y < bottom {
                            Some(y + 1)
                        } else {
                            None
                        }
                    })
                    .collect()
            };
            self.wrapped = move_set(&self.wrapped);
            self.spent = move_set(&self.spent);
            self.wrapped.remove(&(top + 1));
            self.wrapped.remove(&(bottom + 1));
        }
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

    fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.clamp(1, MAX_SIZE);
        let new_rows = new_rows.clamp(1, MAX_SIZE);
        if new_rows < self.rows && !self.alternate {
            self.take_rows(self.rows - new_rows);
            let drop = self.rows - new_rows;
            self.grid.drain(0..drop);
            self.times.drain(0..drop);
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
        } else if new_rows > self.rows {
            self.grid.resize(new_rows, vec![' '; new_cols]);
            self.times.resize(new_rows, None);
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
            grid: std::mem::replace(&mut self.grid, vec![vec![' '; self.cols]; self.rows]),
            times: std::mem::replace(&mut self.times, vec![None; self.rows]),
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
        self.taken.push(TakenLine {
            time: Some(self.alt_since),
            text: String::new(),
            alt_until: Some(until),
        });
    }

    fn finish(mut self, last_elapsed: f64) -> Vec<TakenLine> {
        if self.alternate {
            self.leave_alternate(last_elapsed);
        }
        self.take_rows(self.rows);
        self.flush_pending();
        self.taken
    }
}

impl Perform for TextScreen {
    fn print(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if self.cursor_x >= self.cols {
            self.cursor_x = 0;
            self.newline(true);
        }
        self.spent.remove(&self.cursor_y);
        self.times[self.cursor_y] = Some(self.now);
        self.grid[self.cursor_y][self.cursor_x] = c;
        self.cursor_x += 1;
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x08 => self.cursor_x = self.cursor_x.saturating_sub(1), // BS
            0x09 => {
                // TAB
                let next = ((self.cursor_x / 8) + 1) * 8;
                self.cursor_x = next.min(self.cols - 1);
            }
            0x0A..=0x0C => {
                self.newline(false);
            }
            0x0D => self.cursor_x = 0, // CR
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &Params,
        intermediates: &[u8],
        _ignore: bool,
        action: char,
    ) {
        let p = |idx: usize, default: usize| -> usize {
            params
                .iter()
                .nth(idx)
                .and_then(|s| s.first().copied())
                .map(|v| if v == 0 { default } else { v as usize })
                .unwrap_or(default)
        };
        let private = intermediates.first() == Some(&b'?');

        match action {
            'A' => self.cursor_y = self.cursor_y.saturating_sub(p(0, 1)),
            'B' | 'e' => self.cursor_y = (self.cursor_y + p(0, 1)).min(self.rows - 1),
            'C' | 'a' => self.cursor_x = (self.cursor_x + p(0, 1)).min(self.cols - 1),
            'D' => self.cursor_x = self.cursor_x.saturating_sub(p(0, 1)),
            'E' => {
                self.cursor_y = (self.cursor_y + p(0, 1)).min(self.rows - 1);
                self.cursor_x = 0;
            }
            'F' => {
                self.cursor_y = self.cursor_y.saturating_sub(p(0, 1));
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
                        self.times.fill(None);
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
                let n = p(0, 1);
                let y = self.cursor_y;
                let start = self.cursor_x.min(self.cols);
                let end = (start + n).min(self.cols);
                for cell in &mut self.grid[y][start..end] {
                    *cell = ' ';
                }
            }
            'P' => {
                let n = p(0, 1);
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
                for _ in 0..n {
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
            'r' if !private => {
                let top = p(0, 1).saturating_sub(1).min(self.rows - 1);
                let bottom = p(1, self.rows).saturating_sub(1).min(self.rows - 1);
                if top < bottom {
                    self.margin_top = top;
                    self.margin_bottom = bottom;
                    self.cursor_x = 0;
                    self.cursor_y = 0;
                }
            }
            's' if !private => self.saved_cursor = (self.cursor_x, self.cursor_y),
            'u' if !private => {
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

    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, byte: u8) {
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
                self.times.fill(None);
                self.wrapped.clear();
                self.spent.clear();
                self.cursor_x = 0;
                self.cursor_y = 0;
            }
            _ => {}
        }
    }
}

/// Read an asciicast v3 `.cast` file and render its `pwn-broker`-compatible `.txt` companion.
pub fn write_text_copy(
    cast_path: &Path,
    box_name: &str,
    box_id: &str,
    target: &str,
) -> Result<PathBuf, CastTextError> {
    let text = render_text_copy(cast_path, box_name, box_id, target)?;
    let out_path = cast_path.with_extension("txt");
    let tmp_path = cast_path.with_extension("txt.tmp");
    fs::write(&tmp_path, text.as_bytes()).map_err(|source| CastTextError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    fs::rename(&tmp_path, &out_path).map_err(|source| CastTextError::Io {
        path: out_path.clone(),
        source,
    })?;
    Ok(out_path)
}

/// Render the full plain-text content for `cast_path` into a String.
pub fn render_text_copy(
    cast_path: &Path,
    box_name: &str,
    box_id: &str,
    target: &str,
) -> Result<String, CastTextError> {
    let file = File::open(cast_path).map_err(|source| CastTextError::Io {
        path: cast_path.to_path_buf(),
        source,
    })?;
    let mut reader = BufReader::new(file);
    let mut first_line = String::new();
    reader
        .read_line(&mut first_line)
        .map_err(|source| CastTextError::Io {
            path: cast_path.to_path_buf(),
            source,
        })?;
    let header = parse_header(cast_path, &first_line)?;

    let mut screen = TextScreen::new(header.cols, header.rows);
    let mut parser: Parser = Parser::new();
    let mut elapsed = 0.0f64;

    let mut line = String::new();
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|source| CastTextError::Io {
            path: cast_path.to_path_buf(),
            source,
        })?;
        if n == 0 {
            break;
        }
        if !line.ends_with('\n') {
            break; // incomplete tail line while recording is still active
        }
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
        elapsed += interval;
        screen.now = elapsed;

        if code == "o" {
            parser.advance(&mut screen, data.as_bytes());
        } else if code == "r" {
            if let Some((c, r)) = parse_resize(data) {
                screen.resize(c, r);
            }
        }
    }

    let taken = screen.finish(elapsed);
    let cast_name = cast_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "recording.cast".to_string());
    let started_str = header
        .timestamp
        .and_then(|ts| Local.timestamp_opt(ts, 0).single())
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| "unknown".to_string());

    let mut out = String::new();
    out.push_str(&format!("box      {box_name}  {box_id}\n"));
    out.push_str(&format!("target   {target}\n"));
    out.push_str(&format!("started  {started_str}\n"));
    out.push_str(&format!("cast     {cast_name}\n\n"));

    let mut last_date: Option<NaiveDate> = header
        .timestamp
        .and_then(|ts| Local.timestamp_opt(ts, 0).single())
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
    let term = val.get("term").ok_or_else(|| CastTextError::InvalidHeader {
        path: path.to_path_buf(),
        reason: "header has no term object".into(),
    })?;
    let cols = term
        .get("cols")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| CastTextError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "missing term.cols".into(),
        })? as usize;
    let rows = term
        .get("rows")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| CastTextError::InvalidHeader {
            path: path.to_path_buf(),
            reason: "missing term.rows".into(),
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

fn date_of(base_ts: Option<i64>, elapsed: f64) -> Option<NaiveDate> {
    let ts = base_ts? + elapsed as i64;
    let dt: DateTime<Local> = Local.timestamp_opt(ts, 0).single()?;
    Some(dt.date_naive())
}

fn time_of(base_ts: Option<i64>, elapsed: f64) -> String {
    if let Some(base) = base_ts {
        let ts = base + elapsed as i64;
        if let Some(dt) = Local.timestamp_opt(ts, 0).single() {
            return dt.format("%H:%M:%S").to_string();
        }
    }
    let secs = elapsed.max(0.0) as u64;
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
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
        let mut w = CastWriter::create(cast.clone(), 80, 24, "forest dc01 box-1", Local::now()).unwrap();
        w.write_output(b"\x1b[32m$ nmap -sV 10.10.10.161\x1b[0m\r\n").unwrap();
        w.write_output(b"445/tcp open microsoft-ds\r\n").unwrap();
        // Simulate vim entering & leaving alternate screen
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
}
