//! Tells the watcher whether a WSL distribution is running, and its tunnel address, without
//! starting `wsl.exe` on every poll.
//!
//! One helper process stays inside the distribution and prints its addresses every few
//! seconds. While it lives the distribution is running; when WSL stops, it ends, so the
//! watcher knows at once not to touch `\\wsl.localhost` (which would start WSL again).

use std::io::{BufRead, BufReader};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::broker::parse_ip_json_tunnel;
use crate::broker::paths::is_wsl_distro_running;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Prints one line of `ip -j` output every 3 seconds. `cat` waits on the pipe to pwn-term, so
/// the loop ends when pwn-term does, however it ends. No double quotes: they would have to
/// survive `wsl.exe`'s own command-line parsing.
const HELPER_SCRIPT: &str = "while :; do ip -j -4 addr show 2>/dev/null || echo '[]'; \
     timeout 3 cat >/dev/null 2>&1; [ $? -eq 124 ] || exit 0; done";

/// Checks made at the full poll rate after a stop or start, before slowing down.
const FAST_CHECKS: u32 = 20;
/// Time between checks for a distribution that stays stopped.
const STOPPED_CHECK: Duration = Duration::from_secs(15);
/// Helpers that may end without printing twice (no `timeout` command, for example) before
/// the monitor goes back to asking on every poll.
const HELPER_MAX_FAILURES: u32 = 3;

type Tunnel = Option<(String, String)>;

struct Helper {
    child: Child,
    lines: Arc<AtomicUsize>,
    tunnel: Arc<Mutex<Tunnel>>,
}

impl Helper {
    fn start(command: &mut Command) -> Option<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        let stdout = child.stdout.take()?;
        let tunnel = Arc::new(Mutex::new(None));
        let latest = Arc::clone(&tunnel);
        let lines = Arc::new(AtomicUsize::new(0));
        let printed = Arc::clone(&lines);
        thread::Builder::new()
            .name("pwn-broker-wsl".into())
            .spawn(move || {
                for line in BufReader::new(stdout).lines() {
                    let Ok(line) = line else { break };
                    *latest.lock().unwrap() = parse_ip_json_tunnel(&line);
                    printed.fetch_add(1, Ordering::Relaxed);
                }
            })
            .ok()?;
        Some(Self {
            child,
            lines,
            tunnel,
        })
    }

    fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Answers "is the distribution running?" and "what is its tunnel address?" for one watcher.
#[derive(Default)]
pub struct WslMonitor {
    helper: Option<Helper>,
    helper_failures: u32,
    stopped_checks: u32,
    next_check: Option<Instant>,
}

impl WslMonitor {
    /// Whether `distro` is running right now. A "yes" is never older than this call; a "no"
    /// may be up to [`STOPPED_CHECK`] old.
    pub fn is_running(&mut self, distro: &str, allow_exec: bool, now: Instant) -> bool {
        self.is_running_with(
            now,
            || is_wsl_distro_running(distro),
            || {
                allow_exec.then(|| {
                    let mut cmd = Command::new("wsl.exe");
                    cmd.args(["-d", distro, "--exec", "sh", "-c", HELPER_SCRIPT]);
                    cmd
                })
            },
        )
    }

    fn is_running_with(
        &mut self,
        now: Instant,
        ask: impl FnOnce() -> bool,
        helper_command: impl FnOnce() -> Option<Command>,
    ) -> bool {
        if let Some(helper) = self.helper.as_mut() {
            if helper.is_alive() {
                return true;
            }
            if helper.lines.load(Ordering::Relaxed) < 2 {
                self.helper_failures += 1;
            } else {
                self.helper_failures = 0;
            }
            self.helper = None;
            self.check_soon();
        }
        if self.next_check.is_some_and(|at| now < at) {
            return false;
        }
        if !ask() {
            self.stopped_checks = self.stopped_checks.saturating_add(1);
            if self.stopped_checks >= FAST_CHECKS {
                self.next_check = Some(now + STOPPED_CHECK);
            }
            return false;
        }
        self.check_soon();
        if self.helper_failures < HELPER_MAX_FAILURES {
            self.helper = helper_command().and_then(|mut cmd| Helper::start(&mut cmd));
        }
        true
    }

    /// Go back to checking on every poll, for example because a WSL pane was just opened.
    pub fn check_soon(&mut self) {
        self.stopped_checks = 0;
        self.next_check = None;
    }

    /// The tunnel address the helper last printed, or one `wsl.exe` call without a helper.
    pub fn tunnel(&self, distro: &str, allow_exec: bool) -> Tunnel {
        if let Some(helper) = &self.helper {
            return helper.tunnel.lock().unwrap().clone();
        }
        if !allow_exec {
            return None;
        }
        let out = Command::new("wsl.exe")
            .args(["-d", distro, "--", "ip", "-j", "-4", "addr", "show"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_ip_json_tunnel(&String::from_utf8_lossy(&out.stdout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands in for the helper: prints one address line, then waits for its input to close.
    fn fake_helper() -> Option<Command> {
        let mut cmd = Command::new("cmd.exe");
        cmd.raw_arg(
            "/D /C echo [{\"ifname\":\"tun0\",\"addr_info\":[{\"family\":\"inet\",\"local\":\"10.10.14.7\"}]}]& findstr x >nul",
        );
        Some(cmd)
    }

    #[test]
    fn a_running_helper_answers_without_asking_wsl_again() {
        let mut monitor = WslMonitor::default();
        let now = Instant::now();
        assert!(monitor.is_running_with(now, || true, fake_helper));
        for _ in 0..50 {
            assert!(monitor.is_running_with(
                now,
                || panic!("asked wsl.exe although the helper is running"),
                || panic!("started a second helper"),
            ));
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while monitor.tunnel("unused", false).is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            monitor.tunnel("unused", false),
            Some(("tun0".to_string(), "10.10.14.7".to_string()))
        );
    }

    #[test]
    fn a_dead_helper_means_stopped_until_wsl_says_otherwise() {
        let mut monitor = WslMonitor::default();
        let now = Instant::now();
        assert!(monitor.is_running_with(now, || true, fake_helper));
        let _ = monitor.helper.as_mut().unwrap().child.kill();
        let _ = monitor.helper.as_mut().unwrap().child.wait();
        assert!(!monitor.is_running_with(now, || false, || panic!("not running")));
        assert!(monitor.tunnel("unused", false).is_none());
    }

    #[test]
    fn a_distro_that_stays_stopped_is_asked_about_less_often() {
        let mut monitor = WslMonitor::default();
        let start = Instant::now();
        let mut asked = 0;
        // Ten minutes at the default 1.5 s poll.
        for poll in 0..400u32 {
            let now = start + Duration::from_millis(1500) * poll;
            monitor.is_running_with(
                now,
                || {
                    asked += 1;
                    false
                },
                || None,
            );
        }
        assert!(asked <= FAST_CHECKS + 40, "asked {asked} times");
        monitor.check_soon();
        assert!(monitor.is_running_with(start, || true, || None));
    }

    #[test]
    fn a_helper_that_cannot_run_is_given_up_on() {
        let mut monitor = WslMonitor::default();
        let mut started = 0;
        for _ in 0..8 {
            assert!(monitor.is_running_with(
                Instant::now(),
                || true,
                || {
                    started += 1;
                    let mut cmd = Command::new("cmd.exe");
                    cmd.args(["/D", "/C", "exit 1"]);
                    Some(cmd)
                }
            ));
            if let Some(helper) = monitor.helper.as_mut() {
                let _ = helper.child.wait();
            }
        }
        assert_eq!(started, HELPER_MAX_FAILURES);
    }
}
