//! Live `pwn-broker` state reader and background watcher.

pub mod ipc;
pub mod model;
pub mod paths;
pub mod playbooks;
pub mod serve;
#[cfg(target_os = "windows")]
mod wsl;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::broker::ipc::IpcEndpoint;
use crate::broker::model::{
    BoxInfo, BoxToolRecord, BrokerSnapshot, CredInfo, FlagInfo, RecordingMarker, ScanStatus,
    ServeStatus, TargetInfo, VpnStatus,
};
use crate::broker::paths::BrokerPaths;
use crate::broker::playbooks::PlaybookCache;

/// Background state poller sharing an immutable `Arc<BrokerSnapshot>` with the UI and highlighter.
pub struct BrokerWatcher {
    paths: Arc<RwLock<BrokerPaths>>,
    snapshot: Arc<RwLock<Arc<BrokerSnapshot>>>,
    stop: Arc<AtomicBool>,
    ipc: Option<IpcEndpoint>,
    allow_wsl_exec: Arc<AtomicBool>,
    look_again: Arc<AtomicBool>,
    state: Arc<Mutex<PollState>>,
    thread: Option<Thread>,
}

/// What one poll leaves for the next, so an idle watcher neither parses playbooks nor starts
/// processes.
#[derive(Default)]
struct PollState {
    playbooks: PlaybookCache,
    #[cfg(target_os = "windows")]
    wsl: wsl::WslMonitor,
}

impl PollState {
    /// Whether the broker's files can be reached: always on a local disk, and for a WSL
    /// distribution only while it runs.
    fn broker_reachable(&mut self, paths: &BrokerPaths, allow_wsl_exec: bool) -> bool {
        let Some(distro) = &paths.wsl_distro else {
            return true;
        };
        #[cfg(target_os = "windows")]
        {
            self.wsl.is_running(distro, allow_wsl_exec, Instant::now())
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = allow_wsl_exec;
            paths::is_wsl_distro_running(distro)
        }
    }

    /// Ask about a stopped distribution on the next poll, however long it has been stopped.
    fn check_wsl_soon(&mut self) {
        #[cfg(target_os = "windows")]
        self.wsl.check_soon();
    }

    fn tunnel(&self, paths: &BrokerPaths, allow_wsl_exec: bool) -> Option<(String, String)> {
        #[cfg(target_os = "windows")]
        {
            let distro = paths.wsl_distro.as_deref()?;
            self.wsl.tunnel(distro, allow_wsl_exec)
        }
        #[cfg(target_os = "linux")]
        {
            let _ = (paths, allow_wsl_exec);
            pick_tunnel(local_ipv4_addresses())
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows")))]
        {
            let _ = (paths, allow_wsl_exec);
            None
        }
    }
}

impl BrokerWatcher {
    pub fn start(
        paths: BrokerPaths,
        poll_ms: u64,
        ipc_override: Option<&str>,
        allow_wsl_exec: bool,
        wsl_user: Option<String>,
        on_change: Option<Box<dyn Fn() + Send + Sync>>,
    ) -> Self {
        let ipc = ipc_override
            .and_then(IpcEndpoint::parse)
            .or_else(|| default_ipc_endpoint(&paths));

        // Start with an immediate empty snapshot so GUI launch never blocks on WSL/network I/O;
        // the background thread performs the first read right away and wakes the window.
        let shared_paths = Arc::new(RwLock::new(paths));
        let snapshot = Arc::new(RwLock::new(Arc::new(BrokerSnapshot::default())));
        let stop = Arc::new(AtomicBool::new(false));
        let allow_flag = Arc::new(AtomicBool::new(allow_wsl_exec));
        let look_flag = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(PollState::default()));

        let bg_paths = Arc::clone(&shared_paths);
        let bg_snap = Arc::clone(&snapshot);
        let bg_stop = Arc::clone(&stop);
        let bg_ipc = ipc.clone();
        let bg_allow = Arc::clone(&allow_flag);
        let bg_look = Arc::clone(&look_flag);
        let bg_state = Arc::clone(&state);
        let interval = Duration::from_millis(poll_ms.clamp(400, 10_000));

        let handle = thread::Builder::new()
            .name("pwn-broker-watch".into())
            .spawn(move || {
                let mut gen = 0u64;
                let mut wsl_home_resolved = false;
                loop {
                    if bg_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let allow_exec = bg_allow.load(Ordering::Relaxed);
                    let look_again = bg_look.swap(false, Ordering::Relaxed);
                    let changed = {
                        // Held until the snapshot is published, so `refresh_now` cannot be
                        // overwritten by an older read.
                        let mut state = bg_state.lock().unwrap();
                        if look_again {
                            state.check_wsl_soon();
                        }
                        let mut current_paths = bg_paths.read().unwrap().clone();
                        let reachable = state.broker_reachable(&current_paths, allow_exec);
                        if reachable && !wsl_home_resolved && current_paths.wsl_distro.is_some() {
                            let mut shared = bg_paths.write().unwrap();
                            shared.refresh_wsl_home(wsl_user.as_deref());
                            wsl_home_resolved = true;
                            current_paths = shared.clone();
                        }
                        gen += 1;
                        let next = read_reachable_snapshot(
                            &current_paths,
                            bg_ipc.as_ref(),
                            allow_exec,
                            gen,
                            &mut state,
                            reachable,
                            look_again,
                        );
                        let changed = snapshot_changed(&bg_snap.read().unwrap(), &next);
                        if changed {
                            *bg_snap.write().unwrap() = Arc::new(next);
                        }
                        changed
                    };
                    if changed {
                        if let Some(cb) = &on_change {
                            cb();
                        }
                    }
                    // `unpark` ends the wait early.
                    thread::park_timeout(interval);
                }
            })
            .ok();

        Self {
            paths: shared_paths,
            snapshot,
            stop,
            ipc,
            allow_wsl_exec: allow_flag,
            look_again: look_flag,
            state,
            thread: handle.map(|h| h.thread().clone()),
        }
    }

    pub fn snapshot(&self) -> Arc<BrokerSnapshot> {
        Arc::clone(&self.snapshot.read().unwrap())
    }

    pub fn paths(&self) -> BrokerPaths {
        self.paths.read().unwrap().clone()
    }

    pub fn ipc(&self) -> Option<&IpcEndpoint> {
        self.ipc.as_ref()
    }

    pub fn enable_wsl_exec(&self) {
        self.allow_wsl_exec.store(true, Ordering::Relaxed);
        // The pane about to open may start the distribution, so look for it at full speed.
        self.look_again();
    }

    /// Poll now on the background thread, looking through the playbook folders too instead of
    /// waiting for their next regular scan.
    pub fn look_again(&self) {
        self.look_again.store(true, Ordering::Relaxed);
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }

    pub fn refresh_now(&self) -> Arc<BrokerSnapshot> {
        let mut state = self.state.lock().unwrap();
        let gen = self.snapshot.read().unwrap().generation + 1;
        let current_paths = self.paths();
        let allow_exec = self.allow_wsl_exec.load(Ordering::Relaxed);
        state.playbooks = PlaybookCache::default();
        state.check_wsl_soon();
        let reachable = state.broker_reachable(&current_paths, allow_exec);
        let next = Arc::new(read_reachable_snapshot(
            &current_paths,
            self.ipc.as_ref(),
            allow_exec,
            gen,
            &mut state,
            reachable,
            true,
        ));
        *self.snapshot.write().unwrap() = Arc::clone(&next);
        next
    }
}

impl Drop for BrokerWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = &self.thread {
            thread.unpark();
        }
    }
}

fn default_ipc_endpoint(paths: &BrokerPaths) -> Option<IpcEndpoint> {
    #[cfg(unix)]
    {
        Some(IpcEndpoint::Unix(paths.ipc_socket_default()))
    }
    #[cfg(not(unix))]
    {
        let _ = paths;
        None
    }
}

fn snapshot_changed(a: &BrokerSnapshot, b: &BrokerSnapshot) -> bool {
    a.broker_available != b.broker_available
        || a.ipc_connected != b.ipc_connected
        || a.active_box != b.active_box
        || a.targets != b.targets
        || a.creds != b.creds
        || a.vpn != b.vpn
        || a.serve != b.serve
        || a.scans != b.scans
        || a.recordings != b.recordings
        || a.playbooks != b.playbooks
        || a.active_tool_count != b.active_tool_count
        || a.last_error != b.last_error
}

/// Synchronously read a full `pwn-broker` state snapshot from disk (and optional IPC).
pub fn read_snapshot(
    paths: &BrokerPaths,
    ipc: Option<&IpcEndpoint>,
    allow_wsl_exec: bool,
    generation: u64,
) -> BrokerSnapshot {
    let mut state = PollState::default();
    let reachable = match &paths.wsl_distro {
        // Asked directly: one read is not worth a helper process.
        Some(distro) => paths::is_wsl_distro_running(distro),
        None => true,
    };
    read_reachable_snapshot(
        paths,
        ipc,
        allow_wsl_exec,
        generation,
        &mut state,
        reachable,
        true,
    )
}

fn read_reachable_snapshot(
    paths: &BrokerPaths,
    ipc: Option<&IpcEndpoint>,
    allow_wsl_exec: bool,
    generation: u64,
    state: &mut PollState,
    reachable: bool,
    rescan_playbooks: bool,
) -> BrokerSnapshot {
    // On Windows WSL, never touch \\wsl.localhost\<distro> while the distro is stopped
    // (the Windows 9P redirector blocks or cold-boots WSL).
    if !reachable {
        return BrokerSnapshot {
            generation,
            broker_available: false,
            ipc_connected: ipc.map(|ep| ep.ping()).unwrap_or(false),
            ..BrokerSnapshot::default()
        };
    }

    let mut snap = BrokerSnapshot {
        generation,
        broker_available: paths.opt.exists() || paths.home.exists(),
        ipc_connected: ipc.map(|ep| ep.ping()).unwrap_or(false),
        ..BrokerSnapshot::default()
    };

    if !snap.broker_available {
        return snap;
    }

    // 1. Active open box: read `/opt/pwn-broker/run/open.toml` (falling back to `run/box`).
    if let Some((folder_host, folder_posix)) = resolve_open_box(paths) {
        match load_box(&folder_host, &folder_posix) {
            Ok(box_info) => {
                snap.active_tool_count = box_info.active_tools_count();
                snap.targets = load_targets(&folder_host);
                snap.creds = load_creds(&folder_host);
                snap.scans = load_scans(paths, &box_info.id);
                snap.recordings = load_recordings(paths, Some(&box_info.folder_posix));
                snap.active_box = Some(box_info);
            }
            Err(err) => {
                snap.last_error = Some(err);
            }
        }
    } else {
        snap.recordings = load_recordings(paths, None);
    }

    // 2. VPN tunnel & marker.
    snap.vpn = load_vpn(paths, state.tunnel(paths, allow_wsl_exec));

    // 3. HTTP file server (`pwn-broker serve`).
    snap.serve = load_serve(paths);

    // 4. Installed `pwn-playbooks`.
    snap.playbooks = state
        .playbooks
        .load(paths, Instant::now(), rescan_playbooks);

    snap
}

fn resolve_open_box(paths: &BrokerPaths) -> Option<(PathBuf, String)> {
    // Prefer `run/open.toml` written by `pwn-broker/boxes.py::acquire_open`.
    if let Ok(text) = fs::read_to_string(paths.open_lock()) {
        if let Ok(val) = toml::from_str::<toml::Value>(&text) {
            let pid = parse_positive_pid(val.get("pid"));
            if let Some(folder_posix) = val.get("folder").and_then(|v| v.as_str()) {
                // On local Linux verify PID liveness; on Windows WSL UNC trust the lock file
                // unless the folder is gone (cannot inspect Linux /proc directly from Win32).
                let alive = if paths.wsl_distro.is_some() || !cfg!(unix) {
                    pid.is_some()
                } else {
                    pid.is_some_and(pid_alive_local)
                };
                if alive {
                    if let Some(host) = paths.try_posix_to_host(folder_posix) {
                        if host.join("box.toml").is_file() {
                            return Some((host, folder_posix.to_string()));
                        }
                    }
                } else if cfg!(unix) {
                    // Stale open.toml with a dead broker process on local Linux: do not fall back
                    // to a stale `run/box` file left by the same crashed process.
                    return None;
                }
            }
        }
    }

    // Secondary fallback: `run/box` file (first line is box folder).
    if let Ok(text) = fs::read_to_string(paths.run_box()) {
        if let Some(first) = text.lines().next().map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(host) = paths.try_posix_to_host(first) {
                if host.join("box.toml").is_file() {
                    return Some((host, first.to_string()));
                }
            }
        }
    }

    None
}

fn parse_toml_datetime(val: Option<&toml::Value>) -> Option<DateTime<Utc>> {
    let v = val?;
    if let Some(dt) = v.as_datetime() {
        return DateTime::parse_from_rfc3339(&dt.to_string())
            .ok()
            .map(|d| d.with_timezone(&Utc));
    }
    if let Some(s) = v.as_str() {
        return DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.with_timezone(&Utc));
    }
    None
}

fn load_box(folder_host: &Path, folder_posix: &str) -> Result<BoxInfo, String> {
    let raw = fs::read_to_string(folder_host.join("box.toml"))
        .map_err(|e| format!("could not read box.toml: {e}"))?;
    let val: toml::Value = toml::from_str(&raw).map_err(|e| format!("invalid box.toml: {e}"))?;

    let mut flags = BTreeMap::new();
    if let Some(tbl) = val.get("flags").and_then(|v| v.as_table()) {
        for (k, fv) in tbl {
            if let Some(v) = fv.get("value").and_then(|x| x.as_str()) {
                flags.insert(
                    k.clone(),
                    FlagInfo {
                        value: v.to_string(),
                        at: parse_toml_datetime(fv.get("at")),
                    },
                );
            }
        }
    }

    let mut tools = Vec::new();
    if let Some(arr) = val.get("tools").and_then(|v| v.as_array()) {
        for row in arr {
            if let Some(name) = row.get("name").and_then(|v| v.as_str()) {
                tools.push(BoxToolRecord {
                    name: name.to_string(),
                    version: row
                        .get("version")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    build: row.get("build").and_then(|v| v.as_integer()).unwrap_or(0) as u64,
                    removed: parse_toml_datetime(row.get("removed")),
                    dependency: row
                        .get("dependency")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false),
                });
            }
        }
    }

    let hosts = val
        .get("hosts")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();

    Ok(BoxInfo {
        id: val
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        name: val
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("box")
            .to_string(),
        platform: val
            .get("platform")
            .and_then(|v| v.as_str())
            .unwrap_or("htb")
            .to_string(),
        os: val
            .get("os")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        difficulty: val
            .get("difficulty")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        status: val
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("active")
            .to_string(),
        started: parse_toml_datetime(val.get("started")),
        finished: parse_toml_datetime(val.get("finished")),
        last_target: val
            .get("last_target")
            .and_then(|v| v.as_str())
            .map(String::from),
        flags,
        tools,
        hosts,
        folder_host: folder_host.to_path_buf(),
        folder_posix: folder_posix.to_string(),
    })
}

fn load_targets(box_folder: &Path) -> Vec<TargetInfo> {
    let dir = box_folder.join("targets");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut rows: Vec<(String, TargetInfo)> = Vec::new();
    for entry in entries.flatten() {
        let toml_path = entry.path().join("target.toml");
        let Ok(raw) = fs::read_to_string(&toml_path) else {
            continue;
        };
        let Ok(val) = toml::from_str::<toml::Value>(&raw) else {
            continue;
        };
        let name = val
            .get("name")
            .and_then(|v| v.as_str())
            .map(String::from)
            .unwrap_or_else(|| entry.file_name().to_string_lossy().to_string());
        let ips = str_list(val.get("ips"));
        let hostnames = str_list(val.get("hostnames"));
        let added = val.get("added").map(|v| v.to_string()).unwrap_or_default();
        rows.push((
            added,
            TargetInfo {
                box_id: val
                    .get("box_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                box_name: val
                    .get("box")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                name,
                ips,
                hostnames,
                scope: val
                    .get("scope")
                    .and_then(|v| v.as_str())
                    .unwrap_or("external")
                    .to_string(),
            },
        ));
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
    rows.into_iter().map(|(_, t)| t).collect()
}

fn load_creds(box_folder: &Path) -> Vec<CredInfo> {
    let Ok(raw) = fs::read_to_string(box_folder.join("creds.toml")) else {
        return Vec::new();
    };
    let Ok(val) = toml::from_str::<toml::Value>(&raw) else {
        return Vec::new();
    };
    let Some(arr) = val.get("cred").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .map(|(i, row)| CredInfo {
            n: row
                .get("n")
                .and_then(|v| v.as_integer())
                .unwrap_or((i + 1) as i64) as u32,
            username: row
                .get("username")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            domain: row
                .get("domain")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            secret: row
                .get("secret")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            kind: row
                .get("kind")
                .and_then(|v| v.as_str())
                .unwrap_or("password")
                .to_string(),
            found_on: row
                .get("found_on")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            works_on: str_list(row.get("works_on")),
            note: row
                .get("note")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
        })
        .collect()
}

fn load_scans(paths: &BrokerPaths, box_id: &str) -> Vec<ScanStatus> {
    if box_id.is_empty() {
        return Vec::new();
    }
    let dir = paths.run_scans_dir(box_id);
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut scans = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(val) = toml::from_str::<toml::Value>(&raw) else {
            continue;
        };
        let Some(pid) = parse_positive_pid(val.get("pid")) else {
            continue;
        };
        if paths.wsl_distro.is_none() && !pid_alive_local(pid) {
            continue;
        }
        scans.push(ScanStatus {
            pid,
            box_id: box_id.to_string(),
            target: val
                .get("target")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            ip: val
                .get("ip")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string(),
            plan: val
                .get("plan")
                .and_then(|v| v.as_str())
                .unwrap_or("scan")
                .to_string(),
        });
    }
    scans.sort_by(|a, b| a.target.cmp(&b.target));
    scans
}

fn load_recordings(paths: &BrokerPaths, box_posix: Option<&str>) -> Vec<RecordingMarker> {
    let Ok(entries) = fs::read_dir(paths.run_recordings()) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        if paths.wsl_distro.is_none() && !pid_alive_local(pid) {
            continue;
        }
        let Ok(raw) = fs::read_to_string(entry.path()) else {
            continue;
        };
        let lines: Vec<&str> = raw.lines().collect();
        if lines.len() < 3 {
            continue;
        }
        let target = lines[1].trim().to_string();
        let cast_posix = lines[2].trim().to_string();
        if target.is_empty() || cast_posix.is_empty() {
            continue;
        }
        if let Some(prefix) = box_posix {
            let trimmed_prefix = prefix.trim_end_matches('/');
            let matches_box = cast_posix
                .strip_prefix(trimmed_prefix)
                .is_some_and(|rest| rest.starts_with('/'));
            if !matches_box {
                continue;
            }
        }
        found.push(RecordingMarker {
            pid,
            target,
            cast_posix,
        });
    }
    found.sort_by_key(|r| r.pid);
    found
}

fn load_serve(paths: &BrokerPaths) -> Option<ServeStatus> {
    let raw = fs::read_to_string(paths.run_serve_marker()).ok()?;
    let val: toml::Value = toml::from_str(&raw).ok()?;
    let pid = parse_positive_pid(val.get("pid"))?;
    if paths.wsl_distro.is_none() && !pid_alive_local(pid) {
        return None;
    }
    let raw_address = val.get("address")?.as_str()?;
    let address = serve::sanitize_serve_address(raw_address);
    let raw_port = val.get("port")?.as_integer()?;
    if !(1..=65535).contains(&raw_port) {
        return None;
    }
    let port = raw_port as u16;
    let secret = val.get("secret")?.as_str()?.to_string();
    let folder_posix = val.get("folder")?.as_str()?.to_string();
    let target_upload_host = paths.try_posix_to_host(&folder_posix)?;
    let offered = serve::offered_files(
        &target_upload_host,
        &paths.upload_tools_dir(),
        &address,
        port,
        &secret,
    );
    let base = serve::base_url(&address, port);
    let upload_base = serve::upload_base_url(&address, port, &secret);
    Some(ServeStatus {
        pid,
        box_id: val
            .get("box_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        box_name: val
            .get("box_name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        target: val
            .get("target")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        folder_posix,
        upload_url_template: format!("{upload_base}<filename>"),
        base_url: base,
        secret,
        address,
        port,
        offered,
    })
}

fn load_vpn(paths: &BrokerPaths, tunnel: Option<(String, String)>) -> VpnStatus {
    let mut vpn = VpnStatus::default();
    if let Ok(raw) = fs::read_to_string(paths.run_vpn_marker()) {
        if let Ok(val) = toml::from_str::<toml::Value>(&raw) {
            let pid = parse_positive_pid(val.get("pid"));
            let alive = paths.wsl_distro.is_some() || pid.is_some_and(pid_alive_local);
            if alive {
                vpn.running = true;
                vpn.file = val.get("file").and_then(|v| v.as_str()).map(String::from);
                vpn.box_name = val
                    .get("box_name")
                    .and_then(|v| v.as_str())
                    .map(String::from);
            }
        }
    }

    if let Some((iface, addr)) = tunnel {
        vpn.running = true;
        vpn.interface = Some(iface);
        vpn.address = Some(addr);
    }

    vpn
}

/// This machine's IPv4 addresses with their interface names, in interface order.
#[cfg(target_os = "linux")]
fn local_ipv4_addresses() -> Vec<(String, String)> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list that stays valid until the
    // freeifaddrs below. `ifa_addr` may be null, and is read as sockaddr_in only when its
    // family says it is one.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut next = list;
        while let Some(item) = next.as_ref() {
            next = item.ifa_next;
            if item.ifa_addr.is_null()
                || i32::from((*item.ifa_addr).sa_family) != libc::AF_INET
                || item.ifa_name.is_null()
            {
                continue;
            }
            let name = std::ffi::CStr::from_ptr(item.ifa_name).to_string_lossy();
            let addr = std::ptr::read_unaligned(item.ifa_addr.cast::<libc::sockaddr_in>());
            let ip = std::net::Ipv4Addr::from(u32::from_be(addr.sin_addr.s_addr));
            found.push((name.into_owned(), ip.to_string()));
        }
        libc::freeifaddrs(list);
    }
    found
}

/// The first address on a VPN interface.
fn pick_tunnel(addresses: Vec<(String, String)>) -> Option<(String, String)> {
    addresses.into_iter().find(|(name, _)| {
        ["tun", "wg", "tap"]
            .iter()
            .any(|kind| name.starts_with(kind))
    })
}

/// The first VPN address in `ip -j -4 addr show` output.
#[cfg(any(target_os = "windows", test))]
fn parse_ip_json_tunnel(json_text: &str) -> Option<(String, String)> {
    let interfaces: Vec<serde_json::Value> = serde_json::from_str(json_text).ok()?;
    let mut addresses = Vec::new();
    for iface in &interfaces {
        let name = iface.get("ifname").and_then(|v| v.as_str()).unwrap_or("");
        let infos = iface.get("addr_info").and_then(|v| v.as_array());
        for info in infos.into_iter().flatten() {
            if info.get("family").and_then(|v| v.as_str()) == Some("inet") {
                if let Some(local) = info.get("local").and_then(|v| v.as_str()) {
                    addresses.push((name.to_string(), local.to_string()));
                }
            }
        }
    }
    pick_tunnel(addresses)
}

fn str_list(val: Option<&toml::Value>) -> Vec<String> {
    val.and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

fn parse_positive_pid(val: Option<&toml::Value>) -> Option<u32> {
    let raw = val?.as_integer()?;
    if (1..=i32::MAX as i64).contains(&raw) {
        Some(raw as u32)
    } else {
        None
    }
}

pub fn pid_alive_local(pid: u32) -> bool {
    #[cfg(unix)]
    {
        if pid == 0 || pid > i32::MAX as u32 {
            return false;
        }
        // SAFETY: signal 0 sends nothing; kill only reports whether the process exists.
        let res = unsafe { libc::kill(pid as libc::pid_t, 0) };
        if res == 0 {
            return true;
        }
        matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EPERM)
        )
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn finds_the_vpn_address_in_ip_output() {
        let json = r#"[{"ifname":"lo","addr_info":[{"family":"inet","local":"127.0.0.1"}]},{},
            {"ifname":"eth0","addr_info":[{"family":"inet","local":"172.20.1.2"}]},
            {"ifname":"tun0","addr_info":[{"family":"inet","local":"10.10.14.7"}]}]"#;
        assert_eq!(
            parse_ip_json_tunnel(json),
            Some(("tun0".into(), "10.10.14.7".into()))
        );
        assert_eq!(parse_ip_json_tunnel("[]"), None);
        assert_eq!(parse_ip_json_tunnel("not json"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_interface_addresses_without_a_process() {
        assert!(local_ipv4_addresses().contains(&("lo".to_string(), "127.0.0.1".to_string())));
    }

    #[test]
    fn reads_full_pwn_broker_fixture() {
        let tmp = TempDir::new().unwrap();
        let opt = tmp.path().join("opt");
        let home = tmp.path().join("home");
        let box_dir = home.join("active").join("2026-12-17_htb_forest");
        let tgt_dir = box_dir.join("targets").join("dc01");
        fs::create_dir_all(opt.join("run").join("serve")).unwrap();
        fs::create_dir_all(opt.join("run").join("scans").join("box-1")).unwrap();
        fs::create_dir_all(opt.join("run").join("recordings")).unwrap();
        fs::create_dir_all(opt.join("tools").join("playbooks").join("02-enum")).unwrap();
        fs::create_dir_all(tgt_dir.join("upload")).unwrap();
        fs::write(tgt_dir.join("upload").join("winpeas.exe"), b"MZ").unwrap();

        fs::write(
            opt.join("run").join("open.toml"),
            format!(
                "schema = 1\nbox_id = \"box-1\"\nfolder = \"{}\"\npid = {}\n",
                box_dir.to_string_lossy().replace('\\', "/"),
                std::process::id()
            ),
        )
        .unwrap();

        // Fallback via run/box works cross-platform even on Windows tests where pid_alive_local is false
        fs::write(
            opt.join("run").join("box"),
            format!("{}\n", box_dir.to_string_lossy().replace('\\', "/")),
        )
        .unwrap();

        fs::write(
            box_dir.join("box.toml"),
            r#"
schema = 1
id = "box-1"
name = "forest"
platform = "htb"
os = "windows"
difficulty = "easy"
status = "active"
started = 2026-12-17T08:00:00Z
last_target = "dc01"
hosts = ["dc01"]
"#,
        )
        .unwrap();

        fs::write(
            tgt_dir.join("target.toml"),
            r#"
schema = 1
box_id = "box-1"
box = "forest"
name = "dc01"
ips = ["10.10.10.161"]
hostnames = ["forest.htb.local"]
scope = "external"
added = 2026-12-17T08:01:00Z
"#,
        )
        .unwrap();

        fs::write(
            box_dir.join("creds.toml"),
            r#"
schema = 1
box_id = "box-1"

[[cred]]
n = 1
username = "svc-alfresco"
domain = "htb.local"
secret = "s3rvice"
kind = "password"
found_on = "dc01"
works_on = ["dc01"]
note = "AS-REP"
"#,
        )
        .unwrap();

        fs::write(
            opt.join("tools").join("playbooks").join("02-enum").join("smb.md"),
            "{{{\nPlaybook: SMB Shares   02-enum/smb   2026.12.04\n```sh\nnxc smb <TargetIP> --shares\n```\n}}}\n",
        )
        .unwrap();

        let paths = BrokerPaths {
            opt: opt.clone(),
            home: home.clone(),
            wsl_distro: None,
            opt_posix: opt.to_string_lossy().replace('\\', "/"),
            home_posix: home.to_string_lossy().replace('\\', "/"),
        };

        let snap = read_snapshot(&paths, None, false, 1);
        assert!(snap.broker_available);
        assert_eq!(snap.active_box.as_ref().unwrap().name, "forest");
        assert_eq!(snap.targets.len(), 1);
        assert_eq!(snap.targets[0].ips, vec!["10.10.10.161"]);
        assert_eq!(snap.creds.len(), 1);
        assert_eq!(
            snap.creds[0].masked_label(),
            "#1 htb.local\\svc-alfresco [password]"
        );
        assert_eq!(snap.playbooks.len(), 1);
        assert_eq!(snap.playbooks[0].title, "SMB Shares");
    }
}
