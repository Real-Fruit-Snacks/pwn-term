//! User configuration (`~/.config/pwn-term/config.toml` or `%APPDATA%\pwn-term\config.toml`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::theme::ThemeKind;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not read {path}: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not parse {path}: {source}")]
    Parse {
        path: PathBuf,
        #[source]
        source: Box<toml::de::Error>,
    },
    #[error("could not write {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub theme: ThemeKind,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub backend: BackendConfig,
    pub broker: BrokerConfig,
    pub highlight: HighlightConfig,
    pub record: RecordConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeKind::CycloramaDawn,
            font: FontConfig::default(),
            window: WindowConfig::default(),
            backend: BackendConfig::default(),
            broker: BrokerConfig::default(),
            highlight: HighlightConfig::default(),
            record: RecordConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct FontConfig {
    /// Terminal monospace font size in logical pixels.
    pub size: f32,
    /// Line-height multiplier relative to font metrics.
    pub line_height: f32,
    /// Optional custom monospace TTF/OTF path (overrides embedded Azeret Mono).
    pub custom_mono_path: Option<PathBuf>,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            size: 14.5,
            line_height: 1.25,
            custom_mono_path: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Osc52Policy {
    /// Ignore remote OSC 52 clipboard writes (safe default for untrusted lab hosts).
    #[default]
    Disabled,
    /// Allow OSC 52 clipboard writes only from the currently focused pane (max 64 KiB).
    FocusedOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowConfig {
    pub width: u32,
    pub height: u32,
    pub scrollback_lines: usize,
    pub copy_on_select: bool,
    pub padding_px: u32,
    pub osc52_clipboard: Osc52Policy,
    /// Bind `Ctrl+K` to open the command palette on the primary screen (`Ctrl+Shift+P` always opens it).
    pub ctrl_k_opens_palette: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            width: 1360,
            height: 840,
            scrollback_lines: 10_000,
            copy_on_select: false,
            padding_px: 8,
            osc52_clipboard: Osc52Policy::Disabled,
            ctrl_k_opens_palette: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BackendConfig {
    /// "auto" | "local" | "wsl" | "ssh"
    pub default_mode: String,
    /// Default WSL distro on Windows (e.g. "kali-linux").
    pub wsl_distro: String,
    /// Optional WSL username override for resolving `~/pwn-broker` via `\\wsl.localhost\`.
    pub wsl_user: Option<String>,
    /// Optional default SSH target (e.g. "kali@10.0.0.5").
    pub ssh_host: Option<String>,
    /// Extra SSH arguments (e.g. `["-p", "2222"]`).
    pub ssh_args: Vec<String>,
    /// Optional local shell override (defaults to `$SHELL` on Linux or `pwsh.exe`/`powershell.exe` on Windows).
    pub local_shell: Option<String>,
}

impl Default for BackendConfig {
    fn default() -> Self {
        Self {
            default_mode: "auto".to_string(),
            wsl_distro: "kali-linux".to_string(),
            wsl_user: None,
            ssh_host: None,
            ssh_args: Vec::new(),
            local_shell: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BrokerConfig {
    /// Override `/opt/pwn-broker` on Linux (or host path when bridged).
    pub opt_path: Option<PathBuf>,
    /// Override `~/pwn-broker`.
    pub home_path: Option<PathBuf>,
    /// Background state refresh interval in milliseconds.
    pub poll_ms: u64,
    /// Optional Unix socket (Linux) or TCP address (e.g. `127.0.0.1:47391`) for co-evolved pwn-broker push IPC.
    pub ipc_endpoint: Option<String>,
    /// Default LPORT suggested when auto-filling `<LPORT>` in playbooks.
    pub default_lport: u16,
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            opt_path: None,
            home_path: None,
            poll_ms: 1500,
            ipc_endpoint: None,
            default_lport: 4444,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HighlightConfig {
    /// Master toggle for live pentest semantic highlighting.
    pub enabled: bool,
    /// Automatically pause semantic highlights while a pane is in alternate screen (vim, htop, less).
    pub pause_in_alt_screen: bool,
    /// Highlight active box target IPs & hostnames in Beacon Orange.
    pub highlight_box_targets: bool,
    /// Highlight local VPN tunnel IP (`tun0`/`wg0`) in Glacial Steel.
    pub highlight_vpn_ip: bool,
    /// Highlight IPv4 / CIDR / IPv6 addresses.
    pub highlight_ips: bool,
    /// Highlight MAC addresses.
    pub highlight_macs: bool,
    /// Highlight open ports, services, and URLs.
    pub highlight_ports_and_urls: bool,
    /// Highlight NTLM/Kerberos hashes, flags (`HTB{...}`), CVEs, and private keys.
    pub highlight_secrets_and_cves: bool,
    /// Highlight pentest keywords (`Pwn3d!`, `VULNERABLE`, `ADMIN`, `DENIED`, etc.).
    pub highlight_keywords: bool,
    /// User-defined regex rules applied on top of built-in rules.
    pub custom_rules: Vec<CustomHighlightRule>,
}

impl Default for HighlightConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            pause_in_alt_screen: true,
            highlight_box_targets: true,
            highlight_vpn_ip: true,
            highlight_ips: true,
            highlight_macs: true,
            highlight_ports_and_urls: true,
            highlight_secrets_and_cves: true,
            highlight_keywords: true,
            custom_rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomHighlightRule {
    pub name: String,
    pub pattern: String,
    /// Foreground hex (`#RRGGBB`).
    pub fg: String,
    /// Optional subtle background pill hex (`#RRGGBB`).
    pub bg: Option<String>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default = "default_true")]
    pub case_insensitive: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordConfig {
    /// Automatically render the pwn-broker `.txt` timed transcript when recording stops.
    pub auto_render_text: bool,
    /// Write a pwn-broker `run/recordings/<pid>` marker so `pwn-broker status` / `finish` know a pane is recording.
    pub write_broker_marker: bool,
    /// Fallback folder when recording with no active pwn-broker box.
    pub fallback_dir: Option<PathBuf>,
}

impl Default for RecordConfig {
    fn default() -> Self {
        Self {
            auto_render_text: true,
            write_broker_marker: true,
            fallback_dir: None,
        }
    }
}

impl Config {
    pub fn default_path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("pwn-term")
            .join("config.toml")
    }

    pub fn load(override_path: Option<&Path>) -> Result<(Self, PathBuf), ConfigError> {
        let path = override_path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_path);
        if !path.exists() {
            return Ok((Self::default(), path));
        }
        let raw = fs::read_to_string(&path).map_err(|source| ConfigError::Read {
            path: path.clone(),
            source,
        })?;
        let parsed: Self = toml::from_str(&raw).map_err(|source| ConfigError::Parse {
            path: path.clone(),
            source: Box::new(source),
        })?;
        Ok((parsed, path))
    }

    pub fn save_starter(&self, path: &Path) -> Result<(), ConfigError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| ConfigError::Write {
                path: path.to_path_buf(),
                source,
            })?;
        }
        let serialized = toml::to_string_pretty(self).expect("Config serialization is infallible");
        fs::write(path, serialized).map_err(|source| ConfigError::Write {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips_toml() {
        let cfg = Config::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&text).unwrap();
        assert_eq!(parsed.theme, ThemeKind::CycloramaDawn);
        assert!(parsed.highlight.enabled);
        assert_eq!(parsed.backend.wsl_distro, "kali-linux");
    }

    fn load(text: impl AsRef<[u8]>) -> Result<Config, ConfigError> {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        fs::write(&path, text).unwrap();
        let (config, from) = Config::load(Some(&path))?;
        assert_eq!(from, path);
        Ok(config)
    }

    #[test]
    fn a_missing_file_gives_the_defaults_and_is_not_created() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("nowhere").join("config.toml");
        let (config, from) = Config::load(Some(&path)).unwrap();
        assert_eq!(from, path);
        assert_eq!(config.broker.poll_ms, 1500);
        assert!(!path.exists());
    }

    /// People write only the settings they want to change.
    #[test]
    fn a_short_file_keeps_the_other_defaults() {
        let config = load(
            r##"
            theme = "alabaster-day"
            some_setting_of_a_later_version = 1

            [window]
            osc52_clipboard = "focused-only"

            [backend]
            ssh_args = ["-p", "2222"]

            [[highlight.custom_rules]]
            name = "ticket"
            pattern = "T-[0-9]+"
            fg = "#ff8800"
            "##,
        )
        .unwrap();
        assert_eq!(config.theme, ThemeKind::AlabasterDay);
        assert_eq!(config.window.osc52_clipboard, Osc52Policy::FocusedOnly);
        assert_eq!(config.window.scrollback_lines, 10_000);
        assert_eq!(config.backend.ssh_args, ["-p", "2222"]);
        assert_eq!(config.backend.default_mode, "auto");
        assert!(config.highlight.enabled);
        let rule = &config.highlight.custom_rules[0];
        assert_eq!((rule.name.as_str(), rule.bold), ("ticket", false));
        assert!(rule.case_insensitive);

        let empty = load("").unwrap();
        assert_eq!(empty.window.osc52_clipboard, Osc52Policy::Disabled);
    }

    /// Notepad can put a byte order mark in front.
    #[test]
    fn a_file_saved_with_a_byte_order_mark_loads() {
        let config = load("\u{feff}[font]\r\nsize = 18.0\r\n").unwrap();
        assert_eq!(config.font.size, 18.0);
    }

    /// Falling back to the defaults would hide that the settings in the file are not in use.
    #[test]
    fn a_broken_file_is_an_error_that_names_it() {
        for text in [
            "[window",
            "[window]\nwidth = \"wide\"",
            "[window]\nosc52_clipboard = \"always\"",
            "[broker]\ndefault_lport = 70000",
        ] {
            let err = load(text).unwrap_err();
            assert!(matches!(err, ConfigError::Parse { .. }), "{text}: {err}");
            assert!(err.to_string().contains("config.toml"), "{err}");
        }
        let err = load(b"theme = \"\xff\"").unwrap_err();
        assert!(matches!(err, ConfigError::Read { .. }), "{err}");
    }

    #[test]
    fn a_saved_starter_file_loads_with_the_same_settings() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("new").join("folder").join("config.toml");
        let mut config = Config::default();
        config.font.size = 13.0;
        config.backend.ssh_host = Some("kali@10.0.0.5".into());
        config.broker.home_path = Some(PathBuf::from(r#"C:\it's "here""#));
        config.save_starter(&path).unwrap();
        let (loaded, _) = Config::load(Some(&path)).unwrap();
        assert_eq!(
            toml::to_string(&loaded).unwrap(),
            toml::to_string(&config).unwrap()
        );
        assert!(config.save_starter(tmp.path()).is_err());
    }
}
