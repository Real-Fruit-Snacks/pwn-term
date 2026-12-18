//! Per-pane live recording controller integrating with `pwn-broker/recstate.py`
//! and optional co-evolved `pwn-broker` IPC.

pub mod cast;
pub mod casttext;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::Local;

use crate::broker::ipc::{IpcEndpoint, IpcRequest};
use crate::broker::model::BrokerSnapshot;
use crate::broker::paths::BrokerPaths;
use crate::config::RecordConfig;
use crate::record::cast::{cast_path, CastWriter};

/// Summary returned when a pane recording stops cleanly.
#[derive(Debug, Clone)]
pub struct FinishedRecording {
    pub target: String,
    pub cast_path: PathBuf,
    pub text_path: Option<PathBuf>,
    pub duration_secs: u64,
    pub events: u64,
}

/// Shared recording handle tapped directly by a pane's PTY reader thread.
#[derive(Clone, Default)]
pub struct RecorderTap {
    inner: Arc<Mutex<Option<ActiveRecorder>>>,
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
        guard.as_ref().map(|r| {
            (
                r.target.clone(),
                r.started_monotonic.elapsed().as_secs(),
            )
        })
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
                let tgt = target_override
                    .map(String::from)
                    .or_else(|| snapshot.current_target().map(|t| t.name.clone()))
                    .ok_or_else(|| {
                        "active box has no targets; tag the pane or run `target add` in pwn-broker"
                            .to_string()
                    })?;
                let folder = box_info
                    .folder_host
                    .join("targets")
                    .join(&tgt)
                    .join("recordings");
                (
                    box_info.name.clone(),
                    box_info.id.clone(),
                    tgt,
                    folder,
                    cfg.write_broker_marker,
                )
            } else {
                let tgt = target_override.unwrap_or("session").to_string();
                let folder = cfg.fallback_dir.clone().unwrap_or_else(|| {
                    dirs::data_local_dir()
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join("pwn-term")
                        .join("recordings")
                });
                ("standalone".to_string(), String::new(), tgt, folder, false)
            };

        fs::create_dir_all(&rec_folder)
            .map_err(|e| format!("could not create {}: {e}", rec_folder.display()))?;

        let cast = cast_path(&rec_folder, now);
        let title = if box_id.is_empty() {
            format!("{box_name} {target_name}")
        } else {
            format!("{box_name} {target_name} {box_id}")
        };
        let writer = CastWriter::create(cast.clone(), cols, rows, &title, now)
            .map_err(|e| format!("could not create {}: {e}", cast.display()))?;

        let cast_posix = paths.host_to_posix(&cast);
        let marker_path = if write_marker {
            write_recstate_marker(paths, child_pid, &target_name, &cast_posix)
        } else {
            None
        };

        if let Some(ep) = &ipc {
            let _ = ep.send(&IpcRequest::RegisterRecording {
                pane_id,
                target: target_name.clone(),
                cast_path: cast_posix,
            });
        }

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
        });

        Ok((target_name, cast))
    }

    /// Tap PTY output bytes (fast path: immediately returns if not recording).
    pub fn on_output(&self, bytes: &[u8]) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(rec) = guard.as_mut() {
            let _ = rec.writer.write_output(bytes);
        }
    }

    /// Tap terminal grid resize events.
    pub fn on_resize(&self, cols: u16, rows: u16) {
        let mut guard = self.inner.lock().unwrap();
        if let Some(rec) = guard.as_mut() {
            let _ = rec.writer.write_resize(cols, rows);
        }
    }

    /// Stop recording, remove `recstate` marker, and render the `.txt` transcript copy.
    pub fn stop(&self) -> Option<FinishedRecording> {
        let mut rec = self.inner.lock().unwrap().take()?;
        let _ = rec.writer.finish();
        if let Some(marker) = &rec.marker_path {
            let _ = fs::remove_file(marker);
        }
        if let Some(ep) = &rec.ipc {
            let _ = ep.send(&IpcRequest::UnregisterRecording {
                pane_id: rec.pane_id,
            });
        }

        let cast_path = rec.writer.path().to_path_buf();
        let text_path = if rec.auto_render_text {
            casttext::write_text_copy(&cast_path, &rec.box_name, &rec.box_id, &rec.target).ok()
        } else {
            None
        };

        Some(FinishedRecording {
            target: rec.target,
            cast_path,
            text_path,
            duration_secs: rec.started_monotonic.elapsed().as_secs(),
            events: rec.writer.event_count(),
        })
    }
}

/// Write a `pwn-broker/recstate.py`-compatible marker in `/opt/pwn-broker/run/recordings/<pid>`.
///
/// Format: 3 newline-terminated lines: `<proc_start_ticks>\n<target>\n<cast_posix>\n`.
fn write_recstate_marker(
    paths: &BrokerPaths,
    child_pid: Option<u32>,
    target: &str,
    cast_posix: &str,
) -> Option<PathBuf> {
    if target.contains('\n') || target.contains('\r') || cast_posix.contains('\n') {
        return None;
    }
    // On Linux use the pane's real child shell PID (so pwn-broker sees a live PID in /proc).
    // On Windows WSL UNC we skip raw Win32 PIDs unless IPC handles registration, because a Win32 PID
    // would be discarded by Linux `pwn-broker`'s `/proc/<pid>` check.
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
        let tmp = dir.join(format!(".tmp-{pid}"));
        let body = format!("{start}\n{target}\n{cast_posix}\n");
        fs::write(&tmp, body.as_bytes()).ok()?;
        fs::rename(&tmp, &marker).ok()?;
        Some(marker)
    }
}

#[cfg(unix)]
fn read_proc_start_ticks(pid: u32) -> Option<String> {
    let raw = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = raw.rsplit_once(')')?.1;
    // Field 22 (1-based) in /proc/<pid>/stat is index 19 (0-based) after field 2 `(comm)`.
    after_comm.split_whitespace().nth(19).map(String::from)
}

/// Format elapsed recording seconds as `MM:SS` (or `HH:MM:SS` past an hour).
pub fn format_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

pub fn short_display_path(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string())
}
