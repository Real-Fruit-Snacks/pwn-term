//! Terminal pane combining `alacritty_terminal::Term`, `portable-pty`, asciicast v3
//! recording tap, target tagging, selection, and scrollback search.

pub mod backend;
pub mod input;
pub mod layout;

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi;
use portable_pty::{native_pty_system, MasterPty, PtySize};

use crate::broker::ipc::IpcEndpoint;
use crate::broker::model::BrokerSnapshot;
use crate::broker::paths::BrokerPaths;
use crate::config::RecordConfig;
use crate::record::{FinishedRecording, RecorderTap};
use crate::terminal::backend::SessionBackend;

#[derive(Debug, Clone, Copy)]
pub struct GridSize {
    pub cols: usize,
    pub rows: usize,
}

impl Dimensions for GridSize {
    fn total_lines(&self) -> usize {
        self.rows
    }

    fn screen_lines(&self) -> usize {
        self.rows
    }

    fn columns(&self) -> usize {
        self.cols
    }
}

/// Callback invoked whenever a pane has new terminal output, title change, or exits.
pub type WakeCallback = Arc<dyn Fn() + Send + Sync>;

#[derive(Clone)]
pub struct PaneEventProxy {
    title: Arc<Mutex<String>>,
    pty_tx: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    wake: WakeCallback,
    clipboard_cb: Arc<dyn Fn(String) + Send + Sync>,
}

impl EventListener for PaneEventProxy {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::Title(t) => {
                *self.title.lock().unwrap() = t;
                (self.wake)();
            }
            TermEvent::ResetTitle => {
                self.title.lock().unwrap().clear();
                (self.wake)();
            }
            TermEvent::PtyWrite(text) => {
                if let Some(writer) = self.pty_tx.lock().unwrap().as_mut() {
                    let _ = writer.write_all(text.as_bytes());
                    let _ = writer.flush();
                }
            }
            TermEvent::ClipboardStore(_, text) => {
                (self.clipboard_cb)(text);
            }
            TermEvent::Wakeup => {
                (self.wake)();
            }
            _ => {}
        }
    }
}

pub struct Pane {
    pub id: u64,
    pub backend: SessionBackend,
    pub target_tag: Option<String>,
    pub highlight_override: Option<bool>,
    pub term: Arc<FairMutex<Term<PaneEventProxy>>>,
    title: Arc<Mutex<String>>,
    pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>>,
    pty_master: Option<Box<dyn MasterPty + Send>>,
    child_pid: Option<u32>,
    pub recorder: RecorderTap,
    pub alive: Arc<AtomicBool>,
    pub cols: u16,
    pub rows: u16,
}

impl Pane {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        id: u64,
        backend: SessionBackend,
        target_tag: Option<String>,
        target_ip: Option<&str>,
        cols: u16,
        rows: u16,
        scrollback_lines: usize,
        wake: WakeCallback,
        clipboard_cb: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Result<Self, String> {
        let cols = cols.max(10);
        let rows = rows.max(4);
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("failed to open PTY: {e}"))?;

        let cmd = backend.build_command(id, target_tag.as_deref(), target_ip);
        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn {}: {e}", backend.short_label()))?;
        let child_pid = child.process_id();
        drop(pair.slave);

        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("failed to open PTY writer: {e}"))?;
        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("failed to open PTY reader: {e}"))?;

        let title = Arc::new(Mutex::new(String::new()));
        let pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>> =
            Arc::new(Mutex::new(Some(writer)));
        let proxy = PaneEventProxy {
            title: Arc::clone(&title),
            pty_tx: Arc::clone(&pty_writer),
            wake: Arc::clone(&wake),
            clipboard_cb,
        };

        let cfg = TermConfig {
            scrolling_history: scrollback_lines,
            ..TermConfig::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(
            cfg,
            &GridSize {
                cols: cols as usize,
                rows: rows as usize,
            },
            proxy,
        )));

        let recorder = RecorderTap::new();
        let alive = Arc::new(AtomicBool::new(true));

        let bg_term = Arc::clone(&term);
        let bg_rec = recorder.clone();
        let bg_alive = Arc::clone(&alive);
        let bg_wake = Arc::clone(&wake);
        let mut bg_child = child;

        thread::Builder::new()
            .name(format!("pty-read-{id}"))
            .spawn(move || {
                let mut parser: ansi::Processor = ansi::Processor::new();
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let chunk = &buf[..n];
                            bg_rec.on_output(chunk);
                            {
                                let mut t = bg_term.lock();
                                parser.advance(&mut *t, chunk);
                            }
                            (bg_wake)();
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }
                let _ = bg_child.wait();
                let _ = bg_rec.stop();
                bg_alive.store(false, Ordering::SeqCst);
                (bg_wake)();
            })
            .map_err(|e| format!("failed to spawn PTY reader thread: {e}"))?;

        Ok(Self {
            id,
            backend,
            target_tag,
            highlight_override: None,
            term,
            title,
            pty_writer,
            pty_master: Some(pair.master),
            child_pid,
            recorder,
            alive,
            cols,
            rows,
        })
    }

    /// Create a headless pane backed by an in-memory `alacritty_terminal::Term` (for testing and previews).
    pub fn new_headless(
        id: u64,
        backend: SessionBackend,
        target_tag: Option<String>,
        cols: u16,
        rows: u16,
        initial_bytes: &[u8],
    ) -> Self {
        let cols = cols.max(10);
        let rows = rows.max(4);
        let title = Arc::new(Mutex::new(String::new()));
        let pty_writer: Arc<Mutex<Option<Box<dyn Write + Send>>>> = Arc::new(Mutex::new(None));
        let proxy = PaneEventProxy {
            title: Arc::clone(&title),
            pty_tx: Arc::clone(&pty_writer),
            wake: Arc::new(|| {}),
            clipboard_cb: Arc::new(|_| {}),
        };
        let term = Arc::new(FairMutex::new(Term::new(
            TermConfig::default(),
            &GridSize {
                cols: cols as usize,
                rows: rows as usize,
            },
            proxy,
        )));
        if !initial_bytes.is_empty() {
            let mut parser: ansi::Processor = ansi::Processor::new();
            let mut guard = term.lock();
            parser.advance(&mut *guard, initial_bytes);
        }
        Self {
            id,
            backend,
            target_tag,
            highlight_override: None,
            term,
            title,
            pty_writer,
            pty_master: None,
            child_pid: None,
            recorder: RecorderTap::new(),
            alive: Arc::new(AtomicBool::new(true)),
            cols,
            rows,
        }
    }

    pub fn display_title(&self) -> String {
        let t = self.title.lock().unwrap().trim().to_string();
        if !t.is_empty() {
            return t;
        }
        if let Some(tag) = &self.target_tag {
            format!("{} · {}", tag, self.backend.short_label())
        } else {
            self.backend.short_label()
        }
    }

    pub fn mode(&self) -> TermMode {
        *self.term.lock().mode()
    }

    pub fn is_alt_screen(&self) -> bool {
        self.term.lock().mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Relaxed)
    }

    pub fn write_bytes(&self, bytes: &[u8]) {
        if let Some(w) = self.pty_writer.lock().unwrap().as_mut() {
            let _ = w.write_all(bytes);
            let _ = w.flush();
        }
    }

    pub fn paste_text(&self, text: &str) {
        let mode = self.mode();
        let bytes = input::encode_paste(text, mode);
        self.write_bytes(&bytes);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(10);
        let rows = rows.max(4);
        if cols == self.cols && rows == self.rows {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        if let Some(master) = self.pty_master.as_ref() {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
        self.term.lock().resize(GridSize {
            cols: cols as usize,
            rows: rows as usize,
        });
        self.recorder.on_resize(cols, rows);
    }

    pub fn scroll_display(&self, delta: i32) {
        let mut t = self.term.lock();
        if delta != 0 {
            t.scroll_display(Scroll::Delta(delta));
        }
    }

    pub fn scroll_to_bottom(&self) {
        self.term.lock().scroll_display(Scroll::Bottom);
    }

    pub fn start_selection(&self, col: usize, row: usize, kind: SelectionType) {
        let mut t = self.term.lock();
        let offset = t.grid().display_offset() as i32;
        let point = Point::new(Line(row as i32 - offset), Column(col));
        t.selection = Some(Selection::new(kind, point, Side::Left));
    }

    pub fn update_selection(&self, col: usize, row: usize) {
        let mut t = self.term.lock();
        let offset = t.grid().display_offset() as i32;
        let point = Point::new(Line(row as i32 - offset), Column(col));
        if let Some(sel) = t.selection.as_mut() {
            sel.update(point, Side::Right);
        }
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    pub fn selected_text(&self) -> Option<String> {
        self.term.lock().selection_to_string()
    }

    pub fn start_recording(
        &self,
        snapshot: &BrokerSnapshot,
        paths: &BrokerPaths,
        cfg: &RecordConfig,
        ipc: Option<IpcEndpoint>,
    ) -> Result<(String, std::path::PathBuf), String> {
        self.recorder.start(
            self.id,
            self.target_tag.as_deref(),
            self.cols,
            self.rows,
            self.child_pid,
            snapshot,
            paths,
            cfg,
            ipc,
        )
    }

    pub fn stop_recording(&self) -> Option<FinishedRecording> {
        self.recorder.stop()
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.recorder.stop();
        *self.pty_writer.lock().unwrap() = None;
    }
}
