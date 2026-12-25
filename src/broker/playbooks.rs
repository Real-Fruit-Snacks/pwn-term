//! Parser and placeholder auto-fill engine for `pwn-playbooks`.
//!
//! Matches `pwn-broker/src/pwn_broker/playbooks.py` (fold markers `{{{`/`}}}`,
//! vim run blocks `my`..`'y`, `END OF <NAME> PLAYBOOK` footers, and `<Placeholder>` syntax).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, SystemTime};

use regex::Regex;

use crate::broker::model::{BrokerSnapshot, CredInfo, PlaybookCommand, PlaybookEntry, TargetInfo};
use crate::broker::paths::BrokerPaths;

const FOLD_START: &str = "{{{";
const FOLD_END: &str = "}}}";
const PLAYBOOK_PREFIX: &str = "Playbook: ";
const RUN_BLOCK_START: &str = "my";
const RUN_BLOCK_END: &str = "'y";
const FIELD_GAP: &str = "   ";
const MAX_PLAYBOOK_DEPTH: usize = 8;
const MAX_PLAYBOOK_FILES: usize = 2048;
const MAX_PLAYBOOK_DIRS: usize = 512;

/// How long a [`PlaybookCache`] goes between looking through the playbook folders.
pub const PLAYBOOK_RESCAN: Duration = Duration::from_secs(60);

/// What says a file has not changed since it was read.
#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: SystemTime,
    len: u64,
}

#[derive(Default)]
struct ScanBudget {
    files: usize,
    dirs: usize,
}

static PLACEHOLDER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"<[A-Z][0-9A-Za-z_-]*(?: [0-9A-Za-z_-]+)*>").expect("valid placeholder regex")
});

static END_LINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^END OF \S+ PLAYBOOK$").expect("valid end-line regex"));

/// Resolve and validate a playbook root path without touching the filesystem.
/// Rejects empty, non-absolute, root (`/`), and WSL distro root paths.
pub fn validate_playbook_root(paths: &BrokerPaths, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return None;
    }
    let host = paths.try_posix_to_host(trimmed)?;
    // Reject the filesystem root or WSL distro root itself so malformed lines never crawl the whole OS.
    host.parent()?;
    if let Some(wsl_root) = paths.wsl_root_path() {
        if host == wsl_root {
            return None;
        }
    }
    Some(host)
}

fn resolve_playbook_root(paths: &BrokerPaths, raw: &str) -> Option<PathBuf> {
    let host = validate_playbook_root(paths, raw)?;
    if host.is_dir() {
        Some(host)
    } else {
        None
    }
}

/// Read all installed playbooks once.
pub fn load_playbooks(paths: &BrokerPaths) -> Arc<Vec<PlaybookEntry>> {
    PlaybookCache::default().load(paths, Instant::now(), true)
}

/// Installed playbooks kept between polls, so a poll normally reads one small file instead of
/// parsing every playbook again.
#[derive(Default)]
pub struct PlaybookCache {
    roots: Vec<(String, PathBuf)>,
    /// Every file of the last scan in order; `None` when it could not be read.
    files: Vec<(PathBuf, Option<FileStamp>)>,
    entries: Arc<Vec<PlaybookEntry>>,
    scanned_at: Option<Instant>,
    #[cfg(test)]
    parsed: usize,
}

impl PlaybookCache {
    /// The installed playbooks. The folders are looked through again when pwn-broker names
    /// other ones, after [`PLAYBOOK_RESCAN`], or when `rescan` is set, and only files whose
    /// time or size changed are read.
    pub fn load(
        &mut self,
        paths: &BrokerPaths,
        now: Instant,
        rescan: bool,
    ) -> Arc<Vec<PlaybookEntry>> {
        let roots = find_playbook_roots(paths);
        if roots != self.roots {
            *self = Self {
                roots,
                ..Self::default()
            };
        } else if !rescan
            && self
                .scanned_at
                .is_some_and(|at| now.saturating_duration_since(at) < PLAYBOOK_RESCAN)
        {
            return Arc::clone(&self.entries);
        }
        self.scanned_at = Some(now);
        self.scan();
        Arc::clone(&self.entries)
    }

    fn scan(&mut self) {
        let mut found: Vec<(usize, PathBuf, Option<FileStamp>)> = Vec::new();
        let mut seen = BTreeSet::new();
        let mut budget = ScanBudget::default();
        for (index, (_, root)) in self.roots.iter().enumerate() {
            if budget.files >= MAX_PLAYBOOK_FILES || budget.dirs >= MAX_PLAYBOOK_DIRS {
                break;
            }
            let mut files = Vec::new();
            collect_markdown(root, 0, &mut budget, &mut files);
            for (file, stamp) in files {
                if seen.insert(file.clone()) {
                    found.push((index, file, stamp));
                }
            }
        }

        let unchanged = found.len() == self.files.len()
            && found
                .iter()
                .zip(&self.files)
                .all(|((_, file, stamp), (old_file, old_stamp))| {
                    stamp.is_some() && stamp == old_stamp && file == old_file
                });
        if unchanged {
            return;
        }

        let old_stamps: BTreeMap<&Path, FileStamp> = self
            .files
            .iter()
            .filter_map(|(file, stamp)| Some((file.as_path(), (*stamp)?)))
            .collect();
        let old_entries: BTreeMap<&Path, &PlaybookEntry> = self
            .entries
            .iter()
            .map(|entry| (entry.file_host.as_path(), entry))
            .collect();

        let mut entries = Vec::with_capacity(found.len());
        let mut files = Vec::with_capacity(found.len());
        for (index, file, stamp) in found {
            let same = stamp.is_some() && old_stamps.get(file.as_path()).copied() == stamp;
            let kept = old_entries.get(file.as_path()).filter(|_| same);
            let entry = if let Some(entry) = kept {
                Some((*entry).clone())
            } else {
                #[cfg(test)]
                {
                    self.parsed += 1;
                }
                let (pkg, root) = &self.roots[index];
                parse_playbook_file(root, &file, pkg)
            };
            // A file that could not be read is tried again on the next scan.
            files.push((file, stamp.filter(|_| entry.is_some())));
            entries.extend(entry);
        }
        entries.sort_by(|a, b| a.rel.cmp(&b.rel).then_with(|| a.package.cmp(&b.package)));
        self.files = files;
        self.entries = Arc::new(entries);
    }
}

/// Find the playbook folders from `pwn-broker`'s `/opt/pwn-broker/run/notes` file or directly
/// from `/opt/pwn-broker/tools/`.
fn find_playbook_roots(paths: &BrokerPaths) -> Vec<(String, PathBuf)> {
    let mut roots: Vec<(String, PathBuf)> = Vec::new();

    // Primary source: `/opt/pwn-broker/run/notes` written by `pwn-broker` when a box opens.
    if let Ok(text) = fs::read_to_string(paths.run_notes()) {
        for line in text.lines() {
            let Some(host) = resolve_playbook_root(paths, line) else {
                continue;
            };
            let pkg = host
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "playbooks".to_string());
            roots.push((pkg, host));
        }
    }

    // Fallback: inspect `/opt/pwn-broker/tools/installed.toml` for notes packages.
    if roots.is_empty() {
        if let Ok(text) = fs::read_to_string(paths.tools_state()) {
            if let Ok(val) = toml::from_str::<toml::Value>(&text) {
                if let Some(arr) = val.get("tool").and_then(|v| v.as_array()) {
                    for row in arr {
                        if let Some(notes_posix) = row.get("notes").and_then(|v| v.as_str()) {
                            let Some(host) = resolve_playbook_root(paths, notes_posix) else {
                                continue;
                            };
                            let pkg = row
                                .get("name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("playbooks")
                                .to_string();
                            roots.push((pkg, host));
                        }
                    }
                }
            }
        }
    }

    // Second fallback: check `<opt>/tools/playbooks` directly.
    if roots.is_empty() {
        let direct = paths.tools_dir().join("playbooks");
        if direct.is_dir() {
            roots.push(("playbooks".to_string(), direct));
        }
    }
    roots
}

fn collect_markdown(
    dir: &Path,
    depth: usize,
    budget: &mut ScanBudget,
    out: &mut Vec<(PathBuf, Option<FileStamp>)>,
) {
    if depth > MAX_PLAYBOOK_DEPTH
        || budget.files >= MAX_PLAYBOOK_FILES
        || budget.dirs >= MAX_PLAYBOOK_DIRS
    {
        return;
    }
    budget.dirs += 1;
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut items: Vec<_> = entries.flatten().collect();
    items.sort_by_key(|e| e.file_name());
    for entry in items {
        if budget.files >= MAX_PLAYBOOK_FILES || budget.dirs >= MAX_PLAYBOOK_DIRS {
            break;
        }
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_symlink() {
            continue;
        }
        if ft.is_dir() {
            collect_markdown(&path, depth + 1, budget, out);
        } else if ft.is_file() && path.extension().and_then(|e| e.to_str()) == Some("md") {
            budget.files += 1;
            let stamp = entry.metadata().ok().and_then(|meta| {
                Some(FileStamp {
                    modified: meta.modified().ok()?,
                    len: meta.len(),
                })
            });
            out.push((path, stamp));
        }
    }
}

pub fn parse_playbook_file(root: &Path, file: &Path, package: &str) -> Option<PlaybookEntry> {
    let raw = fs::read_to_string(file).ok()?;
    let rel = file
        .strip_prefix(root)
        .ok()?
        .with_extension("")
        .to_string_lossy()
        .replace('\\', "/");
    let name = file.file_stem()?.to_string_lossy().to_string();
    Some(parse_playbook_text(&name, &rel, package, file, &raw))
}

pub fn parse_playbook_text(
    name: &str,
    rel: &str,
    package: &str,
    file_host: &Path,
    raw: &str,
) -> PlaybookEntry {
    let lines: Vec<String> = raw.lines().map(String::from).collect();
    let (title, body_lines) = strip_playbook_envelope(&lines);

    let mut placeholders = BTreeSet::new();
    for line in &body_lines {
        for m in PLACEHOLDER_RE.find_iter(line) {
            placeholders.insert(m.as_str().to_string());
        }
    }

    let commands = extract_commands(&body_lines);
    PlaybookEntry {
        name: name.to_string(),
        rel: rel.to_string(),
        title: if title.is_empty() {
            name.to_string()
        } else {
            title
        },
        package: package.to_string(),
        file_host: file_host.to_path_buf(),
        placeholders: placeholders.into_iter().collect(),
        body_lines,
        commands,
    }
}

/// Strip `{{{` / `Playbook: ...` / vim run block (`my` .. `'y`) / `END OF ... PLAYBOOK` / `}}}`.
fn strip_playbook_envelope(lines: &[String]) -> (String, Vec<String>) {
    let has_header =
        lines.len() > 1 && lines[0].trim() == FOLD_START && lines[1].starts_with(PLAYBOOK_PREFIX);

    let (title, mut body) = if !has_header {
        (String::new(), lines.to_vec())
    } else {
        let h = &lines[1][PLAYBOOK_PREFIX.len()..];
        let title = match h.rsplitn(3, FIELD_GAP).collect::<Vec<_>>().as_slice() {
            [_, _, t] => t.trim().to_string(),
            _ => h.trim().to_string(),
        };
        let end = find_fold_end(lines, 0);
        let slice = if lines.get(end).map(|l| l.trim()) == Some(FOLD_END) {
            &lines[2..end]
        } else {
            &lines[2..]
        };
        let mut body: Vec<String> = slice.to_vec();
        if body.first().map(String::as_str) == Some(RUN_BLOCK_START) {
            if let Some(pos) = body.iter().position(|l| l == RUN_BLOCK_END) {
                body = body[pos + 1..].to_vec();
            }
        }
        if let Some(last_non_empty) = body.iter().rposition(|l| !l.trim().is_empty()) {
            if END_LINE_RE.is_match(body[last_non_empty].trim()) {
                body.truncate(last_non_empty);
            }
        }
        (title, body)
    };

    while body.first().is_some_and(|l| l.trim().is_empty()) {
        body.remove(0);
    }
    while body.last().is_some_and(|l| l.trim().is_empty()) {
        body.pop();
    }
    (title, body)
}

fn find_fold_end(lines: &[String], start: usize) -> usize {
    let mut depth: i32 = 0;
    for (i, line) in lines.iter().enumerate().skip(start) {
        let s = line.trim();
        if s == FOLD_START {
            depth += 1;
        } else if s == FOLD_END {
            depth -= 1;
            if depth == 0 {
                return i;
            }
        }
    }
    lines.len().saturating_sub(1)
}

/// Extract runnable commands from fenced code blocks and single-line command entries.
fn extract_commands(lines: &[String]) -> Vec<PlaybookCommand> {
    let mut commands = Vec::new();
    let mut section = String::new();
    let mut in_fence = false;
    let mut fence_buf: Vec<String> = Vec::new();

    for line in lines {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_fence {
                for cmd in flush_fence(&fence_buf) {
                    commands.push(PlaybookCommand {
                        section: section.clone(),
                        command: cmd,
                    });
                }
                fence_buf.clear();
                in_fence = false;
            } else {
                in_fence = true;
            }
            continue;
        }
        if in_fence {
            fence_buf.push(line.clone());
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix('#') {
            section = heading.trim_start_matches('#').trim().to_string();
        } else if trimmed.starts_with("===") || trimmed.starts_with("---") {
            continue;
        } else if !trimmed.is_empty()
            && !trimmed.starts_with("- ")
            && !trimmed.starts_with("* ")
            && (trimmed.contains('<') && trimmed.contains('>'))
            && looks_like_command(trimmed)
        {
            commands.push(PlaybookCommand {
                section: section.clone(),
                command: trimmed.to_string(),
            });
        }
    }

    if in_fence && !fence_buf.is_empty() {
        for cmd in flush_fence(&fence_buf) {
            commands.push(PlaybookCommand {
                section: section.clone(),
                command: cmd,
            });
        }
    }

    commands
}

fn flush_fence(lines: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for raw in lines {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            if !current.is_empty() {
                out.push(std::mem::take(&mut current));
            }
            continue;
        }
        if let Some(cont) = trimmed.strip_suffix('\\') {
            current.push_str(cont.trim_end());
            current.push(' ');
        } else {
            current.push_str(trimmed);
            out.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

fn looks_like_command(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or("");
    !first.is_empty()
        && first
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':' | '$'))
        && !first.ends_with(':')
}

/// Build automatic placeholder substitutions from the live `pwn-broker` state.
///
/// When `include_secrets` is `false`, password/hash placeholders are filled with a masked
/// indicator (`••••••••`) for display rather than exposing plaintext secrets on screen or stdout.
pub fn build_auto_vars(
    snapshot: &BrokerSnapshot,
    pane_target: Option<&TargetInfo>,
    selected_cred: Option<&CredInfo>,
    default_lport: u16,
    include_secrets: bool,
) -> BTreeMap<String, String> {
    use crate::broker::model::sanitize_shell_inline;
    let mut vars = BTreeMap::new();
    let target = pane_target.or_else(|| snapshot.current_target());

    if let Some(t) = target {
        if let Some(ip) = t.ips.first() {
            let clean = sanitize_shell_inline(ip);
            for key in [
                "<TargetIP>",
                "<Target>",
                "<IP>",
                "<RHOST>",
                "<DC_IP>",
                "<DCIP>",
            ] {
                vars.insert(key.to_string(), clean.clone());
            }
        }
        if let Some(host) = t.hostnames.first() {
            let clean = sanitize_shell_inline(host);
            for key in [
                "<TargetHost>",
                "<Hostname>",
                "<Host>",
                "<FQDN>",
                "<TargetFQDN>",
            ] {
                vars.insert(key.to_string(), clean.clone());
            }
            let parts: Vec<&str> = clean.split('.').collect();
            if parts.len() >= 3 {
                let dom = parts[1..].join(".");
                vars.entry("<Domain>".to_string()).or_insert(dom);
            } else if parts.len() == 2 {
                vars.entry("<Domain>".to_string()).or_insert(clean);
            }
        }
        vars.insert("<TargetName>".to_string(), sanitize_shell_inline(&t.name));
        if let Some(box_info) = &snapshot.active_box {
            let tdir = format!(
                "{}/targets/{}",
                sanitize_shell_inline(&box_info.folder_posix),
                sanitize_shell_inline(&t.name)
            );
            vars.insert("<TargetDir>".to_string(), tdir.clone());
            vars.insert("<LootDir>".to_string(), format!("{tdir}/loot"));
            vars.insert("<ScansDir>".to_string(), format!("{tdir}/scans"));
        }
    }

    if let Some(box_info) = &snapshot.active_box {
        vars.insert(
            "<BoxDir>".to_string(),
            sanitize_shell_inline(&box_info.folder_posix),
        );
        vars.insert(
            "<BoxName>".to_string(),
            sanitize_shell_inline(&box_info.name),
        );
    }

    if let Some(vpn_ip) = &snapshot.vpn.address {
        let clean = sanitize_shell_inline(vpn_ip);
        for key in ["<LHOST>", "<AttackerIP>", "<LocalIP>", "<TunIP>"] {
            vars.insert(key.to_string(), clean.clone());
        }
    }
    vars.insert("<LPORT>".to_string(), default_lport.to_string());

    let preferred_cred = selected_cred.or_else(|| {
        if let Some(t) = target {
            snapshot
                .creds
                .iter()
                .find(|c| {
                    c.works_on.iter().any(|w| w.eq_ignore_ascii_case(&t.name))
                        || c.found_on.eq_ignore_ascii_case(&t.name)
                })
                .or_else(|| snapshot.creds.first())
        } else {
            snapshot.creds.first()
        }
    });

    if let Some(cred) = preferred_cred {
        if !cred.username.is_empty() {
            let clean = sanitize_shell_inline(&cred.username);
            for key in ["<User>", "<Username>", "<Account>"] {
                vars.insert(key.to_string(), clean.clone());
            }
        }
        if !cred.domain.is_empty() {
            vars.insert("<Domain>".to_string(), sanitize_shell_inline(&cred.domain));
        }
        if !cred.secret.is_empty() {
            let val = if include_secrets {
                sanitize_shell_inline(&cred.secret)
            } else {
                "••••••••".to_string()
            };
            if cred.is_hash() {
                for key in ["<Hash>", "<NTHash>", "<NTLM>"] {
                    vars.insert(key.to_string(), val.clone());
                }
            } else {
                for key in ["<Pass>", "<Password>", "<Secret>"] {
                    vars.insert(key.to_string(), val.clone());
                }
            }
        }
    }

    vars
}

/// Apply `vars` to `template` with shell-quote awareness and return `(filled_text, remaining_unfilled)`.
///
/// Inside single-quoted segments (`'...'`), any embedded `'` in a substituted value is escaped
/// as `'\''` so a credential or name like `O'Brien` cannot break out of the quote.
pub fn fill_placeholders(template: &str, vars: &BTreeMap<String, String>) -> (String, Vec<String>) {
    let mut out = String::with_capacity(template.len());
    let mut remaining: BTreeSet<String> = BTreeSet::new();
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    let mut pending_dq_backslash = false;
    let bytes = template.as_bytes();
    let mut i = 0usize;

    while i < template.len() {
        let rest = &template[i..];
        if rest.starts_with('<') {
            if let Some(m) = PLACEHOLDER_RE.find(rest) {
                if m.start() == 0 {
                    let key = m.as_str();
                    if let Some(val) = vars.get(key).filter(|v| !v.is_empty()) {
                        if in_single_quote {
                            out.push_str(&val.replace('\'', "'\\''"));
                        } else if in_double_quote {
                            // If a lone literal `\` in the template directly precedes this
                            // double-quoted placeholder (e.g. `"<Domain>\<User>"`), emit an extra
                            // `\` so escapes added for `val` (`\$`, `\"`, `\``, `\\`) cannot pair
                            // with the template's `\` into `\\` and lose their escape.
                            if pending_dq_backslash {
                                out.push('\\');
                            }
                            out.push_str(
                                &val.replace('\\', "\\\\")
                                    .replace('"', "\\\"")
                                    .replace('$', "\\$")
                                    .replace('`', "\\`"),
                            );
                        } else {
                            out.push_str(val);
                        }
                    } else {
                        out.push_str(key);
                        remaining.insert(key.to_string());
                    }
                    pending_dq_backslash = false;
                    i += m.end();
                    continue;
                }
            }
        }
        let ch = rest.chars().next().expect("non-empty rest");
        if ch == '\\' && !in_single_quote && i + 1 < bytes.len() {
            // Only consume backslash-escaped quote/backslash delimiters so Windows domain
            // placeholders like `"<Domain>\<User>"` never have `<` swallowed by `\`.
            if let Some(next_ch) = template[i + 1..].chars().next() {
                if matches!(next_ch, '\'' | '"' | '\\') {
                    out.push(ch);
                    out.push(next_ch);
                    pending_dq_backslash = false;
                    i += 1 + next_ch.len_utf8();
                    continue;
                }
            }
        } else if ch == '\'' && !in_double_quote {
            in_single_quote = !in_single_quote;
        } else if ch == '"' && !in_single_quote {
            in_double_quote = !in_double_quote;
        }
        pending_dq_backslash = ch == '\\' && in_double_quote;
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, remaining.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A broker folder with `count` playbooks and the paths that point at it.
    fn playbook_folder(count: usize) -> (tempfile::TempDir, BrokerPaths, PathBuf) {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path().join("tools").join("playbooks");
        fs::create_dir_all(&root).unwrap();
        for n in 0..count {
            fs::write(
                root.join(format!("{n:03}.md")),
                "```sh\nnmap <TargetIP>\n```\n",
            )
            .unwrap();
        }
        let posix = tmp.path().to_string_lossy().replace('\\', "/");
        let paths = BrokerPaths {
            opt: tmp.path().to_path_buf(),
            home: tmp.path().join("home"),
            wsl_distro: None,
            opt_posix: posix.clone(),
            home_posix: format!("{posix}/home"),
        };
        (tmp, paths, root)
    }

    #[test]
    fn cache_parses_each_playbook_once_until_it_changes() {
        let (_tmp, paths, root) = playbook_folder(20);
        let mut cache = PlaybookCache::default();
        let start = Instant::now();
        let first = cache.load(&paths, start, false);
        assert_eq!((first.len(), cache.parsed), (20, 20));

        // An hour of polls every 1.5 s: the same list, nothing parsed again.
        for poll in 0..2400u32 {
            let again = cache.load(&paths, start + Duration::from_millis(1500) * poll, false);
            assert!(Arc::ptr_eq(&first, &again));
        }
        assert_eq!(cache.parsed, 20);

        // One edited, one added, one removed: only the first two are read.
        fs::write(
            root.join("003.md"),
            "```sh\ncurl http://<TargetIP>/new\n```\n",
        )
        .unwrap();
        fs::write(root.join("new.md"), "```sh\nwhoami\n```\n").unwrap();
        fs::remove_file(root.join("007.md")).unwrap();
        let later = start + Duration::from_secs(3600) + PLAYBOOK_RESCAN;
        let changed = cache.load(&paths, later, false);
        assert_eq!((changed.len(), cache.parsed), (20, 22));
        let edited = changed.iter().find(|p| p.rel == "003").unwrap();
        assert!(edited.commands[0].command.ends_with("/new"));
        assert!(changed.iter().any(|p| p.rel == "new"));
        assert!(!changed.iter().any(|p| p.rel == "007"));
    }

    #[test]
    fn cache_rescans_on_request_and_when_the_folders_change() {
        let (_tmp, paths, root) = playbook_folder(2);
        let mut cache = PlaybookCache::default();
        let now = Instant::now();
        assert_eq!(cache.load(&paths, now, false).len(), 2);

        fs::write(root.join("extra.md"), "```sh\nid\n```\n").unwrap();
        assert_eq!(cache.load(&paths, now, false).len(), 2);
        assert_eq!(cache.load(&paths, now, true).len(), 3);

        // Opening a box names other folders: they show up at once.
        let other = paths.opt.join("tools").join("other").join("notes");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("only.md"), "```sh\nls\n```\n").unwrap();
        fs::create_dir_all(paths.run()).unwrap();
        fs::write(
            paths.run_notes(),
            format!("{}\n", other.to_string_lossy().replace('\\', "/")),
        )
        .unwrap();
        let switched = cache.load(&paths, now, false);
        assert_eq!(switched.len(), 1);
        assert_eq!(
            (switched[0].rel.as_str(), switched[0].package.as_str()),
            ("only", "other")
        );
    }

    #[test]
    fn parses_pwn_playbook_envelope_and_fills_vars() {
        let sample = "\
{{{
Playbook: SMB Enumeration   02-enum/smb   2026.12.04
my
:s/<TargetIP>//g
'y

## Enumerate shares
```sh
nxc smb <TargetIP> -u '<User>' -p '<Pass>' --shares
smbclient -L //<TargetIP>/ -U '<Domain>\\<User>%<Pass>'
```

END OF SMB PLAYBOOK
}}}
";
        let pb = parse_playbook_text(
            "smb",
            "02-enum/smb",
            "playbooks",
            Path::new("smb.md"),
            sample,
        );
        assert_eq!(pb.title, "SMB Enumeration");
        assert_eq!(pb.commands.len(), 2);
        assert!(pb.placeholders.contains(&"<TargetIP>".to_string()));
        assert!(pb.placeholders.contains(&"<Domain>".to_string()));

        let mut vars = BTreeMap::new();
        vars.insert("<TargetIP>".into(), "10.10.10.161".into());
        vars.insert("<User>".into(), "svc-alfresco".into());
        vars.insert("<Pass>".into(), "s3rvice".into());
        let (filled, rem) = fill_placeholders(&pb.commands[1].command, &vars);
        assert_eq!(
            filled,
            "smbclient -L //10.10.10.161/ -U '<Domain>\\svc-alfresco%s3rvice'"
        );
        assert_eq!(rem, vec!["<Domain>".to_string()]);
    }
}
