//! Built-in and user-defined pentest semantic highlight rules.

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
}

/// Build the full priority-ordered rule set incorporating live `pwn-broker` targets & VPN IP.
pub fn compile_rules(cfg: &HighlightConfig, snapshot: Option<&BrokerSnapshot>) -> Vec<CompiledRule> {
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
                let pat = format!(r"(?i)(?:^|[^A-Za-z0-9_.-])({})(?:[^A-Za-z0-9_.-]|$)", escaped.join("|"));
                if let Ok(re) = Regex::new(&pat) {
                    rules.push(CompiledRule {
                        name: "box-target".into(),
                        kind: RuleKind::BoxTarget,
                        priority: 100,
                        regex: re,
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
                    let pat = format!(
                        r"(?:^|[^0-9.])({})(?:[^0-9.]|$)",
                        regex::escape(vpn_ip)
                    );
                    if let Ok(re) = Regex::new(&pat) {
                        rules.push(CompiledRule {
                            name: "vpn-ip".into(),
                            kind: RuleKind::VpnIp,
                            priority: 95,
                            regex: re,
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
        );
        push_rule(
            &mut rules,
            "kerberos-hash",
            RuleKind::SecretHash,
            86,
            r#"\$krb5(?:tgs|asrep|pa)\$[^\s'"<>]+"#,
        );
        push_rule(
            &mut rules,
            "ntlm-pair",
            RuleKind::SecretHash,
            85,
            r"\b[0-9a-fA-F]{32}:[0-9a-fA-F]{32}\b",
        );
        push_rule(
            &mut rules,
            "pem-private-key",
            RuleKind::Cve,
            84,
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----",
        );
        push_rule(
            &mut rules,
            "cve-id",
            RuleKind::Cve,
            83,
            r"(?i)\bCVE-\d{4}-\d{4,7}\b",
        );
    }

    // 5. High-signal pentest words (Win / PrivEsc / Vuln / Fault / Warn).
    if cfg.highlight_keywords {
        push_rule(
            &mut rules,
            "pentest-win",
            RuleKind::Win,
            80,
            r"(?:Pwn3d!|\[\+\]|\[ok\]|\b(?:VULNERABLE|NT AUTHORITY\\SYSTEM|SeImpersonatePrivilege|SeDebugPrivilege|SeBackupPrivilege|SeRestorePrivilege|SeAssignPrimaryTokenPrivilege|SeTakeOwnershipPrivilege|ESC(?:1[0-5]|[1-9])|uid=0\(root\)|NOPASSWD|READ,WRITE|WRITABLE)\b)",
        );
        push_rule(
            &mut rules,
            "pentest-fault",
            RuleKind::Fault,
            76,
            r"(?:\[-\]|\[x\]|\b(?:STATUS_LOGON_FAILURE|STATUS_ACCOUNT_LOCKED_OUT|STATUS_ACCESS_DENIED|STATUS_PASSWORD_EXPIRED|ACCESS_DENIED|PERMISSION DENIED|DENIED|LOCKED_OUT|REFUSED|FAILED|CRITICAL|FATAL)\b)",
        );
        push_rule(
            &mut rules,
            "pentest-warn",
            RuleKind::Warn,
            72,
            r"(?:\[!\]|\b(?:WARNING|SMBv1|signing:False|ANONYMOUS|NULL SESSION|SUID|SGID|CLEARTEXT|PLAINTEXT)\b)",
        );
    }

    // 6. URLs & protocol endpoints.
    if cfg.highlight_ports_and_urls {
        push_rule(
            &mut rules,
            "url",
            RuleKind::Url,
            66,
            r#"\b(?:https?|smb|ldaps?|rdp|winrm|ftp|ssh)://[^\s'"<>)\]]+"#,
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
        );
    }

    // 8. IPv4 / CIDR and IPv6 addresses.
    if cfg.highlight_ips {
        push_rule(
            &mut rules,
            "ipv4-cidr",
            RuleKind::IpAddress,
            58,
            r"(?:^|[^0-9.])((?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)(?:\.(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)){3}(?:/(?:3[0-2]|[12]?\d))?)(?:[^0-9.]|$)",
        );
        push_rule(
            &mut rules,
            "ipv6-addr",
            RuleKind::IpAddress,
            56,
            r"(?i)\b(?:fe80::[0-9a-f:]{1,35}|(?:[0-9a-f]{1,4}:){2,7}[0-9a-f]{1,4})\b",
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
) {
    if let Ok(regex) = Regex::new(pattern) {
        rules.push(CompiledRule {
            name: name.to_string(),
            kind,
            priority,
            regex,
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
        custom_fg: Some(fg),
        custom_bg: bg,
        bold: rule.bold,
        underline: rule.underline,
    })
}
