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
    about = "Native terminal built for the pwn-broker suite",
    disable_version_flag = true
)]
pub struct Cli {
    /// Print version and exit.
    #[arg(short = 'V', long = "version")]
    pub version: bool,

    /// Session backend to launch (auto, local, wsl, ssh).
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

    /// Color theme (dawn, steel, day).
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
enum ColorLevel {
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
        let colorterm = std::env::var("COLORTERM")
            .unwrap_or_default()
            .to_ascii_lowercase();
        let truecolor = colorterm.contains("truecolor")
            || colorterm.contains("24bit")
            || std::env::var_os("WT_SESSION").is_some()
            || std::env::var_os("TERM_PROGRAM").is_some()
            || std::env::var("TERM")
                .map(|t| t.contains("256color") || t.contains("direct"))
                .unwrap_or(false);
        if truecolor {
            Self::Truecolor
        } else {
            Self::Ansi16
        }
    }
}

/// RFS console writer respecting `NO_COLOR`, `TERM=dumb`, TTY detection, and Truecolor/ANSI-16
/// tokens (`[ok]`, `[i]`, `[!]`, `[x]`, `$`, `[empty]`).
pub struct Console {
    stdout_color: ColorLevel,
    stderr_color: ColorLevel,
}

impl Console {
    pub fn detect() -> Self {
        Self {
            stdout_color: ColorLevel::detect(std::io::stdout().is_terminal()),
            stderr_color: ColorLevel::detect(std::io::stderr().is_terminal()),
        }
    }

    pub fn ok(&self, msg: &str) {
        match self.stdout_color {
            ColorLevel::Truecolor => println!("\x1b[38;2;61;220;151m[ok]\x1b[0m {msg}"),
            ColorLevel::Ansi16 => println!("\x1b[32m[ok]\x1b[0m {msg}"),
            ColorLevel::None => println!("[ok] {msg}"),
        }
    }

    pub fn info(&self, msg: &str) {
        match self.stdout_color {
            ColorLevel::Truecolor => println!("\x1b[38;2;116;184;232m[i]\x1b[0m  {msg}"),
            ColorLevel::Ansi16 => println!("\x1b[36m[i]\x1b[0m  {msg}"),
            ColorLevel::None => println!("[i]  {msg}"),
        }
    }

    pub fn empty(&self, msg: &str) {
        match self.stdout_color {
            ColorLevel::Truecolor => println!("\x1b[38;2;116;184;232m[empty]\x1b[0m {msg}"),
            ColorLevel::Ansi16 => println!("\x1b[36m[empty]\x1b[0m {msg}"),
            ColorLevel::None => println!("[empty] {msg}"),
        }
    }

    pub fn prompt(&self, cmd: &str) {
        match self.stdout_color {
            ColorLevel::Truecolor => println!("  \x1b[38;2;255;146;84m$\x1b[0m {cmd}"),
            ColorLevel::Ansi16 => println!("  \x1b[91m$\x1b[0m {cmd}"),
            ColorLevel::None => println!("  $ {cmd}"),
        }
    }

    pub fn warn(&self, msg: &str) {
        match self.stderr_color {
            ColorLevel::Truecolor => eprintln!("\x1b[38;2;255;194;71m[!]\x1b[0m  {msg}"),
            ColorLevel::Ansi16 => eprintln!("\x1b[33m[!]\x1b[0m  {msg}"),
            ColorLevel::None => eprintln!("[!]  {msg}"),
        }
    }

    pub fn fail(&self, msg: &str) {
        match self.stderr_color {
            ColorLevel::Truecolor => eprintln!("\x1b[38;2;255;92;108m[x]\x1b[0m  {msg}"),
            ColorLevel::Ansi16 => eprintln!("\x1b[31m[x]\x1b[0m  {msg}"),
            ColorLevel::None => eprintln!("[x]  {msg}"),
        }
    }
}
