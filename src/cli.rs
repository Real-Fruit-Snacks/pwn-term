//! Command-line parsing and RFS console output grammar (`[ok]`, `[i]`, `[!]`, `[x]`, `NO_COLOR`).

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};

use crate::theme::ThemeKind;

pub const VERSION_STR: &str = concat!("pwn-term v", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliTheme {
    Dawn,
    Steel,
    Day,
}

impl From<CliTheme> for ThemeKind {
    fn from(value: CliTheme) -> Self {
        match value {
            CliTheme::Dawn => ThemeKind::CycloramaDawn,
            CliTheme::Steel => ThemeKind::CycloramaSteel,
            CliTheme::Day => ThemeKind::AlabasterDay,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum CliBackend {
    /// Kali WSL 2 on Windows (when installed), local shell on Linux.
    Auto,
    /// Local host shell ($SHELL / pwsh).
    Local,
    /// Specific WSL distribution on Windows.
    Wsl,
    /// SSH connection to a remote Kali host.
    Ssh,
}

#[derive(Debug, Parser)]
#[command(
    name = "pwn-term",
    version = VERSION_STR,
    about = "Cross-platform native terminal for the pwn-broker suite",
    disable_version_flag = true,
    term_width = 92
)]
pub struct Cli {
    /// Print version and exit.
    #[arg(short = 'V', long = "version")]
    pub version: bool,

    /// Session backend to launch.
    #[arg(long = "backend", value_enum)]
    pub backend: Option<CliBackend>,

    /// WSL distribution name when using --backend wsl (default: kali-linux).
    #[arg(long = "wsl-distro")]
    pub wsl_distro: Option<String>,

    /// SSH destination when using --backend ssh (e.g. kali@10.0.0.5).
    #[arg(long = "ssh")]
    pub ssh_host: Option<String>,

    /// Tag the initial pane with a pwn-broker target name.
    #[arg(long = "target")]
    pub target: Option<String>,

    /// Start asciicast v3 recording immediately into the active target.
    #[arg(long = "record")]
    pub record: bool,

    /// Color theme.
    #[arg(long = "theme", value_enum)]
    pub theme: Option<CliTheme>,

    /// Working directory for the initial shell.
    #[arg(long = "cwd")]
    pub cwd: Option<PathBuf>,

    /// Override pwn-broker opt path (default: /opt/pwn-broker).
    #[arg(long = "broker-opt")]
    pub broker_opt: Option<PathBuf>,

    /// Override pwn-broker home path (default: ~/pwn-broker).
    #[arg(long = "broker-home")]
    pub broker_home: Option<PathBuf>,

    /// Disable semantic highlighting at launch.
    #[arg(long = "no-highlight")]
    pub no_highlight: bool,

    /// Path to a custom pwn-term config.toml.
    #[arg(long = "config")]
    pub config: Option<PathBuf>,

    /// Execute a command directly in the terminal (compatible with `pwn-broker`'s `terminal = "pwn-term"` `-e` launcher).
    #[arg(short = 'e', num_args = 1.., trailing_var_arg = true, allow_hyphen_values = true)]
    pub execute: Vec<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Inspect detected pwn-broker state (box, targets, VPN, scans, serve, recordings).
    Status {
        /// Output machine-readable JSON.
        #[arg(long = "json")]
        json: bool,
    },
    /// List installed pwn-playbooks and optionally render one with active box placeholders filled.
    Playbooks {
        /// Optional playbook name or relative path to render.
        name: Option<String>,
        /// Output machine-readable JSON.
        #[arg(long = "json")]
        json: bool,
        /// Include plaintext credentials when filling `<Pass>`/`<Hash>` placeholders (masked by default).
        #[arg(long = "include-secrets")]
        include_secrets: bool,
    },
    /// Print the active default or custom config path and effective TOML configuration.
    Config {
        /// Write a starter config.toml if none exists.
        #[arg(long = "init")]
        init: bool,
    },
    /// Render a pwn-broker-compatible timed plain-text `.txt` copy from an asciicast v3 `.cast` file.
    CastText {
        /// Path to the `.cast` recording.
        cast: PathBuf,
        /// Box name override (inferred from cast title when omitted).
        #[arg(long = "box-name")]
        box_name: Option<String>,
        /// Box ID override (inferred from cast title when omitted).
        #[arg(long = "box-id")]
        box_id: Option<String>,
        /// Target name override (inferred from cast title when omitted).
        #[arg(long = "target")]
        target: Option<String>,
        /// Overwrite an existing sibling `.txt` transcript if present.
        #[arg(long = "force")]
        force: bool,
    },
}

/// Terminal color capability level respecting `NO_COLOR`, `TERM=dumb`, and TTY detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorLevel {
    None,
    Ansi16,
    Truecolor,
}

impl ColorLevel {
    fn detect(is_tty: bool) -> Self {
        let no_color = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        let dumb = std::env::var("TERM")
            .map(|t| t.eq_ignore_ascii_case("dumb"))
            .unwrap_or(false);
        if !is_tty || no_color || dumb {
            return Self::None;
        }
        // Inside pwn-term itself, emit ANSI-16 so CLI badges track live Dawn/Steel/Day theme switches
        // automatically (each theme's ANSI slots carry exact calibrated dark/light brand inks).
        if std::env::var_os("PWN_TERM").is_some_and(|v| !v.is_empty()) {
            return Self::Ansi16;
        }
        let term_program = std::env::var("TERM_PROGRAM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        if term_program == "apple_terminal" {
            return Self::Ansi16;
        }
        let colorterm = std::env::var("COLORTERM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let term = std::env::var("TERM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let truecolor = colorterm.contains("truecolor")
            || colorterm.contains("24bit")
            || std::env::var_os("WT_SESSION").is_some()
            || term.contains("-direct");
        if truecolor {
            Self::Truecolor
        } else {
            Self::Ansi16
        }
    }
}

/// Detect whether the host terminal advertises a light background via `COLORFGBG` (bg >= 7).
fn detect_light_bg() -> bool {
    let Ok(val) = std::env::var("COLORFGBG") else {
        return false;
    };
    val.rsplit(';')
        .next()
        .and_then(|bg| bg.trim().parse::<u8>().ok())
        .is_some_and(|bg| (7..=15).contains(&bg) && bg != 8)
}

/// RFS console writer respecting `NO_COLOR`, `TERM=dumb`, TTY detection, light/dark Truecolor
/// palettes (`COLORFGBG` / `--theme day`), and ANSI-16 fallback (`[ok]`, `[i]`, `[!]`, `[x]`, `$`, `[empty]`).
pub struct Console {
    stdout_color: ColorLevel,
    stderr_color: ColorLevel,
    light_bg: bool,
}

impl Console {
    pub fn detect() -> Self {
        Self {
            stdout_color: ColorLevel::detect(std::io::stdout().is_terminal()),
            stderr_color: ColorLevel::detect(std::io::stderr().is_terminal()),
            light_bg: detect_light_bg(),
        }
    }

    /// Construct a `Console` with explicit color levels and light/dark mode.
    pub fn with_levels(stdout_color: ColorLevel, stderr_color: ColorLevel, light_bg: bool) -> Self {
        Self {
            stdout_color,
            stderr_color,
            light_bg,
        }
    }

    /// Override light/dark Truecolor ink selection (e.g., when `--theme day` is active).
    pub fn with_light_bg(mut self, light: bool) -> Self {
        self.light_bg = light;
        self
    }

    pub fn fmt_ok(&self, msg: &str) -> String {
        match (self.stdout_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => format!("\x1b[38;2;61;220;151m[ok]\x1b[0m {msg}"),
            (ColorLevel::Truecolor, true) => format!("\x1b[38;2;18;114;71m[ok]\x1b[0m {msg}"),
            (ColorLevel::Ansi16, _) => format!("\x1b[32m[ok]\x1b[0m {msg}"),
            (ColorLevel::None, _) => format!("[ok] {msg}"),
        }
    }

    pub fn fmt_info(&self, msg: &str) -> String {
        match (self.stdout_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => format!("\x1b[38;2;116;184;232m[i]\x1b[0m  {msg}"),
            (ColorLevel::Truecolor, true) => format!("\x1b[38;2;22;70;105m[i]\x1b[0m  {msg}"),
            (ColorLevel::Ansi16, _) => format!("\x1b[36m[i]\x1b[0m  {msg}"),
            (ColorLevel::None, _) => format!("[i]  {msg}"),
        }
    }

    pub fn fmt_empty(&self, msg: &str) -> String {
        match (self.stdout_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => format!("\x1b[38;2;116;184;232m[empty]\x1b[0m {msg}"),
            (ColorLevel::Truecolor, true) => format!("\x1b[38;2;22;70;105m[empty]\x1b[0m {msg}"),
            (ColorLevel::Ansi16, _) => format!("\x1b[36m[empty]\x1b[0m {msg}"),
            (ColorLevel::None, _) => format!("[empty] {msg}"),
        }
    }

    pub fn fmt_prompt(&self, cmd: &str) -> String {
        match (self.stdout_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => format!("  \x1b[38;2;255;146;84m$\x1b[0m {cmd}"),
            (ColorLevel::Truecolor, true) => format!("  \x1b[38;2;173;61;10m$\x1b[0m {cmd}"),
            (ColorLevel::Ansi16, _) => format!("  \x1b[91m$\x1b[0m {cmd}"),
            (ColorLevel::None, _) => format!("  $ {cmd}"),
        }
    }

    pub fn fmt_warn(&self, msg: &str) -> String {
        match (self.stderr_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => format!("\x1b[38;2;255;194;71m[!]\x1b[0m  {msg}"),
            (ColorLevel::Truecolor, true) => format!("\x1b[38;2;136;88;0m[!]\x1b[0m  {msg}"),
            (ColorLevel::Ansi16, _) => format!("\x1b[33m[!]\x1b[0m  {msg}"),
            (ColorLevel::None, _) => format!("[!]  {msg}"),
        }
    }

    pub fn fmt_fail(&self, msg: &str) -> String {
        match (self.stderr_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => format!("\x1b[38;2;255;92;108m[x]\x1b[0m  {msg}"),
            (ColorLevel::Truecolor, true) => format!("\x1b[38;2;185;28;46m[x]\x1b[0m  {msg}"),
            (ColorLevel::Ansi16, _) => format!("\x1b[31m[x]\x1b[0m  {msg}"),
            (ColorLevel::None, _) => format!("[x]  {msg}"),
        }
    }

    pub fn ok(&self, msg: &str) {
        println!("{}", self.fmt_ok(msg));
    }

    pub fn ok_err(&self, msg: &str) {
        match (self.stderr_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => eprintln!("\x1b[38;2;61;220;151m[ok]\x1b[0m {msg}"),
            (ColorLevel::Truecolor, true) => eprintln!("\x1b[38;2;18;114;71m[ok]\x1b[0m {msg}"),
            (ColorLevel::Ansi16, _) => eprintln!("\x1b[32m[ok]\x1b[0m {msg}"),
            (ColorLevel::None, _) => eprintln!("[ok] {msg}"),
        }
    }

    pub fn info(&self, msg: &str) {
        println!("{}", self.fmt_info(msg));
    }

    pub fn info_err(&self, msg: &str) {
        match (self.stderr_color, self.light_bg) {
            (ColorLevel::Truecolor, false) => eprintln!("\x1b[38;2;116;184;232m[i]\x1b[0m  {msg}"),
            (ColorLevel::Truecolor, true) => eprintln!("\x1b[38;2;22;70;105m[i]\x1b[0m  {msg}"),
            (ColorLevel::Ansi16, _) => eprintln!("\x1b[36m[i]\x1b[0m  {msg}"),
            (ColorLevel::None, _) => eprintln!("[i]  {msg}"),
        }
    }

    pub fn empty(&self, msg: &str) {
        println!("{}", self.fmt_empty(msg));
    }

    pub fn prompt(&self, cmd: &str) {
        println!("{}", self.fmt_prompt(cmd));
    }

    pub fn warn(&self, msg: &str) {
        eprintln!("{}", self.fmt_warn(msg));
    }

    pub fn fail(&self, msg: &str) {
        eprintln!("{}", self.fmt_fail(msg));
    }
}
