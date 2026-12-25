//! Per-pane live recording controller integrating with `pwn-broker/recstate.py`
//! and optional co-evolved `pwn-broker` IPC.

pub mod cast;
pub mod casttext;

use std::fs::{self, OpenOptions};
#[cfg(unix)]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use chrono::Local;

use crate::broker::ipc::{process_client_id, IpcEndpoint, IpcRequest};
use crate::broker::model::BrokerSnapshot;
use crate::broker::paths::BrokerPaths;
use crate::config::RecordConfig;
use crate::record::cast::CastWriter;

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Summary returned when a pane recording stops cleanly.
#[derive(Debug, Clone)]
pub struct FinishedRecording {
    pub target: String,
    pub cast_path: PathBuf,
    pub text_path: Option<PathBuf>,
    pub duration_secs: u64,
    pub events: u64,
    /// Non-fatal warnings (e.g. write/flush error, marker cleanup failure, or text render failure).
    pub warning: Option<String>,
}

/// Deferred `.txt` transcript conversion job returned by `RecorderTap::stop_cast_only`.
#[derive(Debug, Clone)]
pub struct TranscriptJob {
    pub cast_path: PathBuf,
    pub box_name: String,
    pub box_id: String,
    pub target: String,
}

impl TranscriptJob {
    pub fn run(self) -> Result<PathBuf, String> {
        // Automatic recording teardown must never overwrite an existing `.txt` document.
        casttext::write_text_copy_exclusive(
            &self.cast_path,
            &self.box_name,
            &self.box_id,
            &self.target,
        )
        .map_err(|e| e.to_string())
    }
}

type StashedRecording = (FinishedRecording, Option<TranscriptJob>);

/// Shared recording handle tapped directly by a pane's PTY reader thread.
#[derive(Clone, Default)]
pub struct RecorderTap {
    inner: Arc<Mutex<Option<ActiveRecorder>>>,
    last_finished: Arc<Mutex<Option<StashedRecording>>>,
}

struct ActiveRecorder {
    pane_id: u64,
    box_name: String,
    box_id: String,
    target: String,
    writer: CastWriter,
    started_monotonic: Instant,
    marker_path: Option<PathBuf>,
    auto_render_text: bool,
    ipc: Option<IpcEndpoint>,
    last_io_error: Option<String>,
}

/// Validate a target name so it can never escape `targets/<target>/recordings/`.
pub fn validate_target_name(name: &str) -> Result<&str, String> {
    if name.is_empty() || name == "." || name == ".." {
        return Err(format!("invalid target name: {name:?}"));
    }
    if name.starts_with('.') || name.len() > 128 {
        return Err(format!("invalid target name: {name:?}"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return Err(format!(
            "target name {name:?} contains disallowed characters (allowed: A-Z a-z 0-9 . _ -)"
        ));
    }
    Ok(name)
}

impl RecorderTap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_recording(&self) -> bool {
        self.inner.lock().unwrap().is_some()
    }

    pub fn status(&self) -> Option<(String, u64)> {
        let guard = self.inner.lock().unwrap();
        guard
            .as_ref()
            .map(|r| (r.target.clone(), r.started_monotonic.elapsed().as_secs()))
    }

    /// Start recording this pane into the active box's `targets/<target>/recordings/` folder
    /// (or a local fallback directory when no box is open).
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        &self,
        pane_id: u64,
        target_override: Option<&str>,
        cols: u16,
        rows: u16,
        child_pid: Option<u32>,
        snapshot: &BrokerSnapshot,
        paths: &BrokerPaths,
        cfg: &RecordConfig,
        ipc: Option<IpcEndpoint>,
    ) -> Result<(String, PathBuf), String> {
        let mut guard = self.inner.lock().unwrap();
        if let Some(existing) = guard.as_ref() {
            return Err(format!("pane is already recording for {}", existing.target));
        }

        let now = Local::now();
        let (box_name, box_id, target_name, rec_folder, write_marker) =
            if let Some(box_info) = &snapshot.active_box {
                let raw_tgt = target_override
                    .map(String::from)
                    .or_else(|| snapshot.current_target().map(|t| t.name.clone()))
                    .ok_or_else(|| {
                        "active box has no targets; tag the pane or run `target add` in pwn-broker"
                            .to_string()
                    })?;
                validate_target_name(&raw_tgt)?;
                let canon_box = fs::canonicalize(&box_info.folder_host).map_err(|e| {
                    format!(
                        "could not resolve box directory {}: {e}",
                        box_info.folder_host.display()
                    )
                })?;
                let targets_root = box_info.folder_host.join("targets");
                let target_dir = targets_root.join(&raw_tgt);
                let folder = target_dir.join("recordings");
                // Refuse any symlink or Windows NTFS junction at targets/, targets/<t>/, or recordings/
                // BEFORE creating any directories so nothing can ever escape `box_info.folder_host`.
                for ancestor in [&targets_root, &target_dir, &folder] {
                    if let Ok(meta) = fs::symlink_metadata(ancestor) {
                        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                            return Err(format!(
                                "refusing to record through symlink or non-directory {}",
                                ancestor.display()
                            ));
                        }
                        let canon = fs::canonicalize(ancestor).map_err(|e| {
                            format!("could not canonicalize {}: {e}", ancestor.display())
                        })?;
                        if !canon.starts_with(&canon_box) {
                            return Err(format!(
                                "recording path {} escapes box root {}",
                                ancestor.display(),
                                canon_box.display()
                            ));
                        }
                    }
                }
                (
                    box_info.name.clone(),
                    box_info.id.clone(),
                    raw_tgt,
                    folder,
                    cfg.write_broker_marker,
                )
            } else {
                let raw_tgt = target_override.unwrap_or("session").to_string();
                validate_target_name(&raw_tgt)?;
                let folder = cfg.fallback_dir.clone().unwrap_or_else(|| {
                    dirs::data_local_dir()
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join("pwn-term")
                        .join("recordings")
                });
                (
                    "standalone".to_string(),
                    String::new(),
                    raw_tgt,
                    folder,
                    false,
                )
            };

        fs::create_dir_all(&rec_folder)
            .map_err(|e| format!("could not create {}: {e}", rec_folder.display()))?;

        // Verify canonical containment inside the box root after creation as defense-in-depth.
        if let Some(box_info) = &snapshot.active_box {
            let canon_box = fs::canonicalize(&box_info.folder_host).map_err(|e| {
                format!(
                    "could not canonicalize box root {}: {e}",
                    box_info.folder_host.display()
                )
            })?;
            let canon_rec = fs::canonicalize(&rec_folder).map_err(|e| {
                format!(
                    "could not canonicalize recordings directory {}: {e}",
                    rec_folder.display()
                )
            })?;
            if !canon_rec.starts_with(&canon_box) {
                return Err(format!(
                    "recordings directory {} escapes box root {}",
                    rec_folder.display(),
                    canon_box.display()
                ));
            }
        }

        let title = if box_id.is_empty() {
            format!("{box_name} {target_name}")
        } else {
            format!("{box_name} {target_name} {box_id}")
        };
        let writer = CastWriter::create_unique(&rec_folder, cols, rows, &title, now)
            .map_err(|e| format!("could not create cast in {}: {e}", rec_folder.display()))?;
        let cast = writer.path().to_path_buf();

        let cast_posix = paths.host_to_posix(&cast);
        let marker_path = if write_marker {
            write_recstate_marker(paths, child_pid, &target_name, &cast_posix)
        } else {
            None
        };

        if let Some(ep) = ipc.clone() {
            let req = IpcRequest::RegisterRecording {
                client_id: process_client_id().to_string(),
                pane_id,
                target: target_name.clone(),
                cast_path: cast_posix,
            };
            let _ = std::thread::Builder::new()
                .name("pwn-term-ipc-reg".into())
                .spawn(move || {
                    let _ = ep.send(&req);
                });
        }

        *self.last_finished.lock().unwrap() = None;
        *guard = Some(ActiveRecorder {
            pane_id,
            box_name,
            box_id,
            target: target_name.clone(),
            writer,
            started_monotonic: Instant::now(),
            marker_path,
            auto_render_text: cfg.auto_render_text,
            ipc,
            last_io_error: None,
        });

        Ok((target_name, cast))
    }

    /// Tap PTY output bytes (fast path: immediately returns if not recording).
    pub fn on_output(&self, bytes: &[u8]) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(rec) = guard.as_mut() {
            if let Err(err) = rec.writer.write_output(bytes) {
                rec.last_io_error = Some(format!("cast write failed: {err}"));
            }
        }
    }

    /// Tap terminal grid resize events.
    pub fn on_resize(&self, cols: u16, rows: u16) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(rec) = guard.as_mut() {
            if let Err(err) = rec.writer.write_resize(cols, rows) {
                rec.last_io_error = Some(format!("cast resize write failed: {err}"));
            }
        }
    }

    /// Stop recording, flush `.cast`, remove `recstate` marker, and return any deferred `.txt`
    /// transcript job so UI callers can run conversion off the UI thread.
    pub fn stop_cast_only(&self) -> Option<(FinishedRecording, Option<TranscriptJob>)> {
        let mut rec = self.inner.lock().unwrap().take()?;
        let mut warnings: Vec<String> = Vec::new();
        if let Some(prev) = rec.last_io_error.take() {
            warnings.push(prev);
        }
        if let Err(err) = rec.writer.finish() {
            warnings.push(format!("cast flush failed: {err}"));
        }
        if let Some(marker) = &rec.marker_path {
            if let Err(err) = fs::remove_file(marker) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    warnings.push(format!("could not remove recording marker: {err}"));
                }
            }
        }
        if let Some(ep) = rec.ipc {
            let req = IpcRequest::UnregisterRecording {
                client_id: process_client_id().to_string(),
                pane_id: rec.pane_id,
            };
            let _ = std::thread::Builder::new()
                .name("pwn-term-ipc-unreg".into())
                .spawn(move || {
                    let _ = ep.send(&req);
                });
        }

        let cast_path = rec.writer.path().to_path_buf();
        let job = if rec.auto_render_text {
            Some(TranscriptJob {
                cast_path: cast_path.clone(),
                box_name: rec.box_name,
                box_id: rec.box_id,
                target: rec.target.clone(),
            })
        } else {
            None
        };

        let done = FinishedRecording {
            target: rec.target,
            cast_path,
            text_path: None,
            duration_secs: rec.started_monotonic.elapsed().as_secs(),
            events: rec.writer.event_count(),
            warning: if warnings.is_empty() {
                None
            } else {
                Some(warnings.join("; "))
            },
        };
        Some((done, job))
    }

    /// Stop recording, flush `.cast`, remove `recstate` marker, and stash `(done, job)` so
    /// deferred callers joining the reader thread can run `.txt` conversion off the UI thread.
    pub fn stop_cast_only_and_stash(&self) -> Option<(FinishedRecording, Option<TranscriptJob>)> {
        let pair = self.stop_cast_only()?;
        *self.last_finished.lock().unwrap() = Some(pair.clone());
        Some(pair)
    }

    /// Stop recording, remove `recstate` marker, and synchronously render the `.txt` transcript copy.
    pub fn stop(&self) -> Option<FinishedRecording> {
        let (mut done, job) = self.stop_cast_only()?;
        if let Some(job) = job {
            match job.run() {
                Ok(p) => done.text_path = Some(p),
                Err(err) => {
                    let msg = format!("transcript failed: {err}");
                    done.warning = Some(match done.warning.take() {
                        Some(prev) => format!("{prev}; {msg}"),
                        None => msg,
                    });
                }
            }
        }
        *self.last_finished.lock().unwrap() = Some((done.clone(), None));
        Some(done)
    }

    /// Take a previously finished recording (and any deferred transcript job) finalized on EOF.
    pub fn take_last_finished_deferred(
        &self,
    ) -> Option<(FinishedRecording, Option<TranscriptJob>)> {
        self.last_finished.lock().unwrap().take()
    }

    /// Take a previously finished recording, synchronously running any stashed transcript job.
    pub fn take_last_finished(&self) -> Option<FinishedRecording> {
        let (mut done, job) = self.take_last_finished_deferred()?;
        if let Some(job) = job {
            match job.run() {
                Ok(p) => done.text_path = Some(p),
                Err(err) => {
                    let msg = format!("transcript failed: {err}");
                    done.warning = Some(match done.warning.take() {
                        Some(prev) => format!("{prev}; {msg}"),
                        None => msg,
                    });
                }
            }
        }
        Some(done)
    }
}

/// Atomically create a unique temporary file in `dir` with `create_new(true)` (never follows symlinks).
pub(crate) fn create_exclusive_temp_file(
    dir: &Path,
    prefix: &str,
) -> std::io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for _ in 0..64 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".{prefix}-{pid}-{nanos:x}-{seq}.tmp"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not allocate unique temp file",
    ))
}

/// Write a `pwn-broker/recstate.py`-compatible marker in `/opt/pwn-broker/run/recordings/<pid>`.
fn write_recstate_marker(
    paths: &BrokerPaths,
    child_pid: Option<u32>,
    target: &str,
    cast_posix: &str,
) -> Option<PathBuf> {
    if target.contains('\n')
        || target.contains('\r')
        || cast_posix.contains('\n')
        || cast_posix.contains('\r')
    {
        return None;
    }
    #[cfg(not(unix))]
    {
        let _ = (paths, child_pid);
        None
    }

    #[cfg(unix)]
    {
        let pid = child_pid.unwrap_or_else(std::process::id);
        let start = read_proc_start_ticks(pid).unwrap_or_default();
        let dir = paths.run_recordings();
        fs::create_dir_all(&dir).ok()?;
        let marker = dir.join(pid.to_string());
        if let Ok(meta) = fs::symlink_metadata(&marker) {
            if meta.file_type().is_symlink() {
                return None;
            }
        }
        let (tmp, mut file) = create_exclusive_temp_file(&dir, "recmarker").ok()?;
        let body = format!("{start}\n{target}\n{cast_posix}\n");
        if file.write_all(body.as_bytes()).is_err() || file.flush().is_err() {
            let _ = fs::remove_file(&tmp);
            return None;
        }
        drop(file);
        if fs::rename(&tmp, &marker).is_err() {
            let _ = fs::remove_file(&tmp);
            return None;
        }
        Some(marker)
    }
}

#[cfg(unix)]
fn read_proc_start_ticks(pid: u32) -> Option<String> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = raw.rsplit_once(')')?.1;
    after_comm.split_whitespace().nth(19).map(String::from)
}

pub fn format_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!(
            "{:02}:{:02}:{:02}",
            secs / 3600,
            (secs / 60) % 60,
            secs % 60
        )
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

pub fn short_display_path(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_name_validation_blocks_traversal() {
        assert!(validate_target_name("dc01").is_ok());
        assert!(validate_target_name("web-01.htb").is_ok());
        assert!(validate_target_name("../sibling").is_err());
        assert!(validate_target_name("..").is_err());
        assert!(validate_target_name("a/b").is_err());
        assert!(validate_target_name(r"a\b").is_err());
        assert!(validate_target_name(".hidden").is_err());
        assert!(validate_target_name("").is_err());
    }
}
