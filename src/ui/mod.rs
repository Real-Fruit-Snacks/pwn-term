//! Native `winit` + `softbuffer` desktop application loop with Windows DWM dark titlebar,
//! mouse text selection, Ctrl+Click highlighted token copy, split panes, recording, and palette.

pub mod canvas;
mod composition;
pub mod font;
pub mod icons;
pub mod palette;
pub mod renderer;
#[cfg(all(test, windows))]
mod window_tests;

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::index::Side;
use alacritty_terminal::selection::SelectionType;
use softbuffer::{Context as SoftContext, Surface};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{ImePurpose, Window, WindowAttributes, WindowId};

use crate::broker::model::shell_single_quote;
use crate::broker::paths::BrokerPaths;
use crate::broker::BrokerWatcher;
use crate::config::{Config, Osc52Policy};
use crate::highlight::rules::RuleKind;
use crate::highlight::SemanticHighlighter;
use crate::record::{short_display_path, TranscriptJob};
use crate::terminal::backend::SessionBackend;
use crate::terminal::input::{self, KeyPress};
use crate::terminal::layout::{focus_neighbor, Rect, SplitDir, Tab};
use crate::terminal::{Pane, WakeCallback};
use crate::theme::{Palette, ThemeKind};
use crate::ui::composition::{Composition, KeyboardInput};
use crate::ui::font::{CellMetrics, FontAtlas};
use crate::ui::palette::{CommandPalette, PaletteAction, PaletteCategory, PlaceholderPrompt};
use crate::ui::renderer::{
    render_frame, render_preedit, scaled_u32, FrameHitMap, SearchState, Toast, ToastKind,
    HORIZON_RULE_H, PANE_HEADER_H, STATUS_HUD_H, TAB_BAR_H,
};

const TOAST_DURATION: Duration = Duration::from_secs(4);
const MAX_OSC52_BYTES: usize = 64 * 1024;

/// Evaluate whether an untrusted remote OSC 52 clipboard write is permitted by policy.
pub fn osc52_allowed(
    policy: Osc52Policy,
    window_focused: bool,
    focused_pane: Option<u64>,
    pane_id: u64,
    byte_len: usize,
) -> bool {
    policy == Osc52Policy::FocusedOnly
        && window_focused
        && focused_pane == Some(pane_id)
        && byte_len <= MAX_OSC52_BYTES
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    Wake,
    CopyClipboard { pane_id: u64, text: String },
    Toast { kind: ToastKind, message: String },
}

pub struct LaunchOptions {
    pub config: Config,
    pub broker_paths: BrokerPaths,
    pub initial_backend: SessionBackend,
    pub initial_target: Option<String>,
    pub start_recording: bool,
}

pub fn run(opts: LaunchOptions) -> Result<(), String> {
    let event_loop: EventLoop<AppEvent> = EventLoop::with_user_event()
        .build()
        .map_err(|e| format!("failed to initialize event loop: {e}"))?;
    let proxy = event_loop.create_proxy();

    let mut app = PwnTermApp::new(opts, proxy);
    event_loop
        .run_app(&mut app)
        .map_err(|e| format!("window loop error: {e}"))
}

struct PwnTermApp {
    config: Config,
    palette: Palette,
    fonts: FontAtlas,
    font_size: f32,
    proxy: EventLoopProxy<AppEvent>,
    broker: BrokerWatcher,
    initial_backend: SessionBackend,
    initial_target: Option<String>,
    start_recording: bool,

    window: Option<Arc<Window>>,
    _soft_ctx: Option<SoftContext<Arc<Window>>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    window_focused: bool,
    scale_factor: f64,

    next_id: u64,
    tabs: Vec<Tab>,
    active_tab: usize,
    panes: HashMap<u64, Pane>,
    highlighter: SemanticHighlighter,
    command_palette: CommandPalette,
    search: SearchState,
    toast: Option<Toast>,
    hit_map: FrameHitMap,
    composition: Composition,
    /// When to turn the input method on again, while it is off to end a composition.
    ime_back_at: Option<Instant>,
    /// Where the input method was last told to put its candidate window.
    ime_area: Option<Rect>,

    modifiers: ModifiersState,
    mouse_pos: (f64, f64),
    dragging_pane: Option<u64>,
    last_click: Option<(Instant, u32, u32, u8)>,
    last_hud_tick: Instant,
    clipboard: Option<arboard::Clipboard>,
    /// Consoles being closed and transcripts being written. The program ends after them.
    background_jobs: Vec<std::thread::JoinHandle<()>>,
}

impl PwnTermApp {
    fn new(opts: LaunchOptions, proxy: EventLoopProxy<AppEvent>) -> Self {
        let wake_proxy = proxy.clone();
        let allow_wsl_exec = opts.initial_backend.is_wsl();
        let broker = BrokerWatcher::start(
            opts.broker_paths,
            opts.config.broker.poll_ms,
            opts.config.broker.ipc_endpoint.as_deref(),
            allow_wsl_exec,
            opts.config.backend.wsl_user.clone(),
            Some(Box::new(move || {
                let _ = wake_proxy.send_event(AppEvent::Wake);
            })),
        );
        let snap = broker.snapshot();
        let palette = opts.config.theme.palette();
        let fonts = FontAtlas::new(opts.config.font.custom_mono_path.as_deref());
        let font_size = opts.config.font.size;
        let highlighter = SemanticHighlighter::new(opts.config.highlight.clone(), Some(&snap));

        Self {
            config: opts.config,
            palette,
            fonts,
            font_size,
            proxy,
            broker,
            initial_backend: opts.initial_backend,
            initial_target: opts.initial_target,
            start_recording: opts.start_recording,
            window: None,
            _soft_ctx: None,
            surface: None,
            window_focused: true,
            scale_factor: 1.0,
            next_id: 1,
            tabs: Vec::new(),
            active_tab: 0,
            panes: HashMap::new(),
            highlighter,
            command_palette: CommandPalette::default(),
            search: SearchState::default(),
            toast: None,
            hit_map: FrameHitMap::default(),
            composition: Composition::default(),
            ime_back_at: None,
            ime_area: None,
            modifiers: ModifiersState::empty(),
            mouse_pos: (0.0, 0.0),
            dragging_pane: None,
            last_click: None,
            last_hud_tick: Instant::now(),
            clipboard: arboard::Clipboard::new().ok(),
            background_jobs: Vec::new(),
        }
    }

    /// Run `job` off the window's thread. It shows toasts with the function it is given.
    fn run_in_background(
        &mut self,
        name: &str,
        job: impl FnOnce(&dyn Fn(ToastKind, String)) + Send + 'static,
    ) {
        self.background_jobs.retain(|h| !h.is_finished());
        let proxy = self.proxy.clone();
        let toast = move |kind, message| {
            let _ = proxy.send_event(AppEvent::Toast { kind, message });
        };
        if let Ok(handle) = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || job(&toast))
        {
            self.background_jobs.push(handle);
        }
    }

    fn spawn_transcript_job(&mut self, job: TranscriptJob) {
        self.run_in_background("pwn-term-casttext", |toast| write_transcript(job, toast));
    }

    /// Stop a pane's program and finish its recording. On a busy machine Windows can take
    /// many seconds to end a console, so the window doesn't wait for it.
    fn shut_down_pane(&mut self, pane: Pane) {
        // Without a thread the pane is dropped here, which does the same and waits.
        self.run_in_background("pwn-term-close", move |toast| {
            let Some((done, job)) = pane.shutdown_and_stop_recording_deferred() else {
                return;
            };
            if let Some(warn) = done.warning {
                toast(ToastKind::Warn, warn);
            } else {
                let txt_note = if done.text_path.is_some() {
                    " + .txt"
                } else if job.is_some() {
                    " (rendering .txt)"
                } else {
                    ""
                };
                toast(
                    ToastKind::Ok,
                    format!(
                        "saved {}{} ({})",
                        short_display_path(&done.cast_path),
                        txt_note,
                        crate::record::format_duration(done.duration_secs)
                    ),
                );
            }
            if let Some(job) = job {
                write_transcript(job, toast);
            }
        });
    }

    fn join_background_jobs(&mut self) {
        for handle in self.background_jobs.drain(..) {
            let _ = handle.join();
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn metrics(&self) -> CellMetrics {
        let scaled = self.font_size * self.scale_factor as f32;
        self.fonts
            .cell_metrics(scaled, self.config.font.line_height)
    }

    fn show_toast(&mut self, kind: ToastKind, msg: impl Into<String>) {
        self.toast = Some(Toast {
            kind,
            message: msg.into(),
            created: Instant::now(),
        });
        self.request_redraw();
    }

    fn request_redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    fn wake_callback(&self) -> WakeCallback {
        let p = self.proxy.clone();
        Arc::new(move || {
            let _ = p.send_event(AppEvent::Wake);
        })
    }

    fn clipboard_callback(&self) -> Arc<dyn Fn(u64, String) + Send + Sync> {
        let p = self.proxy.clone();
        Arc::new(move |pane_id, text| {
            let _ = p.send_event(AppEvent::CopyClipboard { pane_id, text });
        })
    }

    fn set_clipboard(&mut self, text: &str) {
        if let Some(cb) = self.clipboard.as_mut() {
            let _ = cb.set_text(text.to_string());
        }
    }

    fn get_clipboard(&mut self) -> Option<String> {
        self.clipboard.as_mut()?.get_text().ok()
    }

    fn spawn_pane(
        &mut self,
        backend: SessionBackend,
        target_tag: Option<String>,
        cols: u16,
        rows: u16,
    ) -> Result<u64, String> {
        if backend.is_wsl() {
            self.broker.enable_wsl_exec();
        }
        let id = self.alloc_id();
        let snap = self.broker.snapshot();
        let effective_target = target_tag.or_else(|| snap.current_target().map(|t| t.name.clone()));
        let target_ip = effective_target
            .as_deref()
            .and_then(|name| snap.target_by_name(name))
            .and_then(|t| t.primary_address())
            .map(String::from);

        let pane = Pane::spawn(
            id,
            backend,
            effective_target,
            target_ip.as_deref(),
            cols,
            rows,
            self.config.window.scrollback_lines,
            true,
            self.wake_callback(),
            self.clipboard_callback(),
        )?;
        self.panes.insert(id, pane);
        Ok(id)
    }

    fn focused_pane_id(&self) -> Option<u64> {
        self.tabs.get(self.active_tab).map(|t| t.focused)
    }

    fn active_pane(&self) -> Option<&Pane> {
        self.focused_pane_id().and_then(|id| self.panes.get(&id))
    }

    fn active_pane_mut(&mut self) -> Option<&mut Pane> {
        let id = self.focused_pane_id()?;
        self.panes.get_mut(&id)
    }

    fn workspace_rect(&self) -> Rect {
        let (w, h) = self
            .window
            .as_ref()
            .map(|w| {
                let sz = w.inner_size();
                (sz.width, sz.height)
            })
            .unwrap_or((self.config.window.width, self.config.window.height));
        let top = scaled_u32(TAB_BAR_H, self.scale_factor)
            + scaled_u32(HORIZON_RULE_H, self.scale_factor).max(2);
        let hud = scaled_u32(STATUS_HUD_H, self.scale_factor);
        Rect {
            x: 0,
            y: top,
            w,
            h: h.saturating_sub(top + hud),
        }
    }

    fn sync_pane_sizes(&mut self) {
        let ws = self.workspace_rect();
        let metrics = self.metrics();
        let pad = scaled_u32(self.config.window.padding_px, self.scale_factor);
        let pane_hdr = scaled_u32(PANE_HEADER_H, self.scale_factor);

        let Some(tab) = self.tabs.get(self.active_tab) else {
            return;
        };
        let div_px = scaled_u32(1, self.scale_factor).max(1);
        let rects = tab.layout(ws, div_px);
        let multi = rects.len() > 1;
        let zoomed = tab.zoomed;

        for (pid, rect) in rects {
            if let Some(pane) = self.panes.get_mut(&pid) {
                let has_hdr =
                    multi || pane.target_tag.is_some() || pane.recorder.is_recording() || zoomed;
                let hdr_h = if has_hdr { pane_hdr } else { 0 };
                let inner_w = rect.w.saturating_sub(pad * 2);
                let inner_h = rect.h.saturating_sub(hdr_h + pad * 2);
                let cols = (inner_w / metrics.cell_w.max(1)).max(10) as u16;
                let rows = (inner_h / metrics.cell_h.max(1)).max(4) as u16;
                pane.resize(cols, rows);
            }
        }
    }

    fn new_tab(&mut self, backend: SessionBackend, target_tag: Option<String>) {
        let (cols, rows) = self.estimate_full_grid();
        match self.spawn_pane(backend, target_tag, cols, rows) {
            Ok(pid) => {
                let tid = self.alloc_id();
                self.tabs.push(Tab::new(tid, pid));
                self.active_tab = self.tabs.len() - 1;
                self.sync_pane_sizes();
                self.request_redraw();
            }
            Err(err) => self.show_toast(ToastKind::Fail, err),
        }
    }

    fn split_active(
        &mut self,
        dir: SplitDir,
        backend_override: Option<SessionBackend>,
    ) -> Option<u64> {
        let cur_id = self.focused_pane_id()?;
        let (backend, tag) = {
            let p = self.panes.get(&cur_id)?;
            (
                backend_override.unwrap_or_else(|| p.backend.clone()),
                p.target_tag.clone(),
            )
        };
        let (cols, rows) = self.estimate_full_grid();
        match self.spawn_pane(backend, tag, (cols / 2).max(20), (rows / 2).max(8)) {
            Ok(new_id) => {
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.zoomed = false;
                    tab.root.split_pane(cur_id, dir, new_id);
                    tab.focused = new_id;
                }
                self.sync_pane_sizes();
                self.request_redraw();
                Some(new_id)
            }
            Err(err) => {
                self.show_toast(ToastKind::Fail, err);
                None
            }
        }
    }

    fn close_pane(&mut self, pane_id: u64, event_loop: &ActiveEventLoop) {
        if let Some(pane) = self.panes.remove(&pane_id) {
            self.shut_down_pane(pane);
        }
        // Remove pane from whichever tab owns it
        let mut empty_tab: Option<usize> = None;
        for (idx, tab) in self.tabs.iter_mut().enumerate() {
            if tab.root.contains(pane_id) {
                let old = tab.root.clone();
                match old.remove_pane(pane_id) {
                    Some(next_root) => {
                        let mut ids = Vec::new();
                        next_root.pane_ids(&mut ids);
                        tab.root = next_root;
                        tab.zoomed = false;
                        if tab.focused == pane_id {
                            tab.focused = *ids.first().unwrap_or(&0);
                        }
                    }
                    None => {
                        empty_tab = Some(idx);
                    }
                }
                break;
            }
        }
        if let Some(idx) = empty_tab {
            self.tabs.remove(idx);
            if self.tabs.is_empty() {
                self.join_background_jobs();
                event_loop.exit();
                return;
            }
            if self.active_tab >= self.tabs.len() {
                self.active_tab = self.tabs.len() - 1;
            }
        }
        self.sync_pane_sizes();
        self.request_redraw();
    }

    fn reap_dead_panes(&mut self, event_loop: &ActiveEventLoop) {
        let dead: Vec<u64> = self
            .panes
            .iter()
            .filter(|(_, p)| !p.is_alive())
            .map(|(&id, _)| id)
            .collect();
        for pid in dead {
            self.close_pane(pid, event_loop);
        }
    }

    fn estimate_full_grid(&self) -> (u16, u16) {
        let ws = self.workspace_rect();
        let m = self.metrics();
        let cols = (ws.w.saturating_sub(self.config.window.padding_px * 2) / m.cell_w.max(1))
            .max(40) as u16;
        let rows = (ws.h.saturating_sub(self.config.window.padding_px * 2) / m.cell_h.max(1))
            .max(12) as u16;
        (cols, rows)
    }

    fn toggle_recording_active(&mut self) {
        let Some(pid) = self.focused_pane_id() else {
            return;
        };
        let is_rec = self
            .panes
            .get(&pid)
            .is_some_and(|p| p.recorder.is_recording());
        if is_rec {
            if let Some((done, job)) = self
                .panes
                .get(&pid)
                .and_then(|p| p.stop_recording_deferred())
            {
                if let Some(warn) = done.warning {
                    self.show_toast(ToastKind::Warn, warn);
                } else {
                    let txt_note = if done.text_path.is_some() {
                        " + .txt"
                    } else if job.is_some() {
                        " (rendering .txt)"
                    } else {
                        ""
                    };
                    self.show_toast(
                        ToastKind::Ok,
                        format!(
                            "recording saved: {}{} ({})",
                            short_display_path(&done.cast_path),
                            txt_note,
                            crate::record::format_duration(done.duration_secs)
                        ),
                    );
                }
                if let Some(job) = job {
                    self.spawn_transcript_job(job);
                }
                self.sync_pane_sizes();
            }
        } else {
            let snap = self.broker.snapshot();
            let paths = self.broker.paths();
            let cfg = self.config.record.clone();
            let ipc = self.broker.ipc().cloned();
            let res = self
                .panes
                .get(&pid)
                .map(|p| p.start_recording(&snap, &paths, &cfg, ipc));
            match res {
                Some(Ok((target, cast))) => {
                    self.show_toast(
                        ToastKind::Ok,
                        format!("recording {} -> {}", target, short_display_path(&cast)),
                    );
                    self.sync_pane_sizes();
                }
                Some(Err(err)) => self.show_toast(ToastKind::Fail, err),
                None => {}
            }
        }
    }

    fn cycle_theme(&mut self) {
        let next = self.palette.kind.next();
        self.palette = next.palette();
        self.apply_window_chrome_theme(next);
        self.show_toast(ToastKind::Info, format!("theme: {}", next.label()));
    }

    fn apply_window_chrome_theme(&self, kind: ThemeKind) {
        #[cfg(target_os = "windows")]
        if let Some(win) = &self.window {
            apply_windows_dwm(win, kind.is_dark(), self.palette.dwm_caption_color());
        }
        #[cfg(not(target_os = "windows"))]
        let _ = kind;
    }

    fn open_palette(&mut self, cat: PaletteCategory) {
        // Playbooks edited since the last scan show up as soon as the search is typed.
        self.broker.look_again();
        let snap = self.broker.snapshot();
        let pane_target = self
            .active_pane()
            .and_then(|p| p.target_tag.as_deref())
            .and_then(|n| snap.target_by_name(n));
        let is_rec = self
            .active_pane()
            .is_some_and(|p| p.recorder.is_recording());
        let hl_on = self.highlighter.enabled();
        self.command_palette.open_with(
            cat,
            &snap,
            pane_target,
            is_rec,
            hl_on,
            self.config.broker.default_lport,
        );
        self.request_redraw();
    }

    fn execute_palette_action(&mut self, action: PaletteAction) {
        match action {
            PaletteAction::InsertText(text) => {
                self.command_palette.close();
                if let Some(pane) = self.active_pane() {
                    pane.paste_text(&text);
                }
            }
            PaletteAction::InsertPlaybookCommand {
                raw_template,
                real_vars,
                display_vars,
                pending,
                real_ready,
            } => {
                // If any template `<Placeholder>` was unfilled, prompt inline using the raw template
                // + auto-filled variable maps so substituted secrets are never rescanned or leaked.
                if !pending.is_empty() {
                    self.command_palette.placeholder_prompt = Some(PlaceholderPrompt {
                        raw_template,
                        real_vars,
                        display_vars,
                        pending,
                        index: 0,
                        values: std::collections::BTreeMap::new(),
                        current_input: String::new(),
                    });
                    self.request_redraw();
                    return;
                }
                self.command_palette.close();
                if let Some(pane) = self.active_pane() {
                    pane.paste_text(&real_ready);
                }
            }
            PaletteAction::RunCommand(cmd) => {
                self.command_palette.close();
                if let Some(pane) = self.active_pane() {
                    pane.write_bytes(format!("{cmd}\r").as_bytes());
                }
            }
            PaletteAction::CopyText(text) => {
                self.command_palette.close();
                self.set_clipboard(&text);
                self.show_toast(ToastKind::Ok, format!("copied {text}"));
            }
            PaletteAction::TagPaneTarget(tgt) => {
                self.command_palette.close();
                let label = tgt.clone().unwrap_or_else(|| "default".to_string());
                if let Some(pane) = self.active_pane_mut() {
                    pane.target_tag = tgt;
                }
                self.sync_pane_sizes();
                self.show_toast(ToastKind::Ok, format!("pane target -> {label}"));
            }
            PaletteAction::CdToTarget {
                target,
                folder_posix,
            } => {
                self.command_palette.close();
                let quoted = shell_single_quote(&folder_posix);
                if let Some(pane) = self.active_pane_mut() {
                    pane.target_tag = Some(target.clone());
                    pane.write_bytes(format!("cd {quoted}\r").as_bytes());
                }
                self.sync_pane_sizes();
                self.show_toast(ToastKind::Ok, format!("pane target -> {target}"));
            }
            PaletteAction::OpenPlaybook(rel) => {
                self.command_palette.active_playbook = Some(rel);
                self.command_palette.query.clear();
                self.command_palette.selected = 0;
                self.command_palette.scroll = 0;
                self.rebuild_palette();
            }
            PaletteAction::ToggleRecording => {
                self.command_palette.close();
                self.toggle_recording_active();
            }
            PaletteAction::ToggleHighlight => {
                self.command_palette.close();
                let on = self.highlighter.toggle();
                self.show_toast(
                    ToastKind::Info,
                    if on {
                        "semantic highlighting ON"
                    } else {
                        "semantic highlighting OFF"
                    },
                );
            }
            PaletteAction::CycleTheme => {
                self.command_palette.close();
                self.cycle_theme();
            }
            PaletteAction::SplitHorizontal => {
                self.command_palette.close();
                self.split_active(SplitDir::Horizontal, None);
            }
            PaletteAction::SplitVertical => {
                self.command_palette.close();
                self.split_active(SplitDir::Vertical, None);
            }
            PaletteAction::NewTabDefault => {
                self.command_palette.close();
                self.new_tab(self.initial_backend.clone(), None);
            }
            PaletteAction::NewTabLocal => {
                self.command_palette.close();
                self.new_tab(
                    SessionBackend::Local {
                        shell: self.config.backend.local_shell.clone(),
                        cwd: None,
                    },
                    None,
                );
            }
            PaletteAction::ToggleZoom => {
                self.command_palette.close();
                if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                    tab.zoomed = !tab.zoomed;
                }
                self.sync_pane_sizes();
            }
            PaletteAction::OpenBrokerPrompt => {
                self.command_palette.close();
                let snap = self.broker.snapshot();
                let cmd = if let Some(b) = &snap.active_box {
                    format!("pwn-broker resume {}", shell_single_quote(&b.name))
                } else {
                    "pwn-broker status".to_string()
                };
                if let Some(new_id) = self.split_active(SplitDir::Horizontal, None) {
                    if let Some(pane) = self.panes.get(&new_id) {
                        pane.paste_text(&cmd);
                    }
                }
            }
            PaletteAction::OpenNotesPane => {
                self.command_palette.close();
                let snap = self.broker.snapshot();
                let Some(b) = &snap.active_box else {
                    self.show_toast(ToastKind::Warn, "no active box open in pwn-broker");
                    return;
                };
                let note_posix = format!("{}/notes.md", b.folder_posix);
                let vimrc_posix = format!("{}/vim/vimrc", self.broker.paths().opt_posix);
                let cmd = format!(
                    "vim -u {} {}",
                    shell_single_quote(&vimrc_posix),
                    shell_single_quote(&note_posix)
                );
                if let Some(new_id) = self.split_active(SplitDir::Horizontal, None) {
                    if let Some(pane) = self.panes.get(&new_id) {
                        pane.paste_text(&cmd);
                    }
                }
            }
            PaletteAction::RefreshBroker => {
                self.command_palette.close();
                let snap = self.broker.refresh_now();
                self.highlighter.sync_broker(&snap);
                self.show_toast(ToastKind::Ok, "pwn-broker state refreshed");
            }
        }
        self.request_redraw();
    }

    fn rebuild_palette(&mut self) {
        let snap = self.broker.snapshot();
        let pane_target = self
            .active_pane()
            .and_then(|p| p.target_tag.as_deref())
            .and_then(|n| snap.target_by_name(n));
        let is_rec = self
            .active_pane()
            .is_some_and(|p| p.recorder.is_recording());
        let hl_on = self.highlighter.enabled();
        self.command_palette.rebuild(
            &snap,
            pane_target,
            is_rec,
            hl_on,
            self.config.broker.default_lport,
        );
    }

    fn handle_key(&mut self, event: KeyPress, event_loop: &ActiveEventLoop) {
        // The input method took this key and sends the text it makes from it.
        if event.logical_key == Key::Named(NamedKey::Process) {
            return;
        }
        let ctrl = self.modifiers.control_key();
        let shift = self.modifiers.shift_key();
        let alt = self.modifiers.alt_key();

        // 1. Command Palette modal input
        if self.command_palette.open {
            self.handle_palette_key(&event);
            return;
        }

        // 2. Viewport Search bar input
        if self.search.open && self.handle_search_key(&event) {
            return;
        }

        // 3. Global shortcuts
        if ctrl && !alt {
            if let Key::Character(c) = &event.logical_key {
                let ch = c.to_ascii_lowercase();
                if shift {
                    match ch.as_str() {
                        "p" => {
                            self.open_palette(PaletteCategory::All);
                            return;
                        }
                        "g" => {
                            self.open_palette(PaletteCategory::Targets);
                            return;
                        }
                        "u" => {
                            self.open_palette(PaletteCategory::Creds);
                            return;
                        }
                        "b" => {
                            self.open_palette(PaletteCategory::Playbooks);
                            return;
                        }
                        "s" => {
                            self.open_palette(PaletteCategory::Serve);
                            return;
                        }
                        "r" => {
                            self.toggle_recording_active();
                            return;
                        }
                        "h" => {
                            let on = self.highlighter.toggle();
                            self.show_toast(
                                ToastKind::Info,
                                if on {
                                    "semantic highlighting ON"
                                } else {
                                    "semantic highlighting OFF"
                                },
                            );
                            return;
                        }
                        "l" => {
                            self.cycle_theme();
                            return;
                        }
                        "t" => {
                            let backend = self
                                .active_pane()
                                .map(|p| p.backend.clone())
                                .unwrap_or_else(|| self.initial_backend.clone());
                            self.new_tab(backend, None);
                            return;
                        }
                        "w" => {
                            if let Some(pid) = self.focused_pane_id() {
                                self.close_pane(pid, event_loop);
                            }
                            return;
                        }
                        "d" => {
                            self.split_active(SplitDir::Horizontal, None);
                            return;
                        }
                        "e" => {
                            self.split_active(SplitDir::Vertical, None);
                            return;
                        }
                        "z" => {
                            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                                tab.zoomed = !tab.zoomed;
                            }
                            self.sync_pane_sizes();
                            self.request_redraw();
                            return;
                        }
                        "f" => {
                            self.search.open = !self.search.open;
                            self.request_redraw();
                            return;
                        }
                        "c" => {
                            if let Some(txt) = self.active_pane().and_then(|p| p.selected_text()) {
                                if !txt.is_empty() {
                                    self.set_clipboard(&txt);
                                    self.show_toast(
                                        ToastKind::Ok,
                                        format!("copied {} chars", txt.chars().count()),
                                    );
                                }
                            }
                            return;
                        }
                        "v" => {
                            if let Some(txt) = self.get_clipboard() {
                                if let Some(pane) = self.active_pane() {
                                    pane.paste_text(&txt);
                                }
                            }
                            return;
                        }
                        "+" | "=" => {
                            self.font_size = (self.font_size + 1.0).min(32.0);
                            self.sync_pane_sizes();
                            self.request_redraw();
                            return;
                        }
                        _ => {}
                    }
                } else {
                    match ch.as_str() {
                        "k" if self.config.window.ctrl_k_opens_palette
                            && !self.active_pane().is_some_and(Pane::is_alt_screen) =>
                        {
                            self.open_palette(PaletteCategory::All);
                            return;
                        }
                        "=" | "+" => {
                            self.font_size = (self.font_size + 1.0).min(32.0);
                            self.sync_pane_sizes();
                            self.request_redraw();
                            return;
                        }
                        "-" => {
                            self.font_size = (self.font_size - 1.0).max(9.0);
                            self.sync_pane_sizes();
                            self.request_redraw();
                            return;
                        }
                        "0" => {
                            self.font_size = self.config.font.size;
                            self.sync_pane_sizes();
                            self.request_redraw();
                            return;
                        }
                        _ => {}
                    }
                }
            }
            if matches!(event.logical_key, Key::Named(NamedKey::Tab)) && !self.tabs.is_empty() {
                if shift {
                    self.active_tab = (self.active_tab + self.tabs.len() - 1) % self.tabs.len();
                } else {
                    self.active_tab = (self.active_tab + 1) % self.tabs.len();
                }
                self.sync_pane_sizes();
                self.request_redraw();
                return;
            }
        }

        // Shift+PageUp / Shift+PageDown scrollback
        if shift && !ctrl && !alt {
            match event.logical_key {
                Key::Named(NamedKey::PageUp) => {
                    if let Some(p) = self.active_pane() {
                        p.scroll_display(12);
                        self.request_redraw();
                    }
                    return;
                }
                Key::Named(NamedKey::PageDown) => {
                    if let Some(p) = self.active_pane() {
                        p.scroll_display(-12);
                        self.request_redraw();
                    }
                    return;
                }
                Key::Named(NamedKey::Insert) => {
                    if let Some(txt) = self.get_clipboard() {
                        if let Some(pane) = self.active_pane() {
                            pane.paste_text(&txt);
                        }
                    }
                    return;
                }
                _ => {}
            }
        }

        // Alt+Arrow (focus neighbor split), Alt+Shift+Arrow (resize split), Alt+1..9 (switch tab)
        if alt && !ctrl {
            match &event.logical_key {
                Key::Named(NamedKey::ArrowLeft) => {
                    self.handle_split_arrow(-1, 0, shift);
                    return;
                }
                Key::Named(NamedKey::ArrowRight) => {
                    self.handle_split_arrow(1, 0, shift);
                    return;
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.handle_split_arrow(0, -1, shift);
                    return;
                }
                Key::Named(NamedKey::ArrowDown) => {
                    self.handle_split_arrow(0, 1, shift);
                    return;
                }
                Key::Character(c) if !shift => {
                    if let Some(digit) = c.chars().next().and_then(|ch| ch.to_digit(10)) {
                        if (1..=9).contains(&digit) {
                            let idx = (digit - 1) as usize;
                            if idx < self.tabs.len() {
                                self.active_tab = idx;
                                self.sync_pane_sizes();
                                self.request_redraw();
                                return;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        // 4. Forward key to active PTY
        if let Some(pane) = self.active_pane() {
            let mode = pane.mode();
            if let Some(bytes) = input::encode_key(&event, self.modifiers, mode) {
                pane.scroll_to_bottom();
                pane.clear_selection();
                pane.write_bytes(&bytes);
                self.request_redraw();
            }
        }
    }

    fn handle_ime(&mut self, event: Ime) {
        self.end_composition_left_behind();
        if self.ime_back_at.is_some() {
            return;
        }
        if event == Ime::Enabled {
            self.ime_area = None;
        }
        if let Some(text) = self.composition.handle(event) {
            self.insert_composed_text(&text);
        }
        self.request_redraw();
    }

    /// The input that has the keyboard, in the order in which `handle_key` offers them a key.
    fn keyboard_input(&self) -> KeyboardInput {
        if !self.window_focused {
            KeyboardInput::None
        } else if let Some(prompt) = &self.command_palette.placeholder_prompt {
            KeyboardInput::Prompt {
                index: prompt.index,
                secret: prompt.is_current_secret(),
            }
        } else if self.command_palette.open {
            KeyboardInput::Palette
        } else if self.search.open {
            KeyboardInput::Search
        } else {
            self.focused_pane_id()
                .map_or(KeyboardInput::None, KeyboardInput::Pane)
        }
    }

    /// Throw away text that was being composed in an input that lost the keyboard since the
    /// last event, whatever the reason: a closed prompt, another tab or pane, another window.
    fn end_composition_left_behind(&mut self) {
        if !self.composition.move_to(self.keyboard_input()) {
            return;
        }
        if let Some(window) = &self.window {
            self.ime_back_at = cancel_composition(window).map(|pause| Instant::now() + pause);
        }
        self.request_redraw();
    }

    /// The text being composed and the caret in it, as they are drawn.
    fn shown_preedit(&self) -> Option<(String, Option<usize>)> {
        let (text, caret) = self.composition.text_in(self.keyboard_input())?;
        // A composed secret is hidden like a typed one.
        if self.command_palette.open && self.command_palette.masks_typing() {
            return Some(("•".repeat(text.chars().count()), None));
        }
        Some((text.to_string(), caret))
    }

    /// Put finished input method text where typed keys would go.
    fn insert_composed_text(&mut self, text: &str) {
        if self.command_palette.open {
            if self.command_palette.type_text(text) {
                self.rebuild_palette();
            }
        } else if self.search.open {
            self.search
                .query
                .extend(text.chars().filter(|c| !c.is_control()));
            self.search.active_match = 0;
        } else if let Some(pane) = self.active_pane() {
            let typed: String = text.chars().filter(|c| !c.is_control()).collect();
            pane.scroll_to_bottom();
            pane.clear_selection();
            pane.write_bytes(typed.as_bytes());
        }
    }

    fn handle_split_arrow(&mut self, dx: i32, dy: i32, resize: bool) {
        let ws = self.workspace_rect();
        if let Some(tab) = self.tabs.get_mut(self.active_tab) {
            if resize {
                let (dir, delta) = if dx != 0 {
                    (SplitDir::Horizontal, dx as f32 * 0.05)
                } else {
                    (SplitDir::Vertical, dy as f32 * 0.05)
                };
                tab.root.resize_pane(tab.focused, dir, delta);
                self.sync_pane_sizes();
            } else {
                let div_px = scaled_u32(1, self.scale_factor).max(1);
                let rects = tab.layout(ws, div_px);
                if let Some(next) = focus_neighbor(&rects, tab.focused, dx, dy) {
                    tab.focused = next;
                }
            }
            self.request_redraw();
        }
    }

    fn handle_palette_key(&mut self, event: &KeyPress) {
        // Inline placeholder editor mode
        if self.command_palette.placeholder_prompt.is_some() {
            match &event.logical_key {
                Key::Named(NamedKey::Escape) => {
                    self.command_palette.placeholder_prompt = None;
                    self.rebuild_palette();
                }
                Key::Named(NamedKey::Tab) => {
                    self.command_palette.reveal_secrets = !self.command_palette.reveal_secrets;
                    self.rebuild_palette();
                }
                Key::Named(NamedKey::Enter) => {
                    if let Some(finished) = self
                        .command_palette
                        .placeholder_prompt
                        .as_mut()
                        .and_then(|p| p.commit_current())
                    {
                        self.command_palette.close();
                        if let Some(pane) = self.active_pane() {
                            pane.paste_text(&finished);
                        }
                    }
                }
                Key::Named(NamedKey::Backspace) => {
                    if let Some(prompt) = self.command_palette.placeholder_prompt.as_mut() {
                        prompt.current_input.pop();
                    }
                }
                Key::Named(NamedKey::Space) => {
                    if let Some(prompt) = self.command_palette.placeholder_prompt.as_mut() {
                        prompt.current_input.push(' ');
                    }
                }
                _ => {
                    if let Some(txt) = event.text.as_deref() {
                        self.command_palette.type_text(txt);
                    }
                }
            }
            self.request_redraw();
            return;
        }

        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                if self.command_palette.active_playbook.is_some() {
                    self.command_palette.active_playbook = None;
                    self.command_palette.query = "?".to_string();
                    self.rebuild_palette();
                } else {
                    self.command_palette.close();
                }
            }
            Key::Named(NamedKey::ArrowDown) => self.command_palette.move_selection(1),
            Key::Named(NamedKey::ArrowUp) => self.command_palette.move_selection(-1),
            Key::Named(NamedKey::PageDown) => self.command_palette.move_selection(8),
            Key::Named(NamedKey::PageUp) => self.command_palette.move_selection(-8),
            Key::Named(NamedKey::Tab) => {
                self.command_palette.reveal_secrets = !self.command_palette.reveal_secrets;
                self.rebuild_palette();
            }
            Key::Named(NamedKey::Enter) => {
                if let Some(item) = self.command_palette.selected_item().cloned() {
                    self.execute_palette_action(item.action);
                }
                return;
            }
            Key::Named(NamedKey::Backspace) => {
                if self.command_palette.query.is_empty()
                    && self.command_palette.active_playbook.is_some()
                {
                    self.command_palette.active_playbook = None;
                    self.command_palette.query = "?".to_string();
                } else {
                    self.command_palette.query.pop();
                }
                self.rebuild_palette();
            }
            Key::Named(NamedKey::Space) => {
                self.command_palette.query.push(' ');
                self.rebuild_palette();
            }
            _ => {
                // Allow normal typing AND Windows AltGr (Ctrl+Alt producing printable chars).
                let is_altgr = self.modifiers.control_key() && self.modifiers.alt_key();
                let allow_text =
                    is_altgr || (!self.modifiers.control_key() && !self.modifiers.alt_key());
                if allow_text {
                    if let Some(txt) = event.text.as_deref() {
                        if self.command_palette.type_text(txt) {
                            self.rebuild_palette();
                        }
                    }
                }
            }
        }
        self.request_redraw();
    }

    fn handle_search_key(&mut self, event: &KeyPress) -> bool {
        let ctrl = self.modifiers.control_key();
        let alt = self.modifiers.alt_key();
        let shift = self.modifiers.shift_key();
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => {
                self.search.open = false;
                self.search.query.clear();
                self.search.active_match = 0;
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Backspace) => {
                self.search.query.pop();
                self.search.active_match = 0;
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Space) => {
                self.search.query.push(' ');
                self.search.active_match = 0;
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::Enter) => {
                let total = self.hit_map.search_matches;
                if total > 0 {
                    if shift {
                        self.search.active_match = (self.search.active_match + total - 1) % total;
                    } else {
                        self.search.active_match = (self.search.active_match + 1) % total;
                    }
                } else {
                    self.search.open = false;
                }
                self.request_redraw();
                true
            }
            Key::Named(NamedKey::ArrowDown) => {
                let total = self.hit_map.search_matches;
                if total > 0 {
                    self.search.active_match = (self.search.active_match + 1) % total;
                    self.request_redraw();
                }
                true
            }
            Key::Named(NamedKey::ArrowUp) => {
                let total = self.hit_map.search_matches;
                if total > 0 {
                    self.search.active_match = (self.search.active_match + total - 1) % total;
                    self.request_redraw();
                }
                true
            }
            Key::Character(c) if ctrl && !alt && c.eq_ignore_ascii_case("v") => {
                if let Some(txt) = self.get_clipboard() {
                    for ch in txt.chars().filter(|ch| !ch.is_control()) {
                        self.search.query.push(ch);
                    }
                    self.search.active_match = 0;
                    self.request_redraw();
                }
                true
            }
            _ => {
                let is_altgr = ctrl && alt;
                if is_altgr || (!ctrl && !alt) {
                    if let Some(txt) = event.text.as_deref() {
                        for ch in txt.chars().filter(|c| !c.is_control()) {
                            self.search.query.push(ch);
                        }
                        self.search.active_match = 0;
                        self.request_redraw();
                    }
                }
                // Swallow all keys while the search bar has focus so arrows/Tab/shortcuts never leak to the PTY.
                true
            }
        }
    }

    fn handle_mouse_button(&mut self, state: ElementState, button: MouseButton) {
        let px = self.mouse_pos.0.max(0.0) as u32;
        let py = self.mouse_pos.1.max(0.0) as u32;

        if state == ElementState::Released {
            if button == MouseButton::Left {
                if let Some(pid) = self.dragging_pane.take() {
                    if self.config.window.copy_on_select {
                        if let Some(txt) = self.panes.get(&pid).and_then(|p| p.selected_text()) {
                            if !txt.is_empty() {
                                self.set_clipboard(&txt);
                                self.show_toast(
                                    ToastKind::Ok,
                                    format!("copied {} chars", txt.chars().count()),
                                );
                            }
                        }
                    }
                }
            }
            // Forward mouse release to terminal apps using SGR mouse reporting when not selecting.
            if !self.command_palette.open && !self.search.open && !self.modifiers.shift_key() {
                if let Some(info) = self
                    .hit_map
                    .panes
                    .iter()
                    .find(|p| p.grid_rect.contains(px, py))
                {
                    let metrics = self.metrics();
                    let col = ((px - info.grid_rect.x) / metrics.cell_w.max(1)) as usize;
                    let row = ((py - info.grid_rect.y) / metrics.cell_h.max(1)) as usize;
                    if let Some(pane) = self.panes.get(&info.pane_id) {
                        let btn = match button {
                            MouseButton::Left => Some(0),
                            MouseButton::Middle => Some(1),
                            MouseButton::Right => Some(2),
                            _ => None,
                        };
                        if let Some(code) = btn {
                            if let Some(seq) =
                                input::encode_mouse_event(pane.mode(), code, col, row, false)
                            {
                                pane.write_bytes(&seq);
                            }
                        }
                    }
                }
            }
            return;
        }

        if button == MouseButton::Right {
            // Only paste on right-click when clicking inside an active pane grid with no modal/search open.
            if self.command_palette.open || self.search.open {
                return;
            }
            let target_pane = self
                .hit_map
                .panes
                .iter()
                .find(|p| p.grid_rect.contains(px, py))
                .cloned();
            if let Some(info) = target_pane {
                let metrics = self.metrics();
                let col = ((px - info.grid_rect.x) / metrics.cell_w.max(1)) as usize;
                let row = ((py - info.grid_rect.y) / metrics.cell_h.max(1)) as usize;
                if let Some(pane) = self.panes.get(&info.pane_id) {
                    if !self.modifiers.shift_key() {
                        if let Some(seq) = input::encode_mouse_event(pane.mode(), 2, col, row, true)
                        {
                            pane.write_bytes(&seq);
                            return;
                        }
                    }
                }
                if let Some(txt) = self.get_clipboard() {
                    if let Some(pane) = self.panes.get(&info.pane_id) {
                        pane.paste_text(&txt);
                    }
                }
            }
            return;
        }

        if button != MouseButton::Left {
            return;
        }

        if self.command_palette.open {
            self.command_palette.close();
            self.request_redraw();
            return;
        }

        // Top tab bar hits
        for &(idx, rect) in &self.hit_map.tabs {
            if rect.contains(px, py) {
                self.active_tab = idx;
                self.sync_pane_sizes();
                self.request_redraw();
                return;
            }
        }
        if self
            .hit_map
            .tab_overflow_btn
            .is_some_and(|r| r.contains(px, py))
        {
            if !self.tabs.is_empty() {
                self.active_tab = (self.active_tab + 1) % self.tabs.len();
                self.sync_pane_sizes();
                self.request_redraw();
            }
            return;
        }
        if self.hit_map.new_tab_btn.is_some_and(|r| r.contains(px, py)) {
            let backend = self
                .active_pane()
                .map(|p| p.backend.clone())
                .unwrap_or_else(|| self.initial_backend.clone());
            self.new_tab(backend, None);
            return;
        }
        if self
            .hit_map
            .hl_toggle_btn
            .is_some_and(|r| r.contains(px, py))
        {
            let on = self.highlighter.toggle();
            self.show_toast(
                ToastKind::Info,
                if on {
                    "semantic highlighting ON"
                } else {
                    "semantic highlighting OFF"
                },
            );
            return;
        }
        if self
            .hit_map
            .theme_toggle_btn
            .is_some_and(|r| r.contains(px, py))
        {
            self.cycle_theme();
            return;
        }

        // Pane hit -> focus, Ctrl+Click copy highlighted token, or start selection
        let metrics = self.metrics();
        let pane_hit = self
            .hit_map
            .panes
            .iter()
            .find(|p| p.outer.contains(px, py))
            .cloned();

        if let Some(info) = pane_hit {
            if let Some(tab) = self.tabs.get_mut(self.active_tab) {
                tab.focused = info.pane_id;
            }

            if info.grid_rect.contains(px, py) {
                let cw = metrics.cell_w.max(1);
                let rel_x = px - info.grid_rect.x;
                let col = (rel_x / cw) as usize;
                let side = if (rel_x % cw) * 2 >= cw {
                    Side::Right
                } else {
                    Side::Left
                };
                let row = ((py - info.grid_rect.y) / metrics.cell_h.max(1)) as usize;

                // Ctrl+Click on any highlighted IP, MAC, URL, hash, or hostname -> instant copy!
                if self.modifiers.control_key() {
                    if let Some(spans) = info.row_highlights.get(row) {
                        if let Some(span) = SemanticHighlighter::copyable_span_at(spans, col) {
                            let owned = span.matched_text.clone();
                            let kind = span.kind;
                            self.set_clipboard(&owned);
                            if kind == RuleKind::SecretHash {
                                self.show_toast(
                                    ToastKind::Ok,
                                    format!("copied secret hash ({} chars)", owned.chars().count()),
                                );
                            } else {
                                self.show_toast(ToastKind::Ok, format!("copied {owned}"));
                            }
                            return;
                        }
                    }
                }

                // Forward left-click to terminal apps with mouse reporting enabled (Shift bypasses for selection).
                if !self.modifiers.shift_key() {
                    if let Some(pane) = self.panes.get(&info.pane_id) {
                        if let Some(seq) = input::encode_mouse_event(pane.mode(), 0, col, row, true)
                        {
                            pane.write_bytes(&seq);
                            self.request_redraw();
                            return;
                        }
                    }
                }

                // Detect double/triple click for word/line selection
                let now = Instant::now();
                let click_count = match self.last_click {
                    Some((prev_t, prev_x, prev_y, count))
                        if now.duration_since(prev_t) < Duration::from_millis(400)
                            && px.abs_diff(prev_x) < 6
                            && py.abs_diff(prev_y) < 6 =>
                    {
                        (count % 3) + 1
                    }
                    _ => 1,
                };
                self.last_click = Some((now, px, py, click_count));

                let sel_kind = match click_count {
                    2 => SelectionType::Semantic,
                    3 => SelectionType::Lines,
                    _ => SelectionType::Simple,
                };
                if let Some(pane) = self.panes.get(&info.pane_id) {
                    pane.start_selection(col, row, side, sel_kind);
                    self.dragging_pane = Some(info.pane_id);
                }
            }
            self.request_redraw();
        }
    }

    fn handle_cursor_moved(&mut self, x: f64, y: f64) {
        self.mouse_pos = (x, y);
        if let Some(pid) = self.dragging_pane {
            let px = x.max(0.0) as u32;
            let py = y.max(0.0) as u32;
            let metrics = self.metrics();
            if let Some(info) = self.hit_map.panes.iter().find(|p| p.pane_id == pid) {
                let cw = metrics.cell_w.max(1);
                let rel_x = px.saturating_sub(info.grid_rect.x);
                let col = (rel_x / cw) as usize;
                let side = if (rel_x % cw) * 2 >= cw {
                    Side::Right
                } else {
                    Side::Left
                };
                let row = (py.saturating_sub(info.grid_rect.y) / metrics.cell_h.max(1)) as usize;
                if let Some(pane) = self.panes.get(&pid) {
                    pane.update_selection(col, row, side);
                    self.request_redraw();
                }
            }
        }
    }

    fn redraw(&mut self) {
        let Some(sz) = self.window.as_ref().map(|w| w.inner_size()) else {
            return;
        };
        if sz.width == 0 || sz.height == 0 {
            return;
        }

        // Expire old toasts cleanly and sync broker snapshot before borrowing surface
        if self
            .toast
            .as_ref()
            .is_some_and(|t| t.created.elapsed() >= TOAST_DURATION)
        {
            self.toast = None;
        }

        let snap = self.broker.snapshot();
        self.highlighter.sync_broker(&snap);
        let metrics = self.metrics();
        let shown_preedit = self.shown_preedit();

        let Some(surface) = self.surface.as_mut() else {
            return;
        };
        if let (Some(w), Some(h)) = (NonZeroU32::new(sz.width), NonZeroU32::new(sz.height)) {
            let _ = surface.resize(w, h);
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };

        let hit = render_frame(
            &mut buffer,
            sz.width,
            sz.height,
            &self.palette,
            &mut self.fonts,
            metrics,
            &self.tabs,
            self.active_tab,
            &self.panes,
            &snap,
            &mut self.highlighter,
            &self.command_palette,
            &self.search,
            self.toast.as_ref(),
            self.window_focused,
            self.config.window.padding_px,
            self.scale_factor,
        );
        if let (Some((shown, caret)), Some(cursor)) = (shown_preedit, &hit.text_cursor) {
            render_preedit(
                &mut buffer,
                sz.width,
                sz.height,
                &self.palette,
                &mut self.fonts,
                cursor,
                &shown,
                caret,
                self.scale_factor,
            );
        }
        let _ = buffer.present();
        let ime_area = hit.text_cursor.map(|cursor| cursor.rect);
        if ime_area != self.ime_area {
            if let (Some(window), Some(area)) = (&self.window, ime_area) {
                window.set_ime_cursor_area(
                    PhysicalPosition::new(area.x, area.y),
                    PhysicalSize::new(area.w, area.h),
                );
            }
            self.ime_area = ime_area;
        }
        if hit.palette_visible_rows > 0 {
            self.command_palette.visible_rows = hit.palette_visible_rows;
        }
        self.search.match_count = hit.search_matches;
        self.hit_map = hit;
    }
}

impl ApplicationHandler<AppEvent> for PwnTermApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let (iw, ih, irgba) = icons::product_tile_rgba();
        let win_icon = winit::window::Icon::from_rgba(irgba.to_vec(), iw, ih).ok();
        let attrs = WindowAttributes::default()
            .with_title("pwn-term")
            .with_window_icon(win_icon)
            .with_inner_size(LogicalSize::new(
                self.config.window.width,
                self.config.window.height,
            ))
            .with_min_inner_size(LogicalSize::new(480, 320));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(err) => {
                crate::cli::Console::detect().fail(&format!(
                    "could not create window: {err} — verify display server or desktop session"
                ));
                event_loop.exit();
                return;
            }
        };
        self.scale_factor = window.scale_factor();
        window.set_ime_allowed(true);
        window.set_ime_purpose(ImePurpose::Terminal);

        let soft_ctx = match SoftContext::new(Arc::clone(&window)) {
            Ok(c) => c,
            Err(err) => {
                crate::cli::Console::detect().fail(&format!(
                    "could not initialize softbuffer context: {err} — check display backend"
                ));
                event_loop.exit();
                return;
            }
        };
        let surface = match Surface::new(&soft_ctx, Arc::clone(&window)) {
            Ok(s) => s,
            Err(err) => {
                crate::cli::Console::detect().fail(&format!(
                    "could not create softbuffer surface: {err} — retry with a standard display"
                ));
                event_loop.exit();
                return;
            }
        };

        self.window = Some(window);
        self._soft_ctx = Some(soft_ctx);
        self.surface = Some(surface);
        self.apply_window_chrome_theme(self.palette.kind);

        // Spawn initial pane
        if self.start_recording {
            // Refresh broker state synchronously so `--record` lands inside the open box, not standalone.
            let _ = self.broker.refresh_now();
        }
        self.new_tab(self.initial_backend.clone(), self.initial_target.clone());
        if self.start_recording {
            self.toggle_recording_active();
        }
        self.request_redraw();
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::Wake => {
                self.reap_dead_panes(event_loop);
                self.request_redraw();
            }
            AppEvent::CopyClipboard { pane_id, text } => {
                if osc52_allowed(
                    self.config.window.osc52_clipboard,
                    self.window_focused,
                    self.focused_pane_id(),
                    pane_id,
                    text.len(),
                ) {
                    self.set_clipboard(&text);
                }
            }
            AppEvent::Toast { kind, message } => {
                self.show_toast(kind, message);
            }
        }
        self.end_composition_left_behind();
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let mut next_wake: Option<Instant> = None;

        // Expire toasts promptly without requiring an unrelated event.
        if let Some(toast) = &self.toast {
            let expire_at = toast.created + TOAST_DURATION;
            if now >= expire_at {
                self.toast = None;
                self.request_redraw();
            } else {
                next_wake = Some(expire_at);
            }
        }

        if let Some(back_at) = self.ime_back_at {
            if now >= back_at {
                self.ime_back_at = None;
                if let Some(window) = &self.window {
                    window.set_ime_allowed(true);
                }
            } else {
                next_wake = Some(next_wake.map_or(back_at, |w| w.min(back_at)));
            }
        }

        // Tick recording HUD once per second (never busy-spin).
        let any_recording = self.panes.values().any(|p| p.recorder.is_recording());
        if any_recording {
            let next_tick = self.last_hud_tick + Duration::from_secs(1);
            if now >= next_tick {
                self.last_hud_tick = now;
                self.request_redraw();
                let following = now + Duration::from_secs(1);
                next_wake = Some(next_wake.map_or(following, |w| w.min(following)));
            } else {
                next_wake = Some(next_wake.map_or(next_tick, |w| w.min(next_tick)));
            }
        }

        if let Some(deadline) = next_wake {
            event_loop.set_control_flow(ControlFlow::WaitUntil(deadline));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                for pane in self.panes.values() {
                    let _ = pane.shutdown_and_stop_recording();
                }
                self.join_background_jobs();
                event_loop.exit();
            }
            WindowEvent::Focused(f) => {
                self.window_focused = f;
                self.request_redraw();
            }
            WindowEvent::Resized(_) => {
                self.sync_pane_sizes();
                self.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.scale_factor = scale_factor;
                self.sync_pane_sizes();
                self.request_redraw();
            }
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state == ElementState::Pressed {
                    self.handle_key(event.into(), event_loop);
                }
            }
            WindowEvent::Ime(event) => {
                self.handle_ime(event);
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.handle_cursor_moved(position.x, position.y);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.handle_mouse_button(state, button);
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let lines = match delta {
                    MouseScrollDelta::LineDelta(_, y) => (y * 3.0).round() as i32,
                    MouseScrollDelta::PixelDelta(pos) => (pos.y / 18.0).round() as i32,
                };
                if lines != 0 {
                    if self.command_palette.open {
                        self.command_palette
                            .move_selection(if lines > 0 { -1 } else { 1 });
                    } else if let Some(p) = self.active_pane() {
                        let mode = p.mode();
                        let px = self.mouse_pos.0.max(0.0) as u32;
                        let py = self.mouse_pos.1.max(0.0) as u32;
                        let btn = if lines > 0 { 64 } else { 65 };
                        let mut sent_mouse = false;
                        if let Some(info) = self
                            .hit_map
                            .panes
                            .iter()
                            .find(|pi| pi.pane_id == p.id && pi.grid_rect.contains(px, py))
                        {
                            let metrics = self.metrics();
                            let col = ((px - info.grid_rect.x) / metrics.cell_w.max(1)) as usize;
                            let row = ((py - info.grid_rect.y) / metrics.cell_h.max(1)) as usize;
                            if let Some(seq) = input::encode_mouse_event(mode, btn, col, row, true)
                            {
                                p.write_bytes(&seq);
                                sent_mouse = true;
                            }
                        }
                        if !sent_mouse {
                            if p.is_alt_screen() {
                                let seq = input::encode_alt_scroll(lines, mode);
                                p.write_bytes(&seq);
                            } else {
                                p.scroll_display(lines);
                            }
                        }
                    }
                    self.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.reap_dead_panes(event_loop);
                self.redraw();
            }
            _ => {}
        }
        self.end_composition_left_behind();
    }
}

fn write_transcript(job: TranscriptJob, toast: &dyn Fn(ToastKind, String)) {
    match job.run() {
        Ok(txt) => toast(
            ToastKind::Ok,
            format!("transcript saved: {}", short_display_path(&txt)),
        ),
        Err(err) => toast(ToastKind::Warn, format!("transcript failed: {err}")),
    }
}

/// Make the input method throw away what it is composing. If it was turned off for that,
/// returns how long to leave it off.
#[cfg(target_os = "windows")]
fn cancel_composition(window: &Window) -> Option<Duration> {
    use windows_sys::Win32::UI::Input::Ime::{
        ImmGetContext, ImmNotifyIME, ImmReleaseContext, CPS_CANCEL, NI_COMPOSITIONSTR,
    };
    let hwnd = window_hwnd(window)?;
    // SAFETY: `hwnd` belongs to the window borrowed here, on whose thread this runs. The
    // context is checked, used only here, and released once.
    unsafe {
        let context = ImmGetContext(hwnd);
        if !context.is_null() {
            ImmNotifyIME(context, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
            ImmReleaseContext(hwnd, context);
        }
    }
    None
}

/// Turning the input method off is the only way winit has to end a composition here. It is
/// asked over a connection, so text that is already on its way still arrives for a moment.
#[cfg(not(target_os = "windows"))]
fn cancel_composition(window: &Window) -> Option<Duration> {
    window.set_ime_allowed(false);
    Some(Duration::from_millis(200))
}

#[cfg(target_os = "windows")]
fn window_hwnd(window: &Window) -> Option<*mut std::ffi::c_void> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(win32) => Some(win32.hwnd.get() as *mut std::ffi::c_void),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn apply_windows_dwm(window: &Window, dark: bool, caption_bgr: u32) {
    let Some(hwnd) = window_hwnd(window) else {
        return;
    };
    let dark_val: i32 = if dark { 1 } else { 0 };
    // SAFETY: `hwnd` belongs to the window borrowed here, and each call gets a pointer to a
    // live local together with that local's size. The calls keep neither.
    unsafe {
        // DWMWA_USE_IMMERSIVE_DARK_MODE = 20, DWMWA_CAPTION_COLOR = 35
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            hwnd,
            20,
            &dark_val as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<i32>() as u32,
        );
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            hwnd,
            35,
            &caption_bgr as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}
