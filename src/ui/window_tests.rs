//! Tests that send window events to the whole application object, without opening a window.
//! On Linux winit's event loop needs a display server, so they run on Windows only.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Mutex, OnceLock};
use std::thread;

use tempfile::TempDir;
use winit::platform::pump_events::EventLoopExtPumpEvents;
use winit::platform::windows::EventLoopBuilderExtWindows;

use super::*;

type Job = Box<dyn FnOnce(&ActiveEventLoop, EventLoopProxy<AppEvent>) + Send>;

/// Runs one job from inside the event loop, which is where winit hands out its handle.
struct RunJob(Option<(Job, EventLoopProxy<AppEvent>)>);

impl ApplicationHandler<AppEvent> for RunJob {
    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some((job, proxy)) = self.0.take() {
            job(event_loop, proxy);
        }
    }
}

/// Run `test` in an event loop. winit allows one loop in a process, so all tests share it.
fn in_event_loop(test: impl FnOnce(&ActiveEventLoop, EventLoopProxy<AppEvent>) + Send + 'static) {
    static JOBS: OnceLock<Mutex<Sender<Job>>> = OnceLock::new();
    let jobs = JOBS.get_or_init(|| {
        let (sender, jobs) = mpsc::channel::<Job>();
        thread::spawn(move || {
            let mut event_loop = EventLoop::with_user_event()
                .with_any_thread(true)
                .build()
                .unwrap();
            for job in jobs {
                let mut run = RunJob(Some((job, event_loop.create_proxy())));
                while run.0.is_some() {
                    event_loop.pump_app_events(Some(Duration::ZERO), &mut run);
                }
            }
        });
        Mutex::new(sender)
    });
    let (done, result) = mpsc::channel();
    let job: Job = Box::new(move |event_loop, proxy| {
        let test = std::panic::AssertUnwindSafe(|| test(event_loop, proxy));
        let _ = done.send(std::panic::catch_unwind(test));
    });
    jobs.lock().unwrap().send(job).unwrap();
    if let Err(panic) = result.recv().expect("the event loop ended") {
        std::panic::resume_unwind(panic);
    }
}

/// What the program in a pane was sent.
#[derive(Clone, Default)]
struct Typed(Arc<Mutex<Vec<u8>>>);

impl Write for Typed {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The application with panes 1 and 2 in the first tab and pane 3 in the second.
struct Fixture<'a> {
    app: PwnTermApp,
    event_loop: &'a ActiveEventLoop,
    typed: HashMap<u64, Typed>,
    _dir: TempDir,
}

const COMPOSED: &str = "geheim";

impl<'a> Fixture<'a> {
    fn new(event_loop: &'a ActiveEventLoop, proxy: EventLoopProxy<AppEvent>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut app = PwnTermApp::new(
            LaunchOptions {
                config: Config::default(),
                broker_paths: BrokerPaths {
                    opt: dir.path().join("opt"),
                    home: dir.path().join("home"),
                    wsl_distro: None,
                    opt_posix: "/opt/pwn-broker".into(),
                    home_posix: "/home/tester/pwn-broker".into(),
                },
                initial_backend: SessionBackend::Local {
                    shell: None,
                    cwd: None,
                },
                initial_target: None,
                start_recording: false,
            },
            proxy,
        );
        // Whoever runs the tests keeps what they copied.
        app.clipboard = None;
        let mut typed = HashMap::new();
        for id in 1..=3 {
            let input = Typed::default();
            app.panes
                .insert(id, Pane::headless_with_writer(id, Box::new(input.clone())));
            typed.insert(id, input);
        }
        let mut split = Tab::new(1, 1);
        split.root.split_pane(1, SplitDir::Horizontal, 2);
        app.tabs = vec![split, Tab::new(2, 3)];
        Self {
            app,
            event_loop,
            typed,
            _dir: dir,
        }
    }

    fn send(&mut self, event: WindowEvent) {
        self.app
            .window_event(self.event_loop, WindowId::dummy(), event);
    }

    fn ime(&mut self, event: Ime) {
        self.send(WindowEvent::Ime(event));
    }

    fn press(&mut self, modifiers: ModifiersState, key: Key) {
        self.app.modifiers = modifiers;
        let press = KeyPress {
            logical_key: key,
            text: None,
        };
        self.app.handle_key(press, self.event_loop);
        self.app.modifiers = ModifiersState::empty();
    }

    fn click(&mut self) {
        for state in [ElementState::Pressed, ElementState::Released] {
            self.send(WindowEvent::MouseInput {
                device_id: winit::event::DeviceId::dummy(),
                state,
                button: MouseButton::Left,
            });
        }
    }

    fn open_prompt(&mut self, pending: &[&str]) {
        self.app.open_palette(PaletteCategory::All);
        self.app
            .execute_palette_action(PaletteAction::InsertPlaybookCommand {
                raw_template: format!("login {}", pending.join(" ")),
                real_vars: Default::default(),
                display_vars: Default::default(),
                pending: pending.iter().map(|p| p.to_string()).collect(),
                real_ready: String::new(),
            });
    }

    fn compose(&mut self, text: &str) {
        self.ime(Ime::Enabled);
        self.ime(Ime::Preedit(text.into(), Some((text.len(), text.len()))));
    }

    /// Everything typed so far into panes 1, 2 and 3.
    fn typed(&self) -> [String; 3] {
        // Input is written by a thread per pane, in order. So wait for a mark in each.
        for pane in self.app.panes.values() {
            pane.write_bytes(b"\0");
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        [1, 2, 3].map(|id| loop {
            let mut bytes = self.typed[&id].0.lock().unwrap();
            if bytes.last() == Some(&0) {
                bytes.pop();
            } else if self.app.panes.contains_key(&id) {
                drop(bytes);
                assert!(Instant::now() < deadline, "pane {id} takes no input");
                thread::sleep(Duration::from_millis(1));
                continue;
            }
            break String::from_utf8(bytes.clone()).unwrap();
        })
    }

    /// Nothing of the composed text is drawn, or was inserted into an input of the window.
    fn assert_no_trace(&self, when: &str) {
        assert_eq!(self.app.shown_preedit(), None, "drawn {when}");
        assert_eq!(self.app.search.query, "", "in the search bar {when}");
        let palette = &self.app.command_palette;
        assert!(!palette.query.contains(COMPOSED), "in the palette {when}");
        if let Some(prompt) = &palette.placeholder_prompt {
            assert_eq!(prompt.current_input, "", "in the next prompt {when}");
        }
    }
}

type Step = fn(&mut Fixture);

/// Compose text after `open`, let `leave` take the keyboard away from where it was composed,
/// and check that the text is gone for good and that the next composition works.
fn assert_thrown_away(what: &'static str, open: Step, leave: Step) {
    in_event_loop(move |event_loop, proxy| {
        let mut f = Fixture::new(event_loop, proxy);
        open(&mut f);
        f.compose(COMPOSED);
        assert!(f.app.shown_preedit().is_some(), "{what}: not composing");
        leave(&mut f);
        f.assert_no_trace(&format!("after {what}"));

        // The input method did not hear of it yet, and finishes what it was doing.
        f.ime(Ime::Preedit("geheimnis".into(), Some((9, 9))));
        f.assert_no_trace(&format!("by a late change after {what}"));
        f.ime(Ime::Preedit(String::new(), None));
        f.ime(Ime::Commit(COMPOSED.into()));
        f.assert_no_trace(&format!("by a late commit after {what}"));
        f.ime(Ime::Disabled);
        assert_eq!(f.typed(), ["", "", ""], "typed after {what}");

        if !f.app.window_focused {
            f.send(WindowEvent::Focused(true));
        }
        f.compose("ü");
        assert!(f.app.shown_preedit().is_some(), "{what}: nothing works now");
        f.ime(Ime::Preedit(String::new(), None));
        f.ime(Ime::Commit("ü".into()));
        let palette = &f.app.command_palette;
        let inserted = if let Some(prompt) = &palette.placeholder_prompt {
            prompt.current_input.clone()
        } else if palette.open {
            palette.query.clone()
        } else if f.app.search.open {
            f.app.search.query.clone()
        } else {
            f.typed().concat()
        };
        assert!(inserted.ends_with('ü'), "{what}: got {inserted:?}");
    });
}

fn secret_prompt(f: &mut Fixture) {
    f.open_prompt(&["<Pass>"]);
    f.compose("x");
    assert_eq!(f.app.shown_preedit(), Some(("•".into(), None)));
    f.ime(Ime::Preedit(String::new(), None));
    f.ime(Ime::Disabled);
}

fn escape(f: &mut Fixture) {
    f.press(ModifiersState::empty(), Key::Named(NamedKey::Escape));
}

fn enter(f: &mut Fixture) {
    f.press(ModifiersState::empty(), Key::Named(NamedKey::Enter));
}

#[test]
fn a_secret_being_composed_is_thrown_away_when_its_prompt_closes_or_loses_focus() {
    assert_thrown_away("a click", secret_prompt, |f| f.click());
    assert_thrown_away("Escape", secret_prompt, escape);
    assert_thrown_away("Escape twice", secret_prompt, |f| {
        escape(f);
        escape(f);
    });
    assert_thrown_away(
        "Enter with another prompt to go",
        |f| f.open_prompt(&["<Pass>", "<Domain>"]),
        enter,
    );
    assert_thrown_away("losing the window's focus", secret_prompt, |f| {
        f.send(WindowEvent::Focused(false));
    });
    assert_thrown_away("leaving and coming back", secret_prompt, |f| {
        f.send(WindowEvent::Focused(false));
        f.send(WindowEvent::Focused(true));
    });
    assert_thrown_away("closing and opening the palette", secret_prompt, |f| {
        f.click();
        f.press(
            ModifiersState::CONTROL | ModifiersState::SHIFT,
            Key::Character("p".into()),
        );
    });
}

#[test]
fn the_last_enter_of_a_secret_prompt_inserts_the_command_without_the_composed_text() {
    in_event_loop(|event_loop, proxy| {
        let mut f = Fixture::new(event_loop, proxy);
        secret_prompt(&mut f);
        f.ime(Ime::Enabled);
        f.ime(Ime::Commit("fertig".into()));
        f.compose(COMPOSED);
        enter(&mut f);
        assert!(!f.app.command_palette.open);
        assert_eq!(f.app.shown_preedit(), None);
        f.ime(Ime::Preedit(String::new(), None));
        f.ime(Ime::Commit(COMPOSED.into()));
        assert_eq!(f.typed(), ["login fertig", "", ""]);
    });
}

/// The input method may already hold a key of which the application has not heard yet.
#[test]
fn a_secret_committed_after_its_prompt_closed_is_dropped_without_a_visible_composition() {
    in_event_loop(|event_loop, proxy| {
        let mut f = Fixture::new(event_loop, proxy);
        secret_prompt(&mut f);
        f.click();
        f.ime(Ime::Commit(COMPOSED.into()));
        f.assert_no_trace("by a commit after a click");
        assert_eq!(f.typed(), ["", "", ""]);
    });
}

#[test]
fn a_resize_keeps_a_composed_secret_in_its_prompt_and_hidden() {
    in_event_loop(|event_loop, proxy| {
        let mut f = Fixture::new(event_loop, proxy);
        secret_prompt(&mut f);
        f.compose(COMPOSED);
        f.send(WindowEvent::Resized(PhysicalSize::new(500, 330)));
        assert_eq!(f.app.shown_preedit(), Some(("••••••".into(), None)));
        f.ime(Ime::Preedit(String::new(), None));
        f.ime(Ime::Commit(COMPOSED.into()));
        let prompt = f.app.command_palette.placeholder_prompt.as_ref().unwrap();
        assert_eq!(prompt.current_input, COMPOSED);
        assert_eq!(f.typed(), ["", "", ""]);
    });
}

#[test]
fn composed_text_does_not_follow_the_keyboard_to_another_input() {
    const CTRL: ModifiersState = ModifiersState::CONTROL;
    const CTRL_SHIFT: ModifiersState = CTRL.union(ModifiersState::SHIFT);
    assert_thrown_away(
        "switching the tab",
        |_| {},
        |f| {
            f.press(CTRL, Key::Named(NamedKey::Tab));
            assert_eq!(f.app.focused_pane_id(), Some(3));
        },
    );
    assert_thrown_away(
        "clicking another tab",
        |f| {
            let area = Rect {
                x: 0,
                y: 0,
                w: 50,
                h: 20,
            };
            f.app.hit_map.tabs = vec![(1, area)];
        },
        |f| {
            f.click();
            assert_eq!(f.app.focused_pane_id(), Some(3));
        },
    );
    assert_thrown_away(
        "switching the pane",
        |_| {},
        |f| {
            f.press(ModifiersState::ALT, Key::Named(NamedKey::ArrowRight));
            assert_eq!(f.app.focused_pane_id(), Some(2));
        },
    );
    assert_thrown_away(
        "the end of a pane's program",
        |_| {},
        |f| {
            f.app.panes[&1].alive.store(false, Ordering::SeqCst);
            f.app.user_event(f.event_loop, AppEvent::Wake);
            assert_eq!(f.app.focused_pane_id(), Some(2));
        },
    );
    assert_thrown_away(
        "closing the pane",
        |_| {},
        |f| {
            f.press(CTRL_SHIFT, Key::Character("w".into()));
            assert_eq!(f.app.focused_pane_id(), Some(2));
        },
    );
    assert_thrown_away(
        "opening the palette",
        |_| {},
        |f| {
            f.press(CTRL_SHIFT, Key::Character("p".into()));
            assert!(f.app.command_palette.open);
        },
    );
    assert_thrown_away(
        "closing the search bar",
        |f| f.app.search.open = true,
        escape,
    );
    assert_thrown_away(
        "closing the palette",
        |f| f.app.open_palette(PaletteCategory::All),
        escape,
    );
}

/// A program whose console takes its time to end once the program is stopped.
#[derive(Debug, Clone, Default)]
struct SlowConsole {
    stopped: Arc<AtomicBool>,
    ended: Arc<AtomicBool>,
}

impl portable_pty::ChildKiller for SlowConsole {
    fn kill(&mut self) -> std::io::Result<()> {
        self.stopped.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn portable_pty::ChildKiller + Send + Sync> {
        Box::new(self.clone())
    }
}

impl SlowConsole {
    /// Runs in `pane` and ends when told to, or by itself after a few seconds.
    fn start(pane: &mut Pane) -> (Self, Sender<()>) {
        let console = Self::default();
        let ended = Arc::clone(&console.ended);
        let (end, told_to_end) = mpsc::channel();
        let reader = thread::spawn(move || {
            let _ = told_to_end.recv_timeout(Duration::from_secs(5));
            ended.store(true, Ordering::SeqCst);
        });
        pane.set_program(Box::new(console.clone()), reader);
        (console, end)
    }
}

#[test]
fn closing_a_pane_does_not_wait_for_its_console_but_closing_the_program_does() {
    in_event_loop(|event_loop, proxy| {
        let mut f = Fixture::new(event_loop, proxy);
        let (first, end_first) = SlowConsole::start(f.app.panes.get_mut(&1).unwrap());
        let (second, end_second) = SlowConsole::start(f.app.panes.get_mut(&2).unwrap());

        f.app.close_pane(1, event_loop);
        assert!(
            !first.ended.load(Ordering::SeqCst),
            "the window waited for the console"
        );
        assert_eq!(f.app.focused_pane_id(), Some(2));
        assert!(!f.app.panes.contains_key(&1));

        thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            let _ = end_first.send(());
            let _ = end_second.send(());
        });
        f.send(WindowEvent::CloseRequested);
        for console in [&first, &second] {
            assert!(console.stopped.load(Ordering::SeqCst), "still running");
            assert!(console.ended.load(Ordering::SeqCst), "left behind");
        }
    });
}
