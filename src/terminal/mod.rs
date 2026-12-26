//! Terminal pane combining `alacritty_terminal::Term`, `portable-pty`, asciicast v3
//! recording tap, target tagging, selection, and reliable ConPTY/Unix teardown.

pub mod backend;
pub mod input;
pub mod layout;
mod writer;

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{Config as TermConfig, Term, TermMode};
use alacritty_terminal::vte::ansi;
use portable_pty::{native_pty_system, ChildKiller, MasterPty, PtySize};

use crate::broker::ipc::IpcEndpoint;
use crate::broker::model::BrokerSnapshot;
use crate::broker::paths::BrokerPaths;
use crate::config::RecordConfig;
use crate::record::{FinishedRecording, RecorderTap, TranscriptJob};
use crate::terminal::backend::SessionBackend;
use crate::terminal::writer::PtyInput;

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

/// Sanitize untrusted remote OSC terminal titles (strip control & bidi override characters, cap length).
pub fn sanitize_title(raw: &str) -> String {
    raw.chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{200B}'..='\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
        .take(48)
        .collect::<String>()
        .trim()
        .to_string()
}

#[derive(Clone)]
pub struct PaneEventProxy {
    pane_id: u64,
    title: Arc<Mutex<String>>,
    /// Takes terminal query replies (`DSR`/`DA`) without blocking, so the PTY reader never
    /// waits for a write while holding `Term`'s lock.
    input: Option<PtyInput>,
    wake: WakeCallback,
    clipboard_cb: Arc<dyn Fn(u64, String) + Send + Sync>,
}

impl EventListener for PaneEventProxy {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::Title(t) => {
                *self.title.lock().unwrap() = sanitize_title(&t);
                (self.wake)();
            }
            TermEvent::ResetTitle => {
                self.title.lock().unwrap().clear();
                (self.wake)();
            }
            TermEvent::PtyWrite(text) => {
                if let Some(input) = &self.input {
                    input.reply(text.into_bytes());
                }
            }
            TermEvent::ClipboardStore(_, text) => {
                (self.clipboard_cb)(self.pane_id, text);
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
    input: Option<PtyInput>,
    pty_master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    child_killer: Arc<Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>>,
    reader_thread: Mutex<Option<JoinHandle<()>>>,
    defer_text_on_eof: Arc<AtomicBool>,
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
        defer_transcript_on_eof: bool,
        wake: WakeCallback,
        clipboard_cb: Arc<dyn Fn(u64, String) + Send + Sync>,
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
        let mut child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn {}: {e}", backend.short_label()))?;
        let child_pid = child.process_id();
        let killer = child.clone_killer();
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
        let input = PtyInput::spawn(id, writer)
            .map_err(|e| format!("failed to spawn PTY writer thread: {e}"))?;
        let pty_master: Arc<Mutex<Option<Box<dyn MasterPty + Send>>>> =
            Arc::new(Mutex::new(Some(pair.master)));
        let child_killer: Arc<Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>> =
            Arc::new(Mutex::new(Some(killer)));

        let proxy = PaneEventProxy {
            pane_id: id,
            title: Arc::clone(&title),
            input: Some(input.clone()),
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
        let reader_done = Arc::new(AtomicBool::new(false));
        let defer_text_on_eof = Arc::new(AtomicBool::new(defer_transcript_on_eof));
        let last_read = Arc::new(Mutex::new(Instant::now()));

        // Reader thread: taps every PTY byte into the active recorder and VT screen.
        let bg_term = Arc::clone(&term);
        let bg_rec = recorder.clone();
        let bg_alive = Arc::clone(&alive);
        let bg_wake = Arc::clone(&wake);
        let bg_reader_done = Arc::clone(&reader_done);
        let bg_defer_text = Arc::clone(&defer_text_on_eof);
        let bg_last_read = Arc::clone(&last_read);

        let reader_handle = thread::Builder::new()
            .name(format!("pty-read-{id}"))
            .spawn(move || {
                let mut parser: ansi::Processor = ansi::Processor::new();
                let mut buf = [0u8; 8192];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            *bg_last_read.lock().unwrap() = Instant::now();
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
                if bg_defer_text.load(Ordering::Acquire) {
                    let _ = bg_rec.stop_cast_only_and_stash();
                } else {
                    let _ = bg_rec.stop();
                }
                bg_reader_done.store(true, Ordering::SeqCst);
                bg_alive.store(false, Ordering::SeqCst);
                (bg_wake)();
            })
            .map_err(|e| format!("failed to spawn PTY reader thread: {e}"))?;

        // Child waiter thread: on Windows ConPTY, `reader.read()` can remain open after the child
        // process exits as long as `pty_master` is held. Waiting for `child.wait()` here lets
        // remaining output drain briefly, then closes the PTY and its input so the reader
        // receives EOF, finalizes the recording + transcript, and marks `alive = false`.
        let w_master = Arc::clone(&pty_master);
        let w_input = input.clone();
        let w_reader_done = Arc::clone(&reader_done);
        let w_last_read = Arc::clone(&last_read);
        let w_alive = Arc::clone(&alive);
        let w_wake = Arc::clone(&wake);
        let _ = thread::Builder::new()
            .name(format!("pty-wait-{id}"))
            .spawn(move || {
                let _ = child.wait();
                // Allow a short quiescent window for ConPTY to flush final buffered bytes.
                let deadline = Instant::now() + Duration::from_millis(250);
                while !w_reader_done.load(Ordering::Acquire) && Instant::now() < deadline {
                    let quiet = w_last_read.lock().unwrap().elapsed();
                    if quiet >= Duration::from_millis(60) {
                        break;
                    }
                    thread::sleep(Duration::from_millis(15));
                }
                // Drop writer and master to unblock ConPTY EOF cleanly if still open.
                w_input.close();
                *w_master.lock().unwrap() = None;
                let drain_deadline = Instant::now() + Duration::from_millis(500);
                while !w_reader_done.load(Ordering::Acquire) && Instant::now() < drain_deadline {
                    thread::sleep(Duration::from_millis(10));
                }
                w_alive.store(false, Ordering::SeqCst);
                (w_wake)();
            });

        Ok(Self {
            id,
            backend,
            target_tag,
            highlight_override: None,
            term,
            title,
            input: Some(input),
            pty_master,
            child_killer,
            reader_thread: Mutex::new(Some(reader_handle)),
            defer_text_on_eof,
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
        let proxy = PaneEventProxy {
            pane_id: id,
            title: Arc::clone(&title),
            input: None,
            wake: Arc::new(|| {}),
            clipboard_cb: Arc::new(|_, _| {}),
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
            input: None,
            pty_master: Arc::new(Mutex::new(None)),
            child_killer: Arc::new(Mutex::new(None)),
            reader_thread: Mutex::new(None),
            defer_text_on_eof: Arc::new(AtomicBool::new(false)),
            child_pid: None,
            recorder: RecorderTap::new(),
            alive: Arc::new(AtomicBool::new(true)),
            cols,
            rows,
        }
    }

    /// Trusted tab title: always prefixes with target/backend context so untrusted remote OSC titles
    /// cannot spoof the trusted pane identity.
    pub fn display_title(&self) -> String {
        let base = if let Some(tag) = &self.target_tag {
            format!("{} · {}", tag, self.backend.short_label())
        } else {
            self.backend.short_label()
        };
        let remote = self.title.lock().unwrap().trim().to_string();
        if remote.is_empty() {
            base
        } else {
            format!("{base} — {remote}")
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

    /// Queue bytes for the program in the pane. Never blocks, even when it isn't reading.
    pub fn write_bytes(&self, bytes: &[u8]) {
        if let Some(input) = &self.input {
            input.send(bytes);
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
        if let Some(master) = self.pty_master.lock().unwrap().as_ref() {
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

    pub fn start_selection(&self, col: usize, row: usize, side: Side, kind: SelectionType) {
        let mut t = self.term.lock();
        let offset = t.grid().display_offset() as i32;
        let point = Point::new(Line(row as i32 - offset), Column(col));
        t.selection = Some(Selection::new(kind, point, side));
    }

    pub fn update_selection(&self, col: usize, row: usize, side: Side) {
        let mut t = self.term.lock();
        let offset = t.grid().display_offset() as i32;
        let point = Point::new(Line(row as i32 - offset), Column(col));
        if let Some(sel) = t.selection.as_mut() {
            sel.update(point, side);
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
        self.recorder
            .stop()
            .or_else(|| self.recorder.take_last_finished())
    }

    pub fn stop_recording_deferred(&self) -> Option<(FinishedRecording, Option<TranscriptJob>)> {
        self.recorder
            .stop_cast_only()
            .or_else(|| self.recorder.take_last_finished_deferred())
    }

    /// Gracefully tear down the PTY, drain queued output bytes from the reader thread,
    /// and finalize any active recording (deferring `.txt` rendering off the UI thread).
    pub fn shutdown_and_stop_recording_deferred(
        &self,
    ) -> Option<(FinishedRecording, Option<TranscriptJob>)> {
        self.defer_text_on_eof.store(true, Ordering::Release);
        if let Some(mut killer) = self.child_killer.lock().unwrap().take() {
            let _ = killer.kill();
        }
        if let Some(input) = &self.input {
            input.close();
        }
        *self.pty_master.lock().unwrap() = None;
        if let Some(handle) = self.reader_thread.lock().unwrap().take() {
            let _ = handle.join();
        }
        self.stop_recording_deferred()
    }

    /// Gracefully tear down the PTY, drain queued output bytes from the reader thread,
    /// and synchronously finalize any active recording + `.txt` transcript.
    pub fn shutdown_and_stop_recording(&self) -> Option<FinishedRecording> {
        if let Some(mut killer) = self.child_killer.lock().unwrap().take() {
            let _ = killer.kill();
        }
        if let Some(input) = &self.input {
            input.close();
        }
        *self.pty_master.lock().unwrap() = None;
        if let Some(handle) = self.reader_thread.lock().unwrap().take() {
            let _ = handle.join();
        }
        self.stop_recording()
    }
}

/// For the tests in `ui::window_tests`.
#[cfg(all(test, windows))]
impl Pane {
    /// A pane without a program. `writer` gets what is typed into it.
    pub(crate) fn headless_with_writer(id: u64, writer: Box<dyn std::io::Write + Send>) -> Self {
        let backend = SessionBackend::Local {
            shell: None,
            cwd: None,
        };
        let mut pane = Self::new_headless(id, backend, None, 80, 24, b"");
        pane.input = Some(PtyInput::spawn(id, writer).unwrap());
        pane
    }

    /// Give the pane a program to stop with `killer` and a `reader` that ends with its console.
    pub(crate) fn set_program(
        &mut self,
        killer: Box<dyn ChildKiller + Send + Sync>,
        reader: JoinHandle<()>,
    ) {
        *self.child_killer.lock().unwrap() = Some(killer);
        *self.reader_thread.lock().unwrap() = Some(reader);
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        let _ = self.shutdown_and_stop_recording();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How long to wait for a real console. A busy computer can take many seconds to start one,
    /// and the tests go on as soon as it has answered.
    const CONSOLE_WAIT: Duration = Duration::from_secs(90);

    #[test]
    fn reverse_selection_keeps_full_range() {
        let pane = Pane::new_headless(
            1,
            SessionBackend::Local {
                shell: None,
                cwd: None,
            },
            None,
            40,
            10,
            b"abcde\r\n",
        );
        // Forward drag from col 1 ('b') to col 3 ('d')
        pane.start_selection(1, 0, Side::Left, SelectionType::Simple);
        pane.update_selection(3, 0, Side::Right);
        assert_eq!(pane.selected_text().as_deref(), Some("bcd"));

        // Reverse drag from col 3 ('d', right edge) back to col 1 ('b', left edge)
        pane.start_selection(3, 0, Side::Right, SelectionType::Simple);
        pane.update_selection(1, 0, Side::Left);
        assert_eq!(pane.selected_text().as_deref(), Some("bcd"));
    }

    #[test]
    fn sanitize_title_strips_controls_and_bidi() {
        let dirty = "evil\x1b[31m\r\n\u{202E}spoof";
        assert_eq!(sanitize_title(dirty), "evil[31mspoof");
    }

    #[test]
    fn typed_input_reaches_the_program_in_order() {
        #[cfg(target_os = "windows")]
        let argv = ["cmd.exe", "/V:ON", "/C", "set /p X=&echo got_!X!"];
        #[cfg(not(target_os = "windows"))]
        let argv = ["/bin/sh", "-c", "read x; echo got_$x"];
        let pane = Pane::spawn(
            98,
            SessionBackend::Exec {
                argv: argv.map(String::from).to_vec(),
                cwd: Some(std::env::temp_dir()),
            },
            None,
            None,
            80,
            24,
            1000,
            false,
            Arc::new(|| {}),
            Arc::new(|_, _| {}),
        )
        .unwrap();
        for key in ["a", "b", "c", "\r"] {
            pane.write_bytes(key.as_bytes());
        }
        let deadline = Instant::now() + CONSOLE_WAIT;
        loop {
            pane.start_selection(0, 0, Side::Left, SelectionType::Simple);
            pane.update_selection(79, 23, Side::Right);
            let screen = pane.selected_text().unwrap_or_default();
            if screen.contains("got_abc") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "no answer on screen, got: {screen:?}"
            );
            thread::sleep(Duration::from_millis(25));
        }
    }

    #[test]
    fn real_pty_child_exit_drains_recording_and_marks_dead() {
        let tmp = tempfile::TempDir::new().unwrap();
        let cfg = RecordConfig {
            auto_render_text: true,
            write_broker_marker: false,
            fallback_dir: Some(tmp.path().to_path_buf()),
        };
        let snap = BrokerSnapshot::default();
        let paths = BrokerPaths {
            opt: tmp.path().join("opt"),
            home: tmp.path().join("home"),
            wsl_distro: None,
            opt_posix: "/opt/pwn-broker".into(),
            home_posix: "/home/kali/pwn-broker".into(),
        };

        #[cfg(target_os = "windows")]
        let argv = vec![
            "cmd.exe".to_string(),
            "/C".to_string(),
            "echo pwn_term_pty_drain_ok".to_string(),
        ];
        #[cfg(not(target_os = "windows"))]
        let argv = vec![
            "/bin/sh".to_string(),
            "-c".to_string(),
            "echo pwn_term_pty_drain_ok".to_string(),
        ];

        let pane = Pane::spawn(
            99,
            SessionBackend::Exec {
                argv,
                cwd: Some(tmp.path().to_path_buf()),
            },
            Some("dc01".into()),
            None,
            80,
            24,
            1000,
            false,
            Arc::new(|| {}),
            Arc::new(|_, _| {}),
        )
        .unwrap();

        let (_tgt, cast_path) = pane.start_recording(&snap, &paths, &cfg, None).unwrap();

        let deadline = Instant::now() + CONSOLE_WAIT;
        while pane.is_alive() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
        assert!(!pane.is_alive(), "pane must mark dead after child exits");
        // Give reader thread a moment to finalize transcript
        let txt_path = cast_path.with_extension("txt");
        let txt_deadline = Instant::now() + CONSOLE_WAIT;
        while !txt_path.is_file() && Instant::now() < txt_deadline {
            thread::sleep(Duration::from_millis(25));
        }
        assert!(cast_path.is_file(), "cast file must exist");
        assert!(
            txt_path.is_file(),
            "transcript .txt must be rendered on child exit"
        );
    }
}
