//! Built-in and user-defined pentest semantic highlight rules.

use std::net::Ipv6Addr;
use std::str::FromStr;

use regex::Regex;

use crate::broker::model::BrokerSnapshot;
use crate::config::{CustomHighlightRule, HighlightConfig};
use crate::theme::{Palette, Rgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    BoxTarget,
    VpnIp,
    Custom,
    Flag,
    SecretHash,
    Cve,
    Win,
    Fault,
    Warn,
    Url,
    MacAddress,
    IpAddress,
    PortProto,
    LootArtifact,
}

/// Non-consuming boundary validator applied in Rust so adjacent space/comma-separated
/// matches (e.g. `10.0.0.1 10.0.0.2`) never consume the separator and skip the second token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundaryCheck {
    None,
    /// Must not be preceded or followed by `[A-Za-z0-9_.-]`.
    HostToken,
    /// Must not be preceded or followed by `[0-9.]` (IPv4 / CIDR).
    IpV4Token,
    /// Must not be preceded or followed by `[0-9A-Fa-f:]` and must parse as `Ipv6Addr`.
    IpV6Validated,
    /// Strip unbalanced trailing punctuation (`,`, `.`, `;`, `)`, `]`) from URLs while preserving `[ipv6]`.
    UrlTrim,
}

#[derive(Debug, Clone, Copy)]
pub struct ResolvedStyle {
    pub fg: Rgb,
    pub bg: Option<Rgb>,
    pub bold: bool,
    pub underline: bool,
    /// When true, applies even over explicit ANSI foreground colors.
    pub override_ansi_fg: bool,
    /// When true, Ctrl+Click copies the matched token text.
    pub copyable: bool,
}

pub struct CompiledRule {
    pub name: String,
    pub kind: RuleKind,
    pub priority: u8,
    pub regex: Regex,
    pub boundary: BoundaryCheck,
    pub custom_fg: Option<Rgb>,
    pub custom_bg: Option<Rgb>,
    pub bold: bool,
    pub underline: bool,
}

impl CompiledRule {
    pub fn resolve_style(&self, palette: &Palette) -> ResolvedStyle {
        match self.kind {
            RuleKind::BoxTarget => ResolvedStyle {
                fg: palette.beacon_ink,
                bg: Some(palette.hl_target_bg),
                bold: true,
                underline: false,
                override_ansi_fg: true,
                copyable: true,
            },
            RuleKind::VpnIp => ResolvedStyle {
                fg: palette.steel_ink,
                bg: Some(palette.hl_vpn_bg),
                bold: true,
                underline: false,
                override_ansi_fg: true,
                copyable: true,
            },
            RuleKind::Custom => ResolvedStyle {
                fg: self.custom_fg.unwrap_or(palette.beacon_ink),
                bg: self.custom_bg,
                bold: self.bold,
                underline: self.underline,
                override_ansi_fg: true,
                copyable: true,
            },
            RuleKind::Flag => ResolvedStyle {
                fg: palette.beacon_ink,
                bg: Some(palette.hl_target_bg),
                bold: true,
                underline: false,
                override_ansi_fg: true,
                copyable: true,
            },
            RuleKind::SecretHash => ResolvedStyle {
                fg: palette.magenta_ink,
                bg: Some(palette.hl_hash_bg),
                bold: false,
                underline: false,
                override_ansi_fg: true,
                copyable: true,
            },
            RuleKind::Cve => ResolvedStyle {
                fg: palette.warn_ink,
                bg: Some(palette.hl_warn_bg),
                bold: true,
                underline: false,
                override_ansi_fg: true,
                copyable: true,
            },
            RuleKind::Win => ResolvedStyle {
                fg: palette.ok_ink,
                bg: Some(palette.hl_ok_bg),
                bold: true,
                underline: false,
                override_ansi_fg: true,
                copyable: false,
            },
            RuleKind::Fault => ResolvedStyle {
                fg: palette.fault_ink,
                bg: Some(palette.hl_fault_bg),
                bold: true,
                underline: false,
                override_ansi_fg: true,
                copyable: false,
            },
            RuleKind::Warn => ResolvedStyle {
                fg: palette.warn_ink,
                bg: Some(palette.hl_warn_bg),
                bold: true,
                underline: false,
                override_ansi_fg: false,
                copyable: false,
            },
            RuleKind::Url => ResolvedStyle {
                fg: palette.steel_ink,
                bg: None,
                bold: false,
                underline: true,
                override_ansi_fg: false,
                copyable: true,
            },
            RuleKind::MacAddress => ResolvedStyle {
                fg: palette.cyan_ink,
                bg: None,
                bold: false,
                underline: false,
                override_ansi_fg: false,
                copyable: true,
            },
            RuleKind::IpAddress => ResolvedStyle {
                fg: palette.steel_ink,
                bg: None,
                bold: false,
                underline: false,
                override_ansi_fg: false,
                copyable: true,
            },
            RuleKind::PortProto => ResolvedStyle {
                fg: palette.cyan_ink,
                bg: None,
                bold: true,
                underline: false,
                override_ansi_fg: false,
                copyable: true,
            },
            RuleKind::LootArtifact => ResolvedStyle {
                fg: palette.warn_ink,
                bg: None,
                bold: false,
                underline: false,
                override_ansi_fg: false,
                copyable: true,
            },
        }
    }

    /// Validate and optionally trim `(start_byte, end_byte)` for non-consuming boundary checks.
    pub fn validate_match(&self, text: &str, start: usize, end: usize) -> Option<(usize, usize)> {
        let prev = text[..start].chars().next_back();
        let next = text[end..].chars().next();
        match self.boundary {
            BoundaryCheck::None => Some((start, end)),
            BoundaryCheck::HostToken => {
                let is_host = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
                if prev.is_some_and(is_host) || next.is_some_and(is_host) {
                    None
                } else {
                    Some((start, end))
                }
            }
            BoundaryCheck::IpV4Token => {
                let is_ip_ch = |c: char| c.is_ascii_digit() || c == '.';
                if prev.is_some_and(is_ip_ch) || next.is_some_and(is_ip_ch) {
                    None
                } else {
                    Some((start, end))
                }
            }
            BoundaryCheck::IpV6Validated => {
                let is_v6_ch = |c: char| c.is_ascii_hexdigit() || c == ':';
                if prev.is_some_and(is_v6_ch) || next.is_some_and(is_v6_ch) {
                    return None;
                }
                let raw = &text[start..end];
                // Strip optional CIDR prefix `/64` before validating IPv6 address.
                let addr_part = match raw.split_once('/') {
                    Some((addr, prefix)) => {
                        let p: u8 = prefix.parse().ok()?;
                        if p > 128 {
                            return None;
                        }
                        addr
                    }
                    None => raw,
                };
                // Avoid matching bare `::` without any digits/address meaning.
                if addr_part == "::" {
                    return None;
                }
                Ipv6Addr::from_str(addr_part).ok()?;
                Some((start, end))
            }
            BoundaryCheck::UrlTrim => {
                let mut e = end;
                while e > start {
                    let slice = &text[start..e];
                    let Some(last) = slice.chars().next_back() else {
                        break;
                    };
                    let strip = match last {
                        '.' | ',' | ';' => true,
                        ')' => {
                            let open = slice.chars().filter(|&c| c == '(').count();
                            let close = slice.chars().filter(|&c| c == ')').count();
                            close > open
                        }
                        ']' => {
                            let open = slice.chars().filter(|&c| c == '[').count();
                            let close = slice.chars().filter(|&c| c == ']').count();
                            close > open
                        }
                        _ => false,
                    };
                    if strip {
                        e -= last.len_utf8();
                    } else {
                        break;
                    }
                }
                if e > start {
                    Some((start, e))
                } else {
                    None
                }
            }
        }
    }
}

/// Build the full priority-ordered rule set incorporating live `pwn-broker` targets & VPN IP.
pub fn compile_rules(
    cfg: &HighlightConfig,
    snapshot: Option<&BrokerSnapshot>,
) -> Vec<CompiledRule> {
    let mut rules = Vec::new();

    if let Some(snap) = snapshot {
        // 1. Active box target IPs & hostnames (highest priority -> Beacon Orange pill).
        if cfg.highlight_box_targets {
            let mut needles: Vec<String> = snap.all_target_ips();
            needles.extend(snap.all_target_hostnames());
            needles.retain(|s| s.len() >= 3);
            needles.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
            needles.dedup();
            if !needles.is_empty() {
                let escaped: Vec<String> = needles.iter().map(|n| regex::escape(n)).collect();
                let pat = format!(r"(?i)(?:{})", escaped.join("|"));
                if let Ok(re) = Regex::new(&pat) {
                    rules.push(CompiledRule {
                        name: "box-target".into(),
                        kind: RuleKind::BoxTarget,
                        priority: 100,
                        regex: re,
                        boundary: BoundaryCheck::HostToken,
                        custom_fg: None,
                        custom_bg: None,
                        bold: true,
                        underline: false,
                    });
                }
            }
        }

        // 2. Active VPN tunnel IP (`tun0` / `wg0` -> Glacial Steel pill).
        if cfg.highlight_vpn_ip {
            if let Some(vpn_ip) = &snap.vpn.address {
                if !vpn_ip.is_empty() {
                    if let Ok(re) = Regex::new(&regex::escape(vpn_ip)) {
                        rules.push(CompiledRule {
                            name: "vpn-ip".into(),
                            kind: RuleKind::VpnIp,
                            priority: 95,
                            regex: re,
                            boundary: BoundaryCheck::IpV4Token,
                            custom_fg: None,
                            custom_bg: None,
                            bold: true,
                            underline: false,
                        });
                    }
                }
            }
        }
    }

    // 3. User-defined custom regex rules from `config.toml`.
    for custom in &cfg.custom_rules {
        if let Some(compiled) = compile_custom(custom) {
            rules.push(compiled);
        }
    }

    // 4. Flags, Kerberos tickets, NTLM hashes, private keys, CVEs.
    if cfg.highlight_secrets_and_cves {
        push_rule(
            &mut rules,
            "ctf-flag",
            RuleKind::Flag,
            88,
            r"\b(?:HTB|THM|CTF|FLAG)\{[^}\s]{4,96}\}",
            BoundaryCheck::None,
        );
        push_rule(
            &mut rules,
            "kerberos-hash",
            RuleKind::SecretHash,
            86,
            r#"\$krb5(?:tgs|asrep|pa)\$[^\s'"<>]+"#,
            BoundaryCheck::None,
        );
        push_rule(
            &mut rules,
            "ntlm-pair",
            RuleKind::SecretHash,
            85,
            r"\b[0-9a-fA-F]{32}:[0-9a-fA-F]{32}\b",
            BoundaryCheck::None,
        );
        push_rule(
            &mut rules,
            "pem-private-key",
            RuleKind::Cve,
            84,
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----",
            BoundaryCheck::None,
        );
        push_rule(
            &mut rules,
            "cve-id",
            RuleKind::Cve,
            83,
            r"(?i)\bCVE-\d{4}-\d{4,7}\b",
            BoundaryCheck::None,
        );
    }

    // 5. High-signal pentest words (Win / PrivEsc / Vuln / Fault / Warn).
    if cfg.highlight_keywords {
        push_rule(
            &mut rules,
            "pentest-win",
            RuleKind::Win,
            80,
            r"(?:Pwn3d!|\[\+\]|\[ok\]|\buid=0\(root\)|\b(?:VULNERABLE|NT AUTHORITY\\SYSTEM|SeImpersonatePrivilege|SeDebugPrivilege|SeBackupPrivilege|SeRestorePrivilege|SeAssignPrimaryTokenPrivilege|SeTakeOwnershipPrivilege|ESC(?:1[0-5]|[1-9])|NOPASSWD|READ,WRITE|WRITABLE)\b)",
            BoundaryCheck::None,
        );
        push_rule(
            &mut rules,
            "pentest-fault",
            RuleKind::Fault,
            76,
            r"(?:\[-\]|\[x\]|\b(?:STATUS_LOGON_FAILURE|STATUS_ACCOUNT_LOCKED_OUT|STATUS_ACCESS_DENIED|STATUS_PASSWORD_EXPIRED|ACCESS_DENIED|PERMISSION DENIED|DENIED|LOCKED_OUT|REFUSED|FAILED|CRITICAL|FATAL)\b)",
            BoundaryCheck::None,
        );
        push_rule(
            &mut rules,
            "pentest-warn",
            RuleKind::Warn,
            72,
            r"(?:\[!\]|\b(?:WARNING|SMBv1|signing:False|ANONYMOUS|NULL SESSION|SUID|SGID|CLEARTEXT|PLAINTEXT)\b)",
            BoundaryCheck::None,
        );
    }

    // 6. URLs & protocol endpoints (higher priority than BoxTarget/VpnIp so target-IP URLs
    // like `http://10.10.10.161:5985/wsman` stay intact and Ctrl+Click-copyable as full URLs).
    if cfg.highlight_ports_and_urls {
        push_rule(
            &mut rules,
            "url",
            RuleKind::Url,
            101,
            r#"\b(?:https?|smb|ldaps?|rdp|winrm|ftp|ssh)://[^\s'"<>]+"#,
            BoundaryCheck::UrlTrim,
        );
    }

    // 7. MAC addresses (`aa:bb:cc:dd:ee:ff` / `aa-bb-cc-dd-ee-ff`).
    if cfg.highlight_macs {
        push_rule(
            &mut rules,
            "mac-addr",
            RuleKind::MacAddress,
            62,
            r"\b(?:[0-9a-fA-F]{2}[:-]){5}[0-9a-fA-F]{2}\b",
            BoundaryCheck::None,
        );
    }

    // 8. IPv4 / CIDR and RFC-validated IPv6 (including `::1`, `2001:db8::1`, `fe80::1/64`).
    if cfg.highlight_ips {
        push_rule(
            &mut rules,
            "ipv4-cidr",
            RuleKind::IpAddress,
            58,
            r"(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:\.(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}(?:/(?:3[0-2]|[12]?\d))?",
            BoundaryCheck::IpV4Token,
        );
        push_rule(
            &mut rules,
            "ipv6-addr",
            RuleKind::IpAddress,
            56,
            r"(?i)(?:[0-9a-f]{0,4}:){2,7}[0-9a-f]{0,4}(?:/\d{1,3})?",
            BoundaryCheck::IpV6Validated,
        );
    }

    // 9. Ports/protocols (`445/tcp`, `88/tcp`, `161/udp`).
    if cfg.highlight_ports_and_urls {
        push_rule(
            &mut rules,
            "port-proto",
            RuleKind::PortProto,
            52,
            r"\b\d{1,5}/(?:tcp|udp)\b",
            BoundaryCheck::None,
        );
    }

    // 10. Interesting credential / loot filenames.
    if cfg.highlight_keywords {
        push_rule(
            &mut rules,
            "loot-artifact",
            RuleKind::LootArtifact,
            46,
            r"(?i)\b(?:NTDS\.dit|id_rsa|id_ed25519|web\.config|unattend\.xml|ConsoleHost_history\.txt|[\w.-]+\.(?:kdbx|pfx|p12|kirbi|ccache|ovpn|pem|key))\b",
            BoundaryCheck::None,
        );
    }

    rules.sort_by_key(|r| std::cmp::Reverse(r.priority));
    rules
}

fn push_rule(
    rules: &mut Vec<CompiledRule>,
    name: &str,
    kind: RuleKind,
    priority: u8,
    pattern: &str,
    boundary: BoundaryCheck,
) {
    if let Ok(regex) = Regex::new(pattern) {
        rules.push(CompiledRule {
            name: name.to_string(),
            kind,
            priority,
            regex,
            boundary,
            custom_fg: None,
            custom_bg: None,
            bold: false,
            underline: false,
        });
    }
}

fn compile_custom(rule: &CustomHighlightRule) -> Option<CompiledRule> {
    let pat = if rule.case_insensitive {
        format!("(?i){}", rule.pattern)
    } else {
        rule.pattern.clone()
    };
    let regex = Regex::new(&pat).ok()?;
    let fg = Rgb::parse_hex(&rule.fg)?;
    let bg = rule.bg.as_deref().and_then(Rgb::parse_hex);
    Some(CompiledRule {
        name: rule.name.clone(),
        kind: RuleKind::Custom,
        priority: 90,
        regex,
        boundary: BoundaryCheck::None,
        custom_fg: Some(fg),
        custom_bg: bg,
        bold: rule.bold,
        underline: rule.underline,
    })
}
