//! Cross-platform `pwn-broker` path resolution.
//!
//! On Linux this points directly at `/opt/pwn-broker` and `~/pwn-broker`.
//! On Windows (when driving Kali WSL 2) this transparently bridges Linux POSIX
//! paths to `\\wsl.localhost\<distro>\...` so `pwn-term` reads `box.toml`,
//! `creds.toml`, `playbooks`, `serve`, `scans`, and writes recordings natively.

use std::path::{Path, PathBuf};

use crate::config::Config;

/// Check that a single path segment (WSL distro name, `box_id`, etc.) cannot escape its parent.
pub fn is_safe_path_component(seg: &str) -> bool {
    !seg.is_empty()
        && seg != "."
        && seg != ".."
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.contains(':')
        && !seg.contains('\0')
        && seg
            .chars()
            .all(|c| !c.is_control())
}

fn sanitize_distro(raw: &str) -> String {
    let trimmed = raw.trim();
    if is_safe_path_component(trimmed) {
        trimmed.to_string()
    } else {
        "kali-linux".to_string()
    }
}

#[derive(Debug, Clone)]
pub struct BrokerPaths {
    /// Host-accessible path to `/opt/pwn-broker`.
    pub opt: PathBuf,
    /// Host-accessible path to `~/pwn-broker`.
    pub home: PathBuf,
    /// When bridging to WSL on Windows, the distribution name (e.g. `kali-linux`).
    pub wsl_distro: Option<String>,
    /// POSIX path of `/opt/pwn-broker` inside the Kali environment.
    pub opt_posix: String,
    /// POSIX path of `~/pwn-broker` inside the Kali environment.
    pub home_posix: String,
}

impl BrokerPaths {
    pub fn resolve(
        config: &Config,
        opt_override: Option<&Path>,
        home_override: Option<&Path>,
        wsl_distro_override: Option<&str>,
        allow_wsl_bridge: bool,
    ) -> Self {
        let opt_cfg = opt_override
            .map(PathBuf::from)
            .or_else(|| config.broker.opt_path.clone())
            .or_else(|| std::env::var_os("PWN_BROKER_OPT").filter(|v| !v.is_empty()).map(PathBuf::from));

        let home_cfg = home_override
            .map(PathBuf::from)
            .or_else(|| config.broker.home_path.clone())
            .or_else(|| std::env::var_os("PWN_BROKER_HOME").filter(|v| !v.is_empty()).map(PathBuf::from));

        #[cfg(target_os = "windows")]
        {
            if let Some(opt) = opt_cfg {
                let home = home_cfg.unwrap_or_else(|| {
                    dirs::home_dir()
                        .unwrap_or_else(|| PathBuf::from("."))
                        .join("pwn-broker")
                });
                let opt_posix = opt.to_string_lossy().replace('\\', "/");
                let home_posix = home.to_string_lossy().replace('\\', "/");
                return Self {
                    opt,
                    home,
                    wsl_distro: None,
                    opt_posix,
                    home_posix,
                };
            }

            if allow_wsl_bridge {
                let raw_distro = wsl_distro_override
                    .map(String::from)
                    .unwrap_or_else(|| config.backend.wsl_distro.clone());
                let distro = sanitize_distro(&raw_distro);
                let wsl_root = PathBuf::from(format!(r"\\wsl.localhost\{distro}"));
                let opt = wsl_root.join("opt").join("pwn-broker");
                let (home, home_posix) = if let Some(h) = home_cfg {
                    let hp = h.to_string_lossy().replace('\\', "/");
                    (h, hp)
                } else if is_wsl_distro_running(&distro) {
                    resolve_wsl_home(&wsl_root, config.backend.wsl_user.as_deref(), &opt)
                } else {
                    let user = config.backend.wsl_user.as_deref().unwrap_or("kali");
                    let hp = if user == "root" {
                        "/root/pwn-broker".to_string()
                    } else {
                        format!("/home/{user}/pwn-broker")
                    };
                    let mut h = wsl_root.clone();
                    for seg in hp.trim_start_matches('/').split('/').filter(|s| !s.is_empty()) {
                        h.push(seg);
                    }
                    (h, hp)
                };
                return Self {
                    opt,
                    home,
                    wsl_distro: Some(distro),
                    opt_posix: "/opt/pwn-broker".to_string(),
                    home_posix,
                };
            }

            let home = home_cfg.unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("pwn-broker")
            });
            Self {
                opt: PathBuf::from("/opt/pwn-broker"),
                home: home.clone(),
                wsl_distro: None,
                opt_posix: "/opt/pwn-broker".to_string(),
                home_posix: home.to_string_lossy().replace('\\', "/"),
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = (wsl_distro_override, allow_wsl_bridge);
            let opt = opt_cfg.unwrap_or_else(|| PathBuf::from("/opt/pwn-broker"));
            let user_home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/root"));
            let home = home_cfg
                .or_else(|| read_config_home(&opt.join("config.toml"), &user_home))
                .unwrap_or_else(|| user_home.join("pwn-broker"));
            let opt_posix = opt.to_string_lossy().to_string();
            let home_posix = home.to_string_lossy().to_string();
            Self {
                opt,
                home,
                wsl_distro: None,
                opt_posix,
                home_posix,
            }
        }
    }

    /// Re-resolve WSL user home once the WSL distro transitions from Stopped -> Running.
    pub fn refresh_wsl_home(&mut self, wsl_user_override: Option<&str>) {
        #[cfg(target_os = "windows")]
        if let Some(distro) = &self.wsl_distro {
            if is_wsl_distro_running(distro) {
                let wsl_root = PathBuf::from(format!(r"\\wsl.localhost\{distro}"));
                let (home, home_posix) = resolve_wsl_home(&wsl_root, wsl_user_override, &self.opt);
                self.home = home;
                self.home_posix = home_posix;
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = wsl_user_override;
    }

    pub fn run(&self) -> PathBuf {
        self.opt.join("run")
    }

    pub fn open_lock(&self) -> PathBuf {
        self.run().join("open.toml")
    }

    pub fn run_box(&self) -> PathBuf {
        self.run().join("box")
    }

    pub fn run_notes(&self) -> PathBuf {
        self.run().join("notes")
    }

    pub fn run_recordings(&self) -> PathBuf {
        self.run().join("recordings")
    }

    pub fn run_vpn_marker(&self) -> PathBuf {
        self.run().join("vpn").join("marker.toml")
    }

    pub fn run_serve_marker(&self) -> PathBuf {
        self.run().join("serve").join("marker.toml")
    }

    pub fn run_scans_dir(&self, box_id: &str) -> PathBuf {
        let safe_id = if is_safe_path_component(box_id) {
            box_id
        } else {
            "_invalid_"
        };
        self.run().join("scans").join(safe_id)
    }

    pub fn upload_tools_dir(&self) -> PathBuf {
        self.opt.join("upload")
    }

    pub fn tools_state(&self) -> PathBuf {
        self.opt.join("tools").join("installed.toml")
    }

    pub fn tools_dir(&self) -> PathBuf {
        self.opt.join("tools")
    }

    pub fn ipc_socket_default(&self) -> PathBuf {
        self.run().join("broker.sock")
    }

    pub fn active_dir(&self) -> PathBuf {
        self.home.join("active")
    }

    /// Safely translate a POSIX path stored inside `pwn-broker` TOML/marker files
    /// (e.g. `/home/kali/pwn-broker/active/2026-11-14_htb_forest`) into a host path.
    ///
    /// When WSL bridging is active, requires an absolute POSIX path (`/...`) with no backslashes,
    /// colons, or NUL bytes, normalizing `..` strictly inside `\\wsl.localhost\<distro>`. Returns
    /// `None` for any path that would escape WSL (such as Windows drive paths or remote UNC shares).
    pub fn try_posix_to_host(&self, posix: &str) -> Option<PathBuf> {
        if let Some(distro) = &self.wsl_distro {
            let safe_distro = sanitize_distro(distro);
            let rel = posix.strip_prefix('/')?;
            let mut clean_segs: Vec<&str> = Vec::new();
            for seg in rel.split('/') {
                if seg.is_empty() || seg == "." {
                    continue;
                }
                if seg == ".." {
                    clean_segs.pop();
                    continue;
                }
                if seg.contains('\\') || seg.contains(':') || seg.contains('\0') {
                    return None;
                }
                clean_segs.push(seg);
            }
            let mut out = PathBuf::from(format!(r"\\wsl.localhost\{safe_distro}"));
            for seg in clean_segs {
                out.push(seg);
            }
            return Some(out);
        }
        Some(PathBuf::from(posix))
    }

    /// Confined fallback wrapper over [`Self::try_posix_to_host`]: when WSL bridging is active,
    /// invalid or non-POSIX paths remain confined to the distro root and never fall through to
    /// raw Windows drive or UNC paths.
    pub fn posix_to_host(&self, posix: &str) -> PathBuf {
        if let Some(p) = self.try_posix_to_host(posix) {
            return p;
        }
        if let Some(distro) = &self.wsl_distro {
            return PathBuf::from(format!(r"\\wsl.localhost\{}", sanitize_distro(distro)));
        }
        PathBuf::from(posix)
    }

    /// Translate a host path back into its Kali POSIX path (for recording markers / shell `cd`).
    pub fn host_to_posix(&self, host: &Path) -> String {
        if let Some(distro) = &self.wsl_distro {
            let prefix = format!(r"\\wsl.localhost\{distro}");
            let s = host.to_string_lossy();
            if let Some(rest) = s.strip_prefix(&prefix) {
                let clean = rest.replace('\\', "/");
                return if clean.starts_with('/') {
                    clean
                } else {
                    format!("/{clean}")
                };
            }
        }
        host.to_string_lossy().replace('\\', "/")
    }
}

#[cfg(target_os = "windows")]
pub fn is_wsl_distro_running(wanted: &str) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(out) = std::process::Command::new("wsl.exe")
        .args(["-l", "-q", "--running"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    let decoded = if out.stdout.len() >= 2 && out.stdout[1] == 0 {
        let u16s: Vec<u16> = out
            .stdout
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    decoded
        .lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .any(|l| l.eq_ignore_ascii_case(wanted))
}

#[cfg(not(target_os = "windows"))]
pub fn is_wsl_distro_running(_wanted: &str) -> bool {
    false
}

#[cfg(target_os = "windows")]
fn resolve_wsl_home(wsl_root: &Path, user_override: Option<&str>, opt: &Path) -> (PathBuf, String) {
    let user_home_posix = if let Some(u) = user_override {
        if u == "root" {
            "/root".to_string()
        } else {
            format!("/home/{u}")
        }
    } else {
        // Prefer a user folder under /home that already has pwn-broker, else /home/kali.
        let home_dir = wsl_root.join("home");
        let mut candidate = None;
        if let Ok(entries) = std::fs::read_dir(&home_dir) {
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            for name in &names {
                if home_dir.join(name).join("pwn-broker").exists() {
                    candidate = Some(format!("/home/{name}"));
                    break;
                }
            }
            if candidate.is_none() {
                if let Some(first) = names.first() {
                    candidate = Some(format!("/home/{first}"));
                }
            }
        }
        candidate.unwrap_or_else(|| "/home/kali".to_string())
    };

    // Respect `home = "..."` inside /opt/pwn-broker/config.toml if set, confined under wsl_root.
    let raw_home_posix = read_config_home_posix(&opt.join("config.toml"), &user_home_posix)
        .unwrap_or_else(|| format!("{user_home_posix}/pwn-broker"));

    let fallback_posix = format!("{user_home_posix}/pwn-broker");
    let (host, home_posix) = match confine_posix_under_root(wsl_root, &raw_home_posix) {
        Some(h) => (h, raw_home_posix),
        None => {
            let h = confine_posix_under_root(wsl_root, &fallback_posix)
                .unwrap_or_else(|| wsl_root.join("home").join("kali").join("pwn-broker"));
            (h, fallback_posix)
        }
    };
    (host, home_posix)
}

#[cfg(target_os = "windows")]
fn confine_posix_under_root(root: &Path, posix: &str) -> Option<PathBuf> {
    let rel = posix.strip_prefix('/')?;
    let mut clean_segs: Vec<&str> = Vec::new();
    for seg in rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            clean_segs.pop();
            continue;
        }
        if seg.contains('\\') || seg.contains(':') || seg.contains('\0') {
            return None;
        }
        clean_segs.push(seg);
    }
    let mut out = root.to_path_buf();
    for seg in clean_segs {
        out.push(seg);
    }
    Some(out)
}

#[cfg(target_os = "windows")]
fn read_config_home_posix(config_toml: &Path, user_home_posix: &str) -> Option<String> {
    let text = std::fs::read_to_string(config_toml).ok()?;
    let val: toml::Value = toml::from_str(&text).ok()?;
    let home = val.get("home")?.as_str()?.trim();
    if home.is_empty() {
        return None;
    }
    if home == "~" {
        Some(user_home_posix.to_string())
    } else if let Some(rest) = home.strip_prefix("~/") {
        Some(format!("{user_home_posix}/{rest}"))
    } else {
        Some(home.to_string())
    }
}

#[cfg(not(target_os = "windows"))]
fn read_config_home(config_toml: &Path, user_home: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(config_toml).ok()?;
    let val: toml::Value = toml::from_str(&text).ok()?;
    let home = val.get("home")?.as_str()?.trim();
    if home.is_empty() {
        return None;
    }
    if home == "~" {
        Some(user_home.to_path_buf())
    } else if let Some(rest) = home.strip_prefix("~/") {
        Some(user_home.join(rest))
    } else {
        Some(PathBuf::from(home))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wsl_posix_roundtrip() {
        let paths = BrokerPaths {
            opt: PathBuf::from(r"\\wsl.localhost\kali-linux\opt\pwn-broker"),
            home: PathBuf::from(r"\\wsl.localhost\kali-linux\home\kali\pwn-broker"),
            wsl_distro: Some("kali-linux".into()),
            opt_posix: "/opt/pwn-broker".into(),
            home_posix: "/home/kali/pwn-broker".into(),
        };
        let host = paths.posix_to_host("/home/kali/pwn-broker/active/forest");
        assert!(host.to_string_lossy().contains("kali-linux"));
        assert_eq!(
            paths.host_to_posix(&host),
            "/home/kali/pwn-broker/active/forest"
        );
    }
}
