//! Asciicast v3 writer matching `pwn-broker`'s pinned `asciinema 3.2.1` format.

use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use chrono::{DateTime, Local};
use serde_json::json;

/// Choose `<YYYY-MM-DD_HHMM>.cast` inside `folder`, numbering `-2`, `-3`, ...
/// while either `<name>.cast` or `<name>.txt` already exists (matches `pwn-broker/record.py::cast_path`).
pub fn cast_path(folder: &Path, now: DateTime<Local>) -> PathBuf {
    let stem = now.format("%Y-%m-%d_%H%M").to_string();
    let mut name = stem.clone();
    let mut n = 1u32;
    while folder
        .join(format!("{name}.cast"))
        .symlink_metadata()
        .is_ok()
        || folder
            .join(format!("{name}.txt"))
            .symlink_metadata()
            .is_ok()
    {
        n += 1;
        name = format!("{stem}-{n}");
    }
    folder.join(format!("{name}.cast"))
}

/// Streaming asciicast v3 writer with UTF-8 chunk boundary preservation.
pub struct CastWriter {
    path: PathBuf,
    writer: BufWriter<File>,
    started_at: DateTime<Local>,
    last_event: Instant,
    utf8_carry: Vec<u8>,
    event_count: u64,
    bytes_written: u64,
}

impl CastWriter {
    /// Atomically create a unique `<YYYY-MM-DD_HHMM>[-n].cast` in `folder` using `create_new(true)`
    /// so two concurrent recorders never overwrite each other or follow an existing symlink.
    pub fn create_unique(
        folder: &Path,
        cols: u16,
        rows: u16,
        title: &str,
        started_at: DateTime<Local>,
    ) -> std::io::Result<Self> {
        fs::create_dir_all(folder)?;
        let stem = started_at.format("%Y-%m-%d_%H%M").to_string();
        for n in 1u32..=9999 {
            let name = if n == 1 {
                stem.clone()
            } else {
                format!("{stem}-{n}")
            };
            let txt_candidate = folder.join(format!("{name}.txt"));
            if txt_candidate.symlink_metadata().is_ok() {
                continue;
            }
            let candidate = folder.join(format!("{name}.cast"));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(file) => return Self::init_file(candidate, file, cols, rows, title, started_at),
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "exhausted unique recording filenames for this minute",
        ))
    }

    /// Create an asciicast v3 file at an explicit `path` using `create_new(true)` to prevent clobbering.
    pub fn create(
        path: PathBuf,
        cols: u16,
        rows: u16,
        title: &str,
        started_at: DateTime<Local>,
    ) -> std::io::Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts.open(&path)?;
        Self::init_file(path, file, cols, rows, title, started_at)
    }

    fn init_file(
        path: PathBuf,
        file: File,
        cols: u16,
        rows: u16,
        title: &str,
        started_at: DateTime<Local>,
    ) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }

        let mut writer = BufWriter::new(file);
        let header = json!({
            "version": 3,
            "term": {
                "cols": cols.clamp(1, 1000),
                "rows": rows.clamp(1, 1000),
            },
            "timestamp": started_at.timestamp(),
            "title": title,
        });
        let mut line = serde_json::to_string(&header).expect("header JSON serialization");
        line.push('\n');
        writer.write_all(line.as_bytes())?;
        writer.flush()?;

        Ok(Self {
            path,
            writer,
            started_at,
            last_event: Instant::now(),
            utf8_carry: Vec::new(),
            event_count: 0,
            bytes_written: line.len() as u64,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn started_at(&self) -> DateTime<Local> {
        self.started_at
    }

    pub fn event_count(&self) -> u64 {
        self.event_count
    }

    pub fn bytes_written(&self) -> u64 {
        self.bytes_written
    }

    /// Record raw PTY output bytes as an asciicast v3 `"o"` delta event.
    pub fn write_output(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let combined = if self.utf8_carry.is_empty() {
            Vec::new()
        } else {
            let mut v = std::mem::take(&mut self.utf8_carry);
            v.extend_from_slice(bytes);
            v
        };
        let slice = if combined.is_empty() {
            bytes
        } else {
            combined.as_slice()
        };

        let text = decode_streaming_utf8(slice, &mut self.utf8_carry);
        if text.is_empty() {
            return Ok(());
        }
        self.write_event("o", &text)
    }

    /// Record a terminal resize as an asciicast v3 `"r"` event (`"<cols>x<rows>"`).
    pub fn write_resize(&mut self, cols: u16, rows: u16) -> std::io::Result<()> {
        let data = format!("{}x{}", cols.clamp(1, 1000), rows.clamp(1, 1000));
        self.write_event("r", &data)
    }

    /// Flush any pending partial UTF-8 bytes and finalize the cast stream.
    pub fn finish(&mut self) -> std::io::Result<()> {
        if !self.utf8_carry.is_empty() {
            let leftover = std::mem::take(&mut self.utf8_carry);
            let lossy = String::from_utf8_lossy(&leftover).into_owned();
            if !lossy.is_empty() {
                self.write_event("o", &lossy)?;
            }
        }
        self.writer.flush()
    }

    fn write_event(&mut self, code: &str, data: &str) -> std::io::Result<()> {
        let now = Instant::now();
        let delta = now.saturating_duration_since(self.last_event).as_secs_f64();
        self.last_event = now;
        let delta_rounded = (delta * 1_000_000.0).round() / 1_000_000.0;
        let line = format!(
            "[{delta_rounded:.6}, {}, {}]\n",
            serde_json::to_string(code).expect("code json"),
            serde_json::to_string(data).expect("data json"),
        );
        self.writer.write_all(line.as_bytes())?;
        self.writer.flush()?;
        self.event_count += 1;
        self.bytes_written += line.len() as u64;
        Ok(())
    }
}

/// Decode UTF-8 cleanly while holding an incomplete trailing multibyte sequence in `carry`.
fn decode_streaming_utf8(input: &[u8], carry: &mut Vec<u8>) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                out.push_str(valid);
                break;
            }
            Err(err) => {
                let (good, after) = rest.split_at(err.valid_up_to());
                if !good.is_empty() {
                    out.push_str(std::str::from_utf8(good).expect("valid prefix"));
                }
                match err.error_len() {
                    Some(bad_len) => {
                        out.push('\u{FFFD}');
                        rest = &after[bad_len..];
                    }
                    None => {
                        carry.extend_from_slice(after);
                        break;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn cast_path_increments_on_collision() {
        let tmp = TempDir::new().unwrap();
        let now = Local::now();
        let p1 = cast_path(tmp.path(), now);
        fs::write(&p1, b"").unwrap();
        let p2 = cast_path(tmp.path(), now);
        assert!(p2
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("-2.cast"));
        fs::write(p2.with_extension("txt"), b"").unwrap();
        let p3 = cast_path(tmp.path(), now);
        assert!(p3
            .file_name()
            .unwrap()
            .to_string_lossy()
            .ends_with("-3.cast"));
    }

    #[test]
    fn create_unique_never_overwrites_concurrent_writer() {
        let tmp = TempDir::new().unwrap();
        let now = Local::now();
        let mut w1 = CastWriter::create_unique(tmp.path(), 80, 24, "box a", now).unwrap();
        let mut w2 = CastWriter::create_unique(tmp.path(), 80, 24, "box b", now).unwrap();
        assert_ne!(w1.path(), w2.path());
        w1.write_output(b"first\r\n").unwrap();
        w2.write_output(b"second\r\n").unwrap();
        w1.finish().unwrap();
        w2.finish().unwrap();
        assert!(fs::read_to_string(w1.path()).unwrap().contains("first"));
        assert!(fs::read_to_string(w2.path()).unwrap().contains("second"));
    }

    #[test]
    fn writes_valid_asciicast_v3_and_handles_split_utf8() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("test.cast");
        let mut w =
            CastWriter::create(path.clone(), 120, 36, "forest dc01 box-1", Local::now()).unwrap();
        w.write_output(&[b'h', b'i', b' ', 0xE2, 0x94]).unwrap();
        w.write_output(&[0x80, b'\r', b'\n']).unwrap();
        w.write_resize(100, 30).unwrap();
        w.finish().unwrap();

        let content = fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 4);
        let hdr: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(hdr["version"], 3);
        assert_eq!(hdr["term"]["cols"], 120);
        assert_eq!(hdr["term"]["rows"], 36);
        let ev2: serde_json::Value = serde_json::from_str(lines[2]).unwrap();
        assert_eq!(ev2[1], "o");
        assert_eq!(ev2[2], "─\r\n");
        let ev3: serde_json::Value = serde_json::from_str(lines[3]).unwrap();
        assert_eq!(ev3[1], "r");
        assert_eq!(ev3[2], "100x30");
    }
}
