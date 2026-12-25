//! Quick-Insert Command Palette (`Ctrl+K` / `Ctrl+Shift+P`):
//! fuzzy search across targets (`@`), masked credentials (`#`), `pwn-playbooks` (`?`)
//! with automatic placeholder substitution and inline variable editing, `serve` URLs (`/`),
//! and terminal/broker actions (`>`).

use std::collections::BTreeMap;

use crate::broker::model::{shell_single_quote, BrokerSnapshot, TargetInfo};
use crate::broker::playbooks::{build_auto_vars, fill_placeholders};
use crate::broker::serve::{mask_serve_secret, windows_upload_line};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteCategory {
    All,
    Targets,
    Creds,
    Playbooks,
    Serve,
    Actions,
}

impl PaletteCategory {
    pub fn prefix(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Targets => "@",
            Self::Creds => "#",
            Self::Playbooks => "?",
            Self::Serve => "/",
            Self::Actions => ">",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::Targets => "@ TARGETS",
            Self::Creds => "# CREDS",
            Self::Playbooks => "? PLAYBOOKS",
            Self::Serve => "/ SERVE",
            Self::Actions => "> ACTIONS",
        }
    }
}

#[derive(Debug, Clone)]
pub enum PaletteAction {
    /// Insert text directly into the active terminal pane (without trailing newline).
    InsertText(String),
    /// Insert a playbook command carrying raw template + auto-filled maps so any interactive
    /// placeholder fill runs in a single pass without ever rescanning substituted secrets.
    InsertPlaybookCommand {
        raw_template: String,
        real_vars: BTreeMap<String, String>,
        display_vars: BTreeMap<String, String>,
        pending: Vec<String>,
        real_ready: String,
    },
    /// Insert a command and press Enter in the active pane.
    RunCommand(String),
    /// Copy text to system clipboard.
    CopyText(String),
    /// Tag the active pane with a target name.
    TagPaneTarget(Option<String>),
    /// Tag the active pane AND cd into the target's folder.
    CdToTarget {
        target: String,
        folder_posix: String,
    },
    /// Drill into a playbook's commands (by playbook `rel`).
    OpenPlaybook(String),
    /// Toggle asciicast v3 recording on active pane.
    ToggleRecording,
    /// Toggle pentest semantic highlighting.
    ToggleHighlight,
    /// Cycle Cyclorama theme (Dawn / Steel / Day).
    CycleTheme,
    /// Split active pane horizontally.
    SplitHorizontal,
    /// Split active pane vertically.
    SplitVertical,
    /// Open a new tab with the default backend.
    NewTabDefault,
    /// Open a new local host shell tab.
    NewTabLocal,
    /// Toggle pane zoom.
    ToggleZoom,
    /// Launch `pwn-broker` prompt in a split pane.
    OpenBrokerPrompt,
    /// Open active box `notes.md` in a split pane with vim.
    OpenNotesPane,
    /// Force refresh `pwn-broker` state.
    RefreshBroker,
}

#[derive(Debug, Clone)]
pub struct PaletteItem {
    pub badge: String,
    pub badge_kind: BadgeKind,
    pub title: String,
    pub subtitle: String,
    pub preview: String,
    pub action: PaletteAction,
    pub score: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeKind {
    Target,
    Cred,
    Playbook,
    Serve,
    Action,
}

/// Interactive state for filling any remaining `<Placeholder>` tokens before inserting a playbook command.
///
/// Substitutes `raw_template` in one single pass over merged auto-vars + user values so values
/// containing `<OtherTag>` or escaped quotes are never re-parsed or corrupted.
#[derive(Debug, Clone)]
pub struct PlaceholderPrompt {
    pub raw_template: String,
    pub real_vars: BTreeMap<String, String>,
    pub display_vars: BTreeMap<String, String>,
    pub pending: Vec<String>,
    pub index: usize,
    pub values: BTreeMap<String, String>,
    pub current_input: String,
}

/// Returns `true` when a playbook `<Placeholder>` name represents a credential or secret
/// (e.g. `<Pass>`, `<Password>`, `<Hash>`, `<NTLM>`, `<Secret>`, `<Token>`, `<ApiKey>`).
pub fn is_secret_placeholder(key: &str) -> bool {
    let inner = key
        .trim()
        .trim_start_matches('<')
        .trim_end_matches('>')
        .to_ascii_lowercase();
    inner.contains("pass")
        || inner.contains("hash")
        || inner.contains("ntlm")
        || inner.contains("secret")
        || inner.contains("token")
        || inner.contains("apikey")
        || inner.contains("api_key")
        || inner.contains("api-key")
        || inner.contains("privkey")
        || inner.contains("aeskey")
        || inner == "key"
}

impl PlaceholderPrompt {
    pub fn current_placeholder(&self) -> &str {
        self.pending
            .get(self.index)
            .map(String::as_str)
            .unwrap_or("")
    }

    pub fn is_current_secret(&self) -> bool {
        is_secret_placeholder(self.current_placeholder())
    }

    pub fn display_input(&self, reveal_secrets: bool) -> String {
        if self.is_current_secret() && !reveal_secrets {
            "•".repeat(self.current_input.chars().count())
        } else {
            self.current_input.clone()
        }
    }

    pub fn preview(&self) -> String {
        self.preview_with_reveal(false)
    }

    pub fn preview_with_reveal(&self, reveal_secrets: bool) -> String {
        let mut merged = if reveal_secrets {
            self.real_vars.clone()
        } else {
            self.display_vars.clone()
        };
        for (k, v) in &self.values {
            let shown = if !reveal_secrets && is_secret_placeholder(k) {
                "••••••••".to_string()
            } else {
                v.clone()
            };
            merged.insert(k.clone(), shown);
        }
        if !self.current_input.is_empty() {
            let key = self.current_placeholder().to_string();
            let shown = if !reveal_secrets && is_secret_placeholder(&key) {
                "••••••••".to_string()
            } else {
                self.current_input.clone()
            };
            merged.insert(key, shown);
        }
        fill_placeholders(&self.raw_template, &merged).0
    }

    pub fn commit_current(&mut self) -> Option<String> {
        let key = self.current_placeholder().to_string();
        if !self.current_input.is_empty() {
            self.values
                .insert(key, std::mem::take(&mut self.current_input));
        }
        self.index += 1;
        if self.index >= self.pending.len() {
            let mut merged = self.real_vars.clone();
            for (k, v) in &self.values {
                merged.insert(k.clone(), v.clone());
            }
            Some(fill_placeholders(&self.raw_template, &merged).0)
        } else {
            None
        }
    }
}

#[derive(Default)]
pub struct CommandPalette {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
    pub visible_rows: usize,
    pub reveal_secrets: bool,
    pub active_playbook: Option<String>,
    pub placeholder_prompt: Option<PlaceholderPrompt>,
    pub items: Vec<PaletteItem>,
}

impl CommandPalette {
    pub fn open_with(
        &mut self,
        category: PaletteCategory,
        snapshot: &BrokerSnapshot,
        pane_target: Option<&TargetInfo>,
        is_recording: bool,
        highlight_on: bool,
        default_lport: u16,
    ) {
        self.open = true;
        self.query = category.prefix().to_string();
        self.selected = 0;
        self.scroll = 0;
        self.reveal_secrets = false;
        self.active_playbook = None;
        self.placeholder_prompt = None;
        self.rebuild(
            snapshot,
            pane_target,
            is_recording,
            highlight_on,
            default_lport,
        );
    }

    pub fn close(&mut self) {
        self.open = false;
        self.query.clear();
        self.active_playbook = None;
        self.placeholder_prompt = None;
        self.reveal_secrets = false;
    }

    /// Add typed text to the prompt or, without one, to the search. Returns whether the
    /// search changed, so that the results need a rebuild.
    pub fn type_text(&mut self, text: &str) -> bool {
        let typed = text.chars().filter(|c| !c.is_control());
        if let Some(prompt) = self.placeholder_prompt.as_mut() {
            prompt.current_input.extend(typed);
            return false;
        }
        let before = self.query.len();
        self.query.extend(typed);
        self.query.len() != before
    }

    /// Whether what is typed now is a secret to show as dots.
    pub fn masks_typing(&self) -> bool {
        !self.reveal_secrets
            && self
                .placeholder_prompt
                .as_ref()
                .is_some_and(PlaceholderPrompt::is_current_secret)
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.items.is_empty() {
            self.selected = 0;
            return;
        }
        let len = self.items.len() as isize;
        let next = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.selected = next;
        let visible = self.visible_rows.max(1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + visible {
            self.scroll = self.selected + 1 - visible;
        }
    }

    pub fn selected_item(&self) -> Option<&PaletteItem> {
        self.items.get(self.selected)
    }

    pub fn rebuild(
        &mut self,
        snapshot: &BrokerSnapshot,
        pane_target: Option<&TargetInfo>,
        is_recording: bool,
        highlight_on: bool,
        default_lport: u16,
    ) {
        let mut all = Vec::new();

        // If drilled into a specific playbook, show its individual commands with auto-fill!
        // Respect `self.reveal_secrets` so plaintext credentials never leak into title/preview when masked.
        if let Some(pb_rel) = self.active_playbook.clone() {
            if let Some(pb) = snapshot.playbooks.iter().find(|p| p.rel == pb_rel) {
                let shown_vars = build_auto_vars(
                    snapshot,
                    pane_target,
                    None,
                    default_lport,
                    self.reveal_secrets,
                );
                // Always keep masked auto-vars independent of `self.reveal_secrets` so toggling
                // `Tab` inside `PlaceholderPrompt` never leaks an auto-filled secret in masked mode.
                let masked_vars =
                    build_auto_vars(snapshot, pane_target, None, default_lport, false);
                let real_vars = build_auto_vars(snapshot, pane_target, None, default_lport, true);
                let filter = self.query.trim().to_ascii_lowercase();
                for cmd in &pb.commands {
                    let (shown_cmd, _) = fill_placeholders(&cmd.command, &shown_vars);
                    let (real_cmd, rem) = fill_placeholders(&cmd.command, &real_vars);
                    let search_hay = format!("{} {}", cmd.section, shown_cmd);
                    if let Some(score) = fuzzy_score(&search_hay, &filter) {
                        let subtitle = if rem.is_empty() {
                            if cmd.section.is_empty() {
                                "ready to insert (Tab toggles secret preview)".to_string()
                            } else {
                                format!("{} · ready", cmd.section)
                            }
                        } else {
                            format!("{} · fill {}", cmd.section, rem.join(", "))
                        };
                        all.push(PaletteItem {
                            badge: "[cmd]".into(),
                            badge_kind: BadgeKind::Playbook,
                            title: shown_cmd.clone(),
                            subtitle,
                            preview: shown_cmd,
                            action: PaletteAction::InsertPlaybookCommand {
                                raw_template: cmd.command.clone(),
                                real_vars: real_vars.clone(),
                                display_vars: masked_vars.clone(),
                                pending: rem,
                                real_ready: real_cmd,
                            },
                            score,
                        });
                    }
                }
                all.sort_by_key(|a| std::cmp::Reverse(a.score));
                self.items = all;
                self.clamp_selection();
                return;
            }
        }

        let (cat, needle) = parse_category(&self.query);
        let needle_lower = needle.to_ascii_lowercase();

        // 1. Targets (`@`)
        if matches!(cat, PaletteCategory::All | PaletteCategory::Targets) {
            for t in &snapshot.targets {
                let addr = t.primary_address().unwrap_or("");
                let hay = format!("{} {} {}", t.name, t.ips.join(" "), t.hostnames.join(" "));
                if let Some(score) = fuzzy_score(&hay, &needle_lower) {
                    // Primary action: tag current pane with this target
                    all.push(PaletteItem {
                        badge: "[tgt]".into(),
                        badge_kind: BadgeKind::Target,
                        title: format!("Tag pane -> {} ({})", t.name, addr),
                        subtitle: format!("scope: {} · hosts: {}", t.scope, t.hostnames.join(", ")),
                        preview: format!(
                            "Sets pane target badge & recording folder to targets/{}/recordings/",
                            t.name
                        ),
                        action: PaletteAction::TagPaneTarget(Some(t.name.clone())),
                        score: score + 18,
                    });
                    if let Some(ip) = t.ips.first() {
                        all.push(PaletteItem {
                            badge: "[ip]".into(),
                            badge_kind: BadgeKind::Target,
                            title: format!("Insert IP {} ({})", ip, t.name),
                            subtitle: "insert into active terminal".into(),
                            preview: ip.clone(),
                            action: PaletteAction::InsertText(ip.clone()),
                            score: score + 15,
                        });
                    }
                    if let Some(host) = t.hostnames.first() {
                        all.push(PaletteItem {
                            badge: "[host]".into(),
                            badge_kind: BadgeKind::Target,
                            title: format!("Insert hostname {} ({})", host, t.name),
                            subtitle: "insert into active terminal".into(),
                            preview: host.clone(),
                            action: PaletteAction::InsertText(host.clone()),
                            score: score + 12,
                        });
                    }
                    if let Some(box_info) = &snapshot.active_box {
                        let dir = format!("{}/targets/{}", box_info.folder_posix, t.name);
                        all.push(PaletteItem {
                            badge: "[cd]".into(),
                            badge_kind: BadgeKind::Target,
                            title: format!("cd -> targets/{} & tag pane", t.name),
                            subtitle: dir.clone(),
                            preview: format!("cd {}", shell_single_quote(&dir)),
                            action: PaletteAction::CdToTarget {
                                target: t.name.clone(),
                                folder_posix: dir,
                            },
                            score: score + 10,
                        });
                    }
                }
            }
            if pane_target.is_some() {
                if let Some(score) = fuzzy_score("untag clear target", &needle_lower) {
                    all.push(PaletteItem {
                        badge: "[tgt]".into(),
                        badge_kind: BadgeKind::Target,
                        title: "Clear pane target tag".into(),
                        subtitle: "revert pane to active box default target".into(),
                        preview: "Clears per-pane target override".into(),
                        action: PaletteAction::TagPaneTarget(None),
                        score,
                    });
                }
            }
        }

        // 2. Credentials (`#`) — masked by default!
        if matches!(cat, PaletteCategory::All | PaletteCategory::Creds) {
            let target_addr = pane_target
                .or_else(|| snapshot.current_target())
                .and_then(|t| t.primary_address())
                .unwrap_or("<TargetIP>");
            for c in &snapshot.creds {
                let hay = format!(
                    "{} {} {} {} {}",
                    c.username, c.domain, c.kind, c.found_on, c.note
                );
                if let Some(score) = fuzzy_score(&hay, &needle_lower) {
                    let secret_preview = if self.reveal_secrets {
                        c.secret.clone()
                    } else {
                        "•••••••• (Tab to reveal)".to_string()
                    };
                    all.push(PaletteItem {
                        badge: "[cred]".into(),
                        badge_kind: BadgeKind::Cred,
                        title: format!("Insert secret · {}", c.masked_label()),
                        subtitle: format!("found on {} · {}", c.found_on, c.note),
                        preview: secret_preview.clone(),
                        action: PaletteAction::InsertText(c.secret.clone()),
                        score: score + 16,
                    });
                    all.push(PaletteItem {
                        badge: "[nxc]".into(),
                        badge_kind: BadgeKind::Cred,
                        title: format!("Insert NetExec flags · {}", c.masked_label()),
                        subtitle: "nxc -u / -p or -H".into(),
                        preview: if self.reveal_secrets {
                            c.netexec_flags()
                        } else {
                            format!(
                                "-u '{}' {} ••••••••",
                                c.username,
                                if c.is_hash() { "-H" } else { "-p" }
                            )
                        },
                        action: PaletteAction::InsertText(c.netexec_flags()),
                        score: score + 14,
                    });
                    all.push(PaletteItem {
                        badge: "[imp]".into(),
                        badge_kind: BadgeKind::Cred,
                        title: format!("Insert Impacket spec · {}", c.masked_label()),
                        subtitle: format!("target {target_addr}"),
                        preview: if self.reveal_secrets {
                            c.impacket_spec(target_addr)
                        } else {
                            format!(
                                "{}{}:••••••••@{}",
                                if c.domain.is_empty() {
                                    String::new()
                                } else {
                                    format!("{}/", c.domain)
                                },
                                c.username,
                                target_addr
                            )
                        },
                        action: PaletteAction::InsertText(c.impacket_spec(target_addr)),
                        score: score + 11,
                    });
                    all.push(PaletteItem {
                        badge: "[user]".into(),
                        badge_kind: BadgeKind::Cred,
                        title: format!("Insert username · {}", c.username),
                        subtitle: c.masked_label(),
                        preview: c.username.clone(),
                        action: PaletteAction::InsertText(c.username.clone()),
                        score: score + 8,
                    });
                }
            }
        }

        // 3. Playbooks (`?`)
        if matches!(cat, PaletteCategory::All | PaletteCategory::Playbooks) {
            for pb in snapshot.playbooks.iter() {
                let hay = format!("{} {} {}", pb.rel, pb.title, pb.name);
                if let Some(score) = fuzzy_score(&hay, &needle_lower) {
                    all.push(PaletteItem {
                        badge: "[pb]".into(),
                        badge_kind: BadgeKind::Playbook,
                        title: format!("{} · {}", pb.rel, pb.title),
                        subtitle: format!(
                            "{} {} · Enter to browse & auto-fill",
                            pb.commands.len(),
                            if pb.commands.len() == 1 {
                                "command"
                            } else {
                                "commands"
                            }
                        ),
                        preview: pb
                            .commands
                            .first()
                            .map(|c| c.command.clone())
                            .unwrap_or_else(|| pb.body_lines.first().cloned().unwrap_or_default()),
                        action: PaletteAction::OpenPlaybook(pb.rel.clone()),
                        score: score + 12,
                    });
                }
            }
        }

        // 4. Serve URLs (`/`)
        if matches!(cat, PaletteCategory::All | PaletteCategory::Serve) {
            if let Some(srv) = &snapshot.serve {
                let prefer_windows = snapshot
                    .active_box
                    .as_ref()
                    .map(|b| b.os.to_ascii_lowercase().starts_with("win"))
                    .unwrap_or(false);
                for f in &srv.offered {
                    let hay = format!("serve {} {}", f.url_path, f.filename);
                    if let Some(score) = fuzzy_score(&hay, &needle_lower) {
                        let primary_cmd = if prefer_windows {
                            f.windows_cmd.clone()
                        } else {
                            f.linux_cmd.clone()
                        };
                        let alt_cmd = if prefer_windows {
                            f.linux_cmd.clone()
                        } else {
                            f.windows_cmd.clone()
                        };
                        let primary_preview = if self.reveal_secrets {
                            primary_cmd.clone()
                        } else {
                            mask_serve_secret(&primary_cmd, &srv.secret)
                        };
                        let alt_preview = if self.reveal_secrets {
                            alt_cmd.clone()
                        } else {
                            mask_serve_secret(&alt_cmd, &srv.secret)
                        };
                        all.push(PaletteItem {
                            badge: "[srv]".into(),
                            badge_kind: BadgeKind::Serve,
                            title: format!(
                                "Download {} ({})",
                                f.url_path,
                                if prefer_windows { "PowerShell" } else { "wget" }
                            ),
                            subtitle: srv.base_url.clone(),
                            preview: primary_preview,
                            action: PaletteAction::InsertText(primary_cmd),
                            score: score + 15,
                        });
                        all.push(PaletteItem {
                            badge: "[srv]".into(),
                            badge_kind: BadgeKind::Serve,
                            title: format!(
                                "Download {} ({})",
                                f.url_path,
                                if prefer_windows { "wget" } else { "PowerShell" }
                            ),
                            subtitle: srv.base_url.clone(),
                            preview: alt_preview,
                            action: PaletteAction::InsertText(alt_cmd),
                            score: score + 10,
                        });
                    }
                }
                let upload_cmd = format!("curl -T <file> {}", srv.upload_url_template);
                let ps_upload_cmd = windows_upload_line(&srv.upload_url_template);
                let upload_url_shown = if self.reveal_secrets {
                    srv.upload_url_template.clone()
                } else {
                    mask_serve_secret(&srv.upload_url_template, &srv.secret)
                };
                let upload_preview = format!("curl -T <file> {upload_url_shown}");
                let ps_upload_preview = windows_upload_line(&upload_url_shown);
                if let Some(score) =
                    fuzzy_score("serve upload loot curl put powershell", &needle_lower)
                {
                    all.push(PaletteItem {
                        badge: "[put]".into(),
                        badge_kind: BadgeKind::Serve,
                        title: "Insert loot upload command (curl HTTP PUT -> loot/)".into(),
                        subtitle: upload_url_shown.clone(),
                        preview: upload_preview,
                        action: PaletteAction::InsertText(upload_cmd),
                        score: score + if prefer_windows { 8 } else { 10 },
                    });
                    all.push(PaletteItem {
                        badge: "[put]".into(),
                        badge_kind: BadgeKind::Serve,
                        title: "Insert loot upload command (PowerShell HTTP PUT -> loot/)".into(),
                        subtitle: upload_url_shown,
                        preview: ps_upload_preview,
                        action: PaletteAction::InsertText(ps_upload_cmd),
                        score: score + if prefer_windows { 10 } else { 8 },
                    });
                }
            }
        }

        // 5. Built-in Terminal & Broker Actions (`>`)
        if matches!(cat, PaletteCategory::All | PaletteCategory::Actions) {
            let rec_label = if is_recording {
                "Stop pane recording & render .txt (Ctrl+Shift+R)"
            } else {
                "Start asciicast v3 recording for pane target (Ctrl+Shift+R)"
            };
            let hl_label = if highlight_on {
                "Disable pentest semantic highlighting (Ctrl+Shift+H)"
            } else {
                "Enable pentest semantic highlighting (Ctrl+Shift+H)"
            };

            let builtins: Vec<(&str, &str, &str, PaletteAction)> = vec![
                (
                    "[rec]",
                    rec_label,
                    "Writes pwn-broker-compatible .cast + .txt",
                    PaletteAction::ToggleRecording,
                ),
                (
                    "[hl]",
                    hl_label,
                    "IPs, MACs, target IPs, VPN IP, hashes, CVEs, keywords",
                    PaletteAction::ToggleHighlight,
                ),
                (
                    "[ui]",
                    "Cycle Cyclorama theme (Dawn / Steel / Day) (Ctrl+Shift+L)",
                    "LX 263 Dark default · LX 512 Alabaster Day opt-in",
                    PaletteAction::CycleTheme,
                ),
                (
                    "[pane]",
                    "Split pane horizontally (Ctrl+Shift+D)",
                    "Side-by-side split",
                    PaletteAction::SplitHorizontal,
                ),
                (
                    "[pane]",
                    "Split pane vertically (Ctrl+Shift+E)",
                    "Stacked top/bottom split",
                    PaletteAction::SplitVertical,
                ),
                (
                    "[pane]",
                    "Toggle pane zoom (Ctrl+Shift+Z)",
                    "Maximize active split temporarily",
                    PaletteAction::ToggleZoom,
                ),
                (
                    "[tab]",
                    "New tab (default backend) (Ctrl+Shift+T)",
                    "Opens a fresh Kali / local shell tab",
                    PaletteAction::NewTabDefault,
                ),
                (
                    "[tab]",
                    "New local host shell tab",
                    "Opens local PowerShell / host $SHELL",
                    PaletteAction::NewTabLocal,
                ),
                (
                    "[pwn]",
                    "Open pwn-broker prompt in split pane",
                    "Runs pwn-broker resume/status in a new split",
                    PaletteAction::OpenBrokerPrompt,
                ),
                (
                    "[note]",
                    "Open active box notes.md in vim split pane",
                    "Uses pwn-broker's vimrc when available",
                    PaletteAction::OpenNotesPane,
                ),
                (
                    "[sync]",
                    "Refresh pwn-broker state now",
                    "Re-reads box.toml, targets, creds, VPN, serve, scans",
                    PaletteAction::RefreshBroker,
                ),
            ];

            for (badge, title, sub, action) in builtins {
                if let Some(score) = fuzzy_score(&format!("{badge} {title} {sub}"), &needle_lower) {
                    all.push(PaletteItem {
                        badge: badge.into(),
                        badge_kind: BadgeKind::Action,
                        title: title.into(),
                        subtitle: sub.into(),
                        preview: sub.into(),
                        action,
                        score: score + 5,
                    });
                }
            }
        }

        all.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
        self.items = all;
        self.clamp_selection();
    }

    fn clamp_selection(&mut self) {
        let visible = self.visible_rows.max(1);
        if self.items.is_empty() {
            self.selected = 0;
            self.scroll = 0;
        } else if self.selected >= self.items.len() {
            self.selected = self.items.len() - 1;
            self.scroll = self.selected.saturating_sub(visible - 1);
        }
    }
}

fn parse_category(query: &str) -> (PaletteCategory, &str) {
    let q = query.trim_start();
    if let Some(rest) = q.strip_prefix('@') {
        (PaletteCategory::Targets, rest.trim())
    } else if let Some(rest) = q.strip_prefix('#') {
        (PaletteCategory::Creds, rest.trim())
    } else if let Some(rest) = q.strip_prefix('?') {
        (PaletteCategory::Playbooks, rest.trim())
    } else if let Some(rest) = q.strip_prefix('/') {
        (PaletteCategory::Serve, rest.trim())
    } else if let Some(rest) = q.strip_prefix('>') {
        (PaletteCategory::Actions, rest.trim())
    } else {
        (PaletteCategory::All, q)
    }
}

/// Simple subsequence + substring fuzzy scorer. Returns `None` if `needle` doesn't match.
pub fn fuzzy_score(haystack: &str, needle_lower: &str) -> Option<i32> {
    if needle_lower.is_empty() {
        return Some(10);
    }
    let hay_lower = haystack.to_ascii_lowercase();
    if let Some(pos) = hay_lower.find(needle_lower) {
        let bonus = if pos == 0 { 80 } else { 45 };
        return Some(bonus + 30 - (pos as i32).min(25));
    }
    let mut score = 0i32;
    let mut hay_chars = hay_lower.chars().enumerate();
    let mut prev_idx: Option<usize> = None;
    for nc in needle_lower.chars() {
        if nc.is_whitespace() {
            continue;
        }
        let mut found = None;
        for (idx, hc) in hay_chars.by_ref() {
            if hc == nc {
                found = Some(idx);
                break;
            }
        }
        let idx = found?;
        score += 5;
        if prev_idx.is_some_and(|p| p + 1 == idx) {
            score += 6;
        }
        prev_idx = Some(idx);
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_matcher_ranks_prefix_above_subsequence() {
        let s1 = fuzzy_score("02-enum/smb SMB Shares", "smb").unwrap();
        let s2 = fuzzy_score("system_backup_mode", "smb").unwrap();
        assert!(s1 > s2);
        assert!(fuzzy_score("kerberos", "xyz").is_none());
    }
}
