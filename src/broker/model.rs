//! Data models mirroring `pwn-broker`'s on-disk TOML schemas and runtime markers.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagInfo {
    pub value: String,
    pub at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxToolRecord {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub build: u64,
    #[serde(default)]
    pub removed: Option<DateTime<Utc>>,
    #[serde(default)]
    pub dependency: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoxInfo {
    pub id: String,
    pub name: String,
    pub platform: String,
    #[serde(default)]
    pub os: String,
    #[serde(default)]
    pub difficulty: String,
    #[serde(default)]
    pub status: String,
    pub started: Option<DateTime<Utc>>,
    pub finished: Option<DateTime<Utc>>,
    pub last_target: Option<String>,
    #[serde(default)]
    pub flags: BTreeMap<String, FlagInfo>,
    #[serde(default)]
    pub tools: Vec<BoxToolRecord>,
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Host-accessible path to the box folder.
    #[serde(skip)]
    pub folder_host: PathBuf,
    /// POSIX path inside Kali.
    #[serde(default)]
    pub folder_posix: String,
}

impl BoxInfo {
    pub fn active_tools_count(&self) -> usize {
        self.tools.iter().filter(|t| t.removed.is_none()).count()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetInfo {
    #[serde(default)]
    pub box_id: String,
    #[serde(default)]
    pub box_name: String,
    pub name: String,
    #[serde(default)]
    pub ips: Vec<String>,
    #[serde(default)]
    pub hostnames: Vec<String>,
    #[serde(default)]
    pub scope: String,
}

impl TargetInfo {
    pub fn primary_address(&self) -> Option<&str> {
        self.ips
            .first()
            .or_else(|| self.hostnames.first())
            .map(String::as_str)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredInfo {
    pub n: u32,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub domain: String,
    /// Never serialized to JSON/CLI status dumps so credentials cannot leak into logs or `--json` output.
    #[serde(default, skip_serializing)]
    pub secret: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub found_on: String,
    #[serde(default)]
    pub works_on: Vec<String>,
    #[serde(default)]
    pub note: String,
}

impl CredInfo {
    /// Display label with secret always masked (`user@DOMAIN [ntlm]`).
    pub fn masked_label(&self) -> String {
        let principal = if self.domain.is_empty() {
            self.username.clone()
        } else {
            format!("{}\\{}", self.domain, self.username)
        };
        let kind = if self.kind.is_empty() {
            "secret"
        } else {
            &self.kind
        };
        format!("#{} {} [{}]", self.n, principal, kind)
    }

    pub fn is_hash(&self) -> bool {
        let k = self.kind.to_ascii_lowercase();
        k.contains("hash") || k.contains("ntlm") || k.contains("lm")
    }

    /// Ready-to-paste `nxc` auth flags.
    pub fn netexec_flags(&self) -> String {
        let user = shell_single_quote(&self.username);
        let secret = shell_single_quote(&self.secret);
        let flag = if self.is_hash() { "-H" } else { "-p" };
        if self.domain.is_empty() {
            format!("-u {user} {flag} {secret}")
        } else {
            let dom = shell_single_quote(&self.domain);
            format!("-d {dom} -u {user} {flag} {secret}")
        }
    }

    /// Ready-to-paste Impacket target specifier with every shell-sensitive component safely quoted.
    pub fn impacket_spec(&self, target_addr: &str) -> String {
        let principal = if self.domain.is_empty() {
            sanitize_shell_inline(&self.username)
        } else {
            format!(
                "{}/{}",
                sanitize_shell_inline(&self.domain),
                sanitize_shell_inline(&self.username)
            )
        };
        let target = sanitize_shell_inline(target_addr);
        if self.is_hash() {
            let clean_secret = sanitize_shell_inline(&self.secret);
            let hash = if clean_secret.contains(':') {
                clean_secret
            } else {
                format!(":{clean_secret}")
            };
            format!(
                "-hashes {} {}",
                shell_single_quote(&hash),
                shell_single_quote(&format!("{principal}@{target}"))
            )
        } else {
            let full = format!(
                "{principal}:{}@{target}",
                sanitize_shell_inline(&self.secret)
            );
            shell_single_quote(&full)
        }
    }
}

/// Remove ASCII control characters (`\r`, `\n`, `\0`, ESC) before interpolating into shell commands.
pub fn sanitize_shell_inline(s: &str) -> String {
    s.chars().filter(|&c| !c.is_control()).collect()
}

pub fn shell_single_quote(s: &str) -> String {
    let clean = sanitize_shell_inline(s);
    if !clean.is_empty()
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':' | '@' | '/'))
    {
        return clean;
    }
    format!("'{}'", clean.replace('\'', "'\"'\"'"))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct VpnStatus {
    pub running: bool,
    pub interface: Option<String>,
    pub address: Option<String>,
    pub file: Option<String>,
    pub box_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServedFile {
    /// Relative URL path starting with `/` (e.g. `/linpeas.sh` or `/chisel/chisel`).
    pub url_path: String,
    /// Full HTTP URL including the run's random secret segment.
    #[serde(skip_serializing)]
    pub full_url: String,
    /// Filename only (e.g. `linpeas.sh`).
    pub filename: String,
    /// Ready-to-paste Linux `wget` command.
    #[serde(skip_serializing)]
    pub linux_cmd: String,
    /// Ready-to-paste Windows PowerShell download command.
    #[serde(skip_serializing)]
    pub windows_cmd: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServeStatus {
    pub pid: u32,
    pub box_id: String,
    pub box_name: String,
    pub target: String,
    pub folder_posix: String,
    #[serde(skip_serializing)]
    pub secret: String,
    pub address: String,
    pub port: u16,
    pub base_url: String,
    #[serde(skip_serializing)]
    pub upload_url_template: String,
    pub offered: Vec<ServedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanStatus {
    pub pid: u32,
    pub box_id: String,
    pub target: String,
    pub ip: String,
    pub plan: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordingMarker {
    pub pid: u32,
    pub target: String,
    pub cast_posix: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybookEntry {
    pub name: String,
    pub rel: String,
    pub title: String,
    pub package: String,
    pub file_host: PathBuf,
    pub placeholders: Vec<String>,
    pub body_lines: Vec<String>,
    pub commands: Vec<PlaybookCommand>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlaybookCommand {
    /// Nearest markdown heading / comment above the command.
    pub section: String,
    /// Command text (possibly containing `<TargetIP>` etc.).
    pub command: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BrokerSnapshot {
    /// Monotonic counter incremented whenever any state changes.
    pub generation: u64,
    /// Whether the broker opt directory is reachable.
    pub broker_available: bool,
    /// Whether push IPC socket is connected.
    pub ipc_connected: bool,
    pub active_box: Option<BoxInfo>,
    pub targets: Vec<TargetInfo>,
    pub creds: Vec<CredInfo>,
    pub vpn: VpnStatus,
    pub serve: Option<ServeStatus>,
    pub scans: Vec<ScanStatus>,
    pub recordings: Vec<RecordingMarker>,
    /// Shared with the watcher, which keeps the same list until a playbook changes.
    pub playbooks: Arc<Vec<PlaybookEntry>>,
    pub active_tool_count: usize,
    pub last_error: Option<String>,
}

impl BrokerSnapshot {
    /// Current target: matches `box.last_target` or falls back to the first target.
    pub fn current_target(&self) -> Option<&TargetInfo> {
        let active = self.active_box.as_ref()?;
        if let Some(last) = &active.last_target {
            if let Some(t) = self.targets.iter().find(|t| &t.name == last) {
                return Some(t);
            }
        }
        self.targets.first()
    }

    pub fn target_by_name(&self, name: &str) -> Option<&TargetInfo> {
        self.targets.iter().find(|t| t.name == name)
    }

    /// All target IPs across the active box (for semantic highlighting).
    pub fn all_target_ips(&self) -> Vec<String> {
        self.targets
            .iter()
            .flat_map(|t| t.ips.iter().cloned())
            .collect()
    }

    /// All target hostnames across the active box (for semantic highlighting).
    pub fn all_target_hostnames(&self) -> Vec<String> {
        self.targets
            .iter()
            .flat_map(|t| t.hostnames.iter().cloned())
            .collect()
    }

    /// Box elapsed duration formatted `HH:MM` (same format as `pwn-broker/shell/app.py`).
    pub fn elapsed_hhmm(&self) -> Option<String> {
        let started = self.active_box.as_ref()?.started?;
        let secs = (Utc::now() - started).num_seconds().max(0);
        let mins = secs / 60;
        Some(format!("{:02}:{:02}", mins / 60, mins % 60))
    }
}
