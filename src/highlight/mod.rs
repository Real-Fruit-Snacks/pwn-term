//! Live, non-destructive semantic highlight overlay engine for terminal rows.
//!
//! Scans only visible viewport rows and caches computed column spans per row content
//! hash so idle frames cost zero regex work, while leaving PTY output, clipboard text,
//! and `.cast` recordings completely untouched.

pub mod rules;

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::broker::model::BrokerSnapshot;
use crate::config::HighlightConfig;
use crate::highlight::rules::{compile_rules, CompiledRule, ResolvedStyle, RuleKind};
use crate::theme::Palette;

const MAX_CACHE_ENTRIES: usize = 512;

/// A non-overlapping highlighted column span on a single terminal row.
#[derive(Debug, Clone)]
pub struct HighlightSpan {
    pub col_start: usize,
    pub col_end: usize,
    pub kind: RuleKind,
    pub style: ResolvedStyle,
    pub matched_text: String,
}

pub struct SemanticHighlighter {
    config: HighlightConfig,
    broker_generation: u64,
    rules: Vec<CompiledRule>,
    /// Cache keyed by `(row_text_hash, theme_discriminant)`.
    cache: HashMap<(u64, u8), Vec<HighlightSpan>>,
}

impl SemanticHighlighter {
    pub fn new(config: HighlightConfig, snapshot: Option<&BrokerSnapshot>) -> Self {
        let broker_generation = snapshot.map(|s| s.generation).unwrap_or(0);
        let rules = compile_rules(&config, snapshot);
        Self {
            config,
            broker_generation,
            rules,
            cache: HashMap::new(),
        }
    }

    pub fn enabled(&self) -> bool {
        self.config.enabled
    }

    pub fn pause_in_alt_screen(&self) -> bool {
        self.config.pause_in_alt_screen
    }

    pub fn toggle(&mut self) -> bool {
        self.config.enabled = !self.config.enabled;
        self.cache.clear();
        self.config.enabled
    }

    /// Rebuild dynamic box-target / VPN rules whenever the broker snapshot updates.
    pub fn sync_broker(&mut self, snapshot: &BrokerSnapshot) {
        if snapshot.generation == self.broker_generation {
            return;
        }
        self.broker_generation = snapshot.generation;
        self.rules = compile_rules(&self.config, Some(snapshot));
        self.cache.clear();
    }

    /// Compute (or return cached) non-overlapping highlight spans for a single terminal row.
    ///
    /// `row_text` is the row's text concatenated across cells; `byte_to_col` maps each char's
    /// starting byte offset in `row_text` to its terminal grid column index.
    pub fn scan_row(
        &mut self,
        row_text: &str,
        col_by_byte: &[(usize, usize)],
        palette: &Palette,
    ) -> Vec<HighlightSpan> {
        if !self.config.enabled || row_text.trim().is_empty() {
            return Vec::new();
        }
        let mut hasher = DefaultHasher::new();
        row_text.hash(&mut hasher);
        col_by_byte.hash(&mut hasher);
        let key = (hasher.finish(), palette.kind as u8);
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }

        let spans = self.compute_spans(row_text, col_by_byte, palette);
        if self.cache.len() >= MAX_CACHE_ENTRIES {
            self.cache.clear();
        }
        self.cache.insert(key, spans.clone());
        spans
    }

    fn compute_spans(
        &self,
        row_text: &str,
        col_by_byte: &[(usize, usize)],
        palette: &Palette,
    ) -> Vec<HighlightSpan> {
        let mut accepted: Vec<HighlightSpan> = Vec::new();
        // `self.rules` is already sorted descending by priority.
        for rule in &self.rules {
            let style = rule.resolve_style(palette);
            for m in rule.regex.find_iter(row_text) {
                let Some((start, end)) = rule.validate_match(row_text, m.start(), m.end()) else {
                    continue;
                };
                let Some(col_start) = byte_to_col(col_by_byte, start) else {
                    continue;
                };
                let Some(col_end) = byte_end_to_col(row_text, col_by_byte, end) else {
                    continue;
                };
                if col_end <= col_start {
                    continue;
                }
                if accepted
                    .iter()
                    .any(|s| col_start < s.col_end && col_end > s.col_start)
                {
                    continue;
                }
                accepted.push(HighlightSpan {
                    col_start,
                    col_end,
                    kind: rule.kind,
                    style,
                    matched_text: row_text[start..end].to_string(),
                });
            }
        }
        accepted.sort_by_key(|s| s.col_start);
        accepted
    }

    /// Look up a copyable highlighted span (IP, MAC, URL, hash, target hostname) at `col`.
    pub fn copyable_span_at(spans: &[HighlightSpan], col: usize) -> Option<&HighlightSpan> {
        spans
            .iter()
            .find(|s| s.style.copyable && col >= s.col_start && col < s.col_end)
    }

    /// Look up a copyable highlighted token text at `col`.
    pub fn copyable_token_at(spans: &[HighlightSpan], col: usize) -> Option<&str> {
        Self::copyable_span_at(spans, col).map(|s| s.matched_text.as_str())
    }
}

fn byte_to_col(map: &[(usize, usize)], byte_idx: usize) -> Option<usize> {
    match map.binary_search_by_key(&byte_idx, |&(b, _)| b) {
        Ok(i) => Some(map[i].1),
        Err(i) => map.get(i.saturating_sub(1)).map(|&(_, c)| c),
    }
}

fn byte_end_to_col(row_text: &str, map: &[(usize, usize)], byte_end: usize) -> Option<usize> {
    if map.is_empty() {
        return None;
    }
    match map.binary_search_by_key(&byte_end, |&(b, _)| b) {
        Ok(i) => Some(map[i].1),
        Err(i) => {
            if i == 0 {
                Some(map[0].1)
            } else if i < map.len() {
                Some(map[i].1)
            } else {
                let (last_b, last_c) = map[i - 1];
                let width = row_text
                    .get(last_b..)
                    .and_then(|s| s.chars().next())
                    .map(|c| if is_wide_char(c) { 2 } else { 1 })
                    .unwrap_or(1);
                Some(last_c + width)
            }
        }
    }
}

fn is_wide_char(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE19
            | 0xFE30..=0xFE6F
            | 0xFF01..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
    )
}

/// Helper to build `(row_text, col_by_byte)` from an ASCII/UTF-8 test string.
#[cfg(test)]
pub fn row_from_str(s: &str) -> (String, Vec<(usize, usize)>) {
    let mut map = Vec::new();
    for (col, (byte_idx, _)) in s.char_indices().enumerate() {
        map.push((byte_idx, col));
    }
    (s.to_string(), map)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::model::{BoxInfo, TargetInfo, VpnStatus};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn sample_snapshot() -> BrokerSnapshot {
        BrokerSnapshot {
            generation: 42,
            broker_available: true,
            active_box: Some(BoxInfo {
                id: "box-1".into(),
                name: "forest".into(),
                platform: "htb".into(),
                os: "windows".into(),
                difficulty: "easy".into(),
                status: "active".into(),
                started: None,
                finished: None,
                last_target: Some("dc01".into()),
                flags: BTreeMap::new(),
                tools: Vec::new(),
                hosts: Vec::new(),
                folder_host: PathBuf::new(),
                folder_posix: "/home/kali/pwn-broker/active/forest".into(),
            }),
            targets: vec![TargetInfo {
                box_id: "box-1".into(),
                box_name: "forest".into(),
                name: "dc01".into(),
                ips: vec!["10.10.10.161".into()],
                hostnames: vec!["forest.htb.local".into()],
                scope: "external".into(),
            }],
            vpn: VpnStatus {
                running: true,
                interface: Some("tun0".into()),
                address: Some("10.10.14.23".into()),
                file: None,
                box_name: None,
            },
            ..BrokerSnapshot::default()
        }
    }

    #[test]
    fn highlights_target_ip_vpn_ip_mac_port_hash_and_win_words() {
        let snap = sample_snapshot();
        let palette = Palette::cyclorama_dawn();
        let mut hl = SemanticHighlighter::new(HighlightConfig::default(), Some(&snap));

        let line = "[+] 10.10.10.161 445/tcp MAC aa:bb:cc:dd:ee:ff from 10.10.14.23 (Pwn3d!) CVE-2024-3094";
        let (text, map) = row_from_str(line);
        let spans = hl.scan_row(&text, &map, &palette);

        let kinds: Vec<(RuleKind, &str)> = spans
            .iter()
            .map(|s| (s.kind, s.matched_text.as_str()))
            .collect();
        assert!(kinds.contains(&(RuleKind::Win, "[+]")));
        assert!(kinds.contains(&(RuleKind::BoxTarget, "10.10.10.161")));
        assert!(kinds.contains(&(RuleKind::PortProto, "445/tcp")));
        assert!(kinds.contains(&(RuleKind::MacAddress, "aa:bb:cc:dd:ee:ff")));
        assert!(kinds.contains(&(RuleKind::VpnIp, "10.10.14.23")));
        assert!(kinds.contains(&(RuleKind::Win, "Pwn3d!")));
        assert!(kinds.contains(&(RuleKind::Cve, "CVE-2024-3094")));

        // Ctrl+Click lookup on target IP column works
        let ip_span = spans
            .iter()
            .find(|s| s.kind == RuleKind::BoxTarget)
            .unwrap();
        assert_eq!(
            SemanticHighlighter::copyable_token_at(&spans, ip_span.col_start + 2),
            Some("10.10.10.161")
        );
    }

    #[test]
    fn highlights_ntlm_and_htb_flags_and_denied_errors() {
        let palette = Palette::cyclorama_dawn();
        let mut hl = SemanticHighlighter::new(HighlightConfig::default(), None);

        let line = "aad3b435b51404eeaad3b435b51404ee:31d6cfe0d16ae931b73c59d7e0c089c0 HTB{rfs_test_flag} STATUS_LOGON_FAILURE 192.168.1.10/24";
        let (text, map) = row_from_str(line);
        let spans = hl.scan_row(&text, &map, &palette);
        assert!(spans.iter().any(|s| s.kind == RuleKind::SecretHash));
        assert!(spans.iter().any(|s| s.kind == RuleKind::Flag));
        assert!(spans.iter().any(|s| s.kind == RuleKind::Fault));
        assert!(spans
            .iter()
            .any(|s| s.kind == RuleKind::IpAddress && s.matched_text == "192.168.1.10/24"));
    }

    #[test]
    fn highlights_adjacent_ipv4_compressed_ipv6_and_bracketed_ipv6_urls() {
        let palette = Palette::cyclorama_dawn();
        let mut hl = SemanticHighlighter::new(HighlightConfig::default(), None);

        let line = "10.0.0.1 10.0.0.2 ::1 2001:db8::1 http://[2001:db8::1]:8080/wsman.";
        let (text, map) = row_from_str(line);
        let spans = hl.scan_row(&text, &map, &palette);
        let matches: Vec<(RuleKind, &str)> = spans
            .iter()
            .map(|s| (s.kind, s.matched_text.as_str()))
            .collect();
        assert!(matches.contains(&(RuleKind::IpAddress, "10.0.0.1")));
        assert!(matches.contains(&(RuleKind::IpAddress, "10.0.0.2")));
        assert!(matches.contains(&(RuleKind::IpAddress, "::1")));
        assert!(matches.contains(&(RuleKind::IpAddress, "2001:db8::1")));
        assert!(matches.contains(&(RuleKind::Url, "http://[2001:db8::1]:8080/wsman")));
    }
}
