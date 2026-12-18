//! Cross-platform shell/session backends: Kali WSL 2, native Linux/Windows local shell,
//! SSH remote Kali, and direct `-e <cmd...>` execution (for `pwn-broker` `terminal = "pwn-term"`).

use std::path::PathBuf;

use portable_pty::CommandBuilder;

use crate::cli::CliBackend;
use crate::config::Config;

#[derive(Debug, Clone)]
pub enum SessionBackend {
    Local {
        shell: Option<String>,
        cwd: Option<PathBuf>,
    },
    Wsl {
        distro: String,
        cd_posix: Option<String>,
    },
    Ssh {
        host: String,
        extra_args: Vec<String>,
    },
    Exec {
        argv: Vec<String>,
        cwd: Option<PathBuf>,
    },
}

impl SessionBackend {
    pub fn short_label(&self) -> String {
        match self {
            Self::Local { .. } => {
                #[cfg(target_os = "windows")]
                {
                    "local-win".to_string()
                }
                #[cfg(not(target_os = "windows"))]
                {
                    "local".to_string()
                }
            }
            Self::Wsl { distro, .. } => {
                if distro.eq_ignore_ascii_case("kali-linux") {
                    "kali-wsl".to_string()
                } else {
                    format!("wsl:{distro}")
                }
            }
            Self::Ssh { host, .. } => format!("ssh:{host}"),
            Self::Exec { argv, .. } => argv
                .first()
                .and_then(|s| std::path::Path::new(s).file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "exec".to_string()),
        }
    }

    pub fn is_wsl(&self) -> bool {
        matches!(self, Self::Wsl { .. })
    }

    /// Build the `portable-pty` command to spawn inside the PTY.
    pub fn build_command(
        &self,
        pane_id: u64,
        target_name: Option<&str>,
        target_ip: Option<&str>,
    ) -> CommandBuilder {
        let mut cmd = match self {
            Self::Exec { argv, cwd } => {
                let prog = argv.first().cloned().unwrap_or_else(default_local_shell);
                let mut cb = CommandBuilder::new(prog);
                if argv.len() > 1 {
                    cb.args(&argv[1..]);
                }
                if let Some(dir) = cwd {
                    cb.cwd(dir);
                }
                cb
            }
            Self::Wsl { distro, cd_posix } => {
                let mut cb = CommandBuilder::new("wsl.exe");
                cb.args(["-d", distro]);
                if let Some(dir) = cd_posix {
                    cb.args(["--cd", dir]);
                } else {
                    cb.args(["--cd", "~"]);
                }
                cb
            }
            Self::Ssh { host, extra_args } => {
                let mut cb = CommandBuilder::new("ssh");
                cb.arg("-t");
                for a in extra_args {
                    cb.arg(a);
                }
                // `--` prevents hostnames beginning with `-` from being parsed as ssh options.
                cb.arg("--");
                cb.arg(host);
                cb
            }
            Self::Local { shell, cwd } => {
                let prog = shell.clone().unwrap_or_else(default_local_shell);
                let mut cb = CommandBuilder::new(prog);
                if let Some(dir) = cwd {
                    cb.cwd(dir);
                } else if let Some(home) = dirs::home_dir() {
                    cb.cwd(home);
                }
                cb
            }
        };

        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("PWN_TERM", "1");
        cmd.env("PWN_TERM_PANE", pane_id.to_string());
        if let Some(t) = target_name {
            cmd.env("PWN_TARGET", t);
        }
        if let Some(ip) = target_ip {
            cmd.env("PWN_TARGET_IP", ip);
        }
        // Forward PWN_* environment variables into WSL guests via WSLENV.
        if self.is_wsl() {
            let mut wslenv_parts: Vec<String> = std::env::var("WSLENV")
                .ok()
                .filter(|s| !s.is_empty())
                .into_iter()
                .collect();
            wslenv_parts.push("PWN_TERM/u:PWN_TERM_PANE/u:PWN_TARGET/u:PWN_TARGET_IP/u".into());
            cmd.env("WSLENV", wslenv_parts.join(":"));
        }
        cmd
    }
}

/// Choose the initial session backend from CLI overrides, config defaults, and host OS.
pub fn resolve_backend(
    config: &Config,
    cli_backend: Option<CliBackend>,
    wsl_distro: Option<&str>,
    ssh_host: Option<&str>,
    cwd: Option<PathBuf>,
    execute: &[String],
) -> SessionBackend {
    if !execute.is_empty() {
        return SessionBackend::Exec {
            argv: execute.to_vec(),
            cwd,
        };
    }

    if let Some(host) = ssh_host {
        return SessionBackend::Ssh {
            host: host.to_string(),
            extra_args: config.backend.ssh_args.clone(),
        };
    }

    let mode = match cli_backend {
        Some(CliBackend::Auto) => "auto",
        Some(CliBackend::Local) => "local",
        Some(CliBackend::Wsl) => "wsl",
        Some(CliBackend::Ssh) => "ssh",
        None => config.backend.default_mode.as_str(),
    };

    match mode {
        "local" => SessionBackend::Local {
            shell: config.backend.local_shell.clone(),
            cwd,
        },
        "wsl" => SessionBackend::Wsl {
            distro: wsl_distro
                .map(String::from)
                .unwrap_or_else(|| config.backend.wsl_distro.clone()),
            cd_posix: cwd.map(|p| p.to_string_lossy().replace('\\', "/")),
        },
        "ssh" => {
            if let Some(host) = &config.backend.ssh_host {
                SessionBackend::Ssh {
                    host: host.clone(),
                    extra_args: config.backend.ssh_args.clone(),
                }
            } else {
                SessionBackend::Local {
                    shell: config.backend.local_shell.clone(),
                    cwd,
                }
            }
        }
        _ => {
            // Auto: on Windows prefer configured Kali WSL distro if installed; on Linux use local shell.
            #[cfg(target_os = "windows")]
            {
                let distro = wsl_distro
                    .map(String::from)
                    .unwrap_or_else(|| config.backend.wsl_distro.clone());
                if has_wsl_distro(&distro) {
                    return SessionBackend::Wsl {
                        distro,
                        cd_posix: cwd.map(|p| p.to_string_lossy().replace('\\', "/")),
                    };
                }
            }
            SessionBackend::Local {
                shell: config.backend.local_shell.clone(),
                cwd,
            }
        }
    }
}

pub fn default_local_shell() -> String {
    #[cfg(target_os = "windows")]
    {
        // Prefer PowerShell 7 if installed, else Windows PowerShell 5.1.
        if which_in_path("pwsh.exe") {
            "pwsh.exe".to_string()
        } else {
            "powershell.exe".to_string()
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/bash".to_string())
    }
}

#[cfg(target_os = "windows")]
fn which_in_path(exe: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path).any(|dir| dir.join(exe).is_file())
}

/// Check if a WSL distribution (e.g. `kali-linux`) is registered on Windows without starting it.
#[cfg(target_os = "windows")]
pub fn has_wsl_distro(wanted: &str) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(out) = std::process::Command::new("wsl.exe")
        .args(["-l", "-q"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let decoded = decode_wsl_output(&out.stdout);
    decoded
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .any(|l| l.eq_ignore_ascii_case(wanted))
}

#[cfg(target_os = "windows")]
fn decode_wsl_output(bytes: &[u8]) -> String {
    // `wsl.exe -l -q` emits UTF-16LE on Windows.
    if bytes.len() >= 2 && bytes[1] == 0 {
        let u16s: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

#[cfg(not(target_os = "windows"))]
pub fn has_wsl_distro(_wanted: &str) -> bool {
    false
}
