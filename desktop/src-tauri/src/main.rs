// HomeTube desktop shell.
//
// Owns the backend process: spawns the Bun/Hono server on launch, captures
// its logs, exposes status/logs/start/stop to the UI, and guarantees the
// child dies with the app. The sidecar is resolved from (in order):
//   HOMETUBE_SERVER     - packaged server binary (bun build --compile)
//   HOMETUBE_SERVER_DIR - explicit server directory containing src/index.ts
//   <repo>/server       - dev checkout, run with bun from PATH or ~/.bun
//   <bundle>            - sidecar inside the app bundle (Contents/Resources)
//
// Port handling: if a HomeTube server already answers on the preferred port
// it is adopted (shown as "external", not killed); if some other process
// holds it, the next free port is used.
use serde::Serialize;
use serde_json::json;
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tauri::{Manager, State};

const MAX_LOG_LINES: usize = 1000;
const DEFAULT_PORT: u16 = 8000;
const PORT_SCAN_RANGE: u16 = 100;
const MAX_LOG_FILE_BYTES: u64 = 5 * 1024 * 1024;

#[derive(Clone)]
struct ServerState {
    child: Arc<Mutex<Option<Child>>>,
    logs: Arc<Mutex<Vec<String>>>,
    file: Arc<Mutex<Option<File>>>,
    log_path: Arc<Mutex<Option<PathBuf>>>,
    port: Arc<AtomicU16>,
    adopted: Arc<AtomicBool>,
    // Sidecar inside the app bundle (Contents/Resources on macOS), if present.
    bundled: Arc<Mutex<Option<PathBuf>>>,
}

impl Default for ServerState {
    fn default() -> Self {
        Self {
            child: Arc::new(Mutex::new(None)),
            logs: Arc::new(Mutex::new(Vec::new())),
            file: Arc::new(Mutex::new(None)),
            log_path: Arc::new(Mutex::new(None)),
            port: Arc::new(AtomicU16::new(DEFAULT_PORT)),
            adopted: Arc::new(AtomicBool::new(false)),
            bundled: Arc::new(Mutex::new(None)),
        }
    }
}

#[derive(Serialize)]
struct ToolStatus {
    ffmpeg: String,
    js_runtime: String,
    yt_dlp: String,
    yt_dlp_version: String,
}

#[derive(Serialize)]
struct ServerStatus {
    running: bool,
    healthy: bool,
    adopted: bool,
    port: u16,
    backend_found: bool,
    // External tools the backend found (ffmpeg / JS runtime); None while down.
    tools: Option<ToolStatus>,
}

fn preferred_port() -> u16 {
    env::var("HOMETUBE_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

// Storage: the shared config at ~/.config/hometube/config.json is the
// single source of truth for data_dir (same as paths.py / ht init), so the
// desktop app, the CLI, and a systemd server all agree.

fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn config_file() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".config").join("hometube").join("config.json"))
}

fn read_config() -> serde_json::Map<String, serde_json::Value> {
    config_file()
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

#[derive(Serialize)]
struct StorageInfo {
    configured: bool,
    config_path: String,
    data_dir: Option<String>,
    suggested_dir: String,
    db_exists: bool,
}

fn storage_info_of() -> StorageInfo {
    let config_path = config_file()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let data_dir = read_config()
        .get("data_dir")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from);
    let db_exists = data_dir
        .as_ref()
        .map(|d| PathBuf::from(d).join("db.sqlite").exists())
        .unwrap_or(false);
    let suggested_dir = home_dir()
        .map(|h| h.join("HomeTube").display().to_string())
        .unwrap_or_else(|| "HomeTube".into());
    StorageInfo {
        configured: data_dir.is_some(),
        config_path,
        suggested_dir,
        db_exists,
        data_dir,
    }
}

fn write_data_dir(dir: &str) -> Result<(), String> {
    let root = PathBuf::from(dir);
    fs::create_dir_all(root.join("downloads").join("videos"))
        .map_err(|e| format!("cannot create {dir}: {e}"))?;
    fs::create_dir_all(root.join("downloads").join("music"))
        .map_err(|e| format!("cannot create {dir}: {e}"))?;
    let cfg_file = config_file().ok_or("no home directory")?;
    cfg_file
        .parent()
        .map(|p| fs::create_dir_all(p))
        .transpose()
        .map_err(|e| e.to_string())?;
    let mut cfg = read_config();
    cfg.insert("data_dir".into(), json!(dir));
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(cfg)).unwrap();
    let tmp = cfg_file.with_extension("json.tmp");
    fs::write(&tmp, text).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &cfg_file).map_err(|e| e.to_string())?;
    Ok(())
}

fn log(state: &ServerState, line: impl Into<String>) {
    let line = line.into();
    println!("{line}"); // dev observability (pump() prefixes backend lines)
    if let Some(file) = state.file.lock().unwrap().as_mut() {
        let _ = writeln!(file, "{line}");
        let _ = file.flush();
    }
    let mut logs = state.logs.lock().unwrap();
    if logs.len() >= MAX_LOG_LINES {
        logs.remove(0);
    }
    logs.push(line);
}

/// Open (append) the rolling log file under the platform's app-log dir,
/// restarting it once it grows past MAX_LOG_FILE_BYTES.
fn open_log(state: &ServerState, dir: &PathBuf) {
    let _ = std::fs::create_dir_all(dir);
    let path = dir.join("hometube-desktop.log");
    if let Ok(meta) = path.metadata() {
        if meta.len() > MAX_LOG_FILE_BYTES {
            let _ = std::fs::remove_file(&path);
        }
    }
    if let Ok(file) = OpenOptions::new().create(true).append(true).open(&path) {
        *state.file.lock().unwrap() = Some(file);
        *state.log_path.lock().unwrap() = Some(path);
    }
}

/// Mirror the backend's output into the in-memory log (log() echoes).
fn pump(state: ServerState, reader: impl Read + Send + 'static) {
    thread::spawn(move || {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            log(&state, format!("[backend] {line}"));
        }
    });
}

fn server_dir() -> Option<PathBuf> {
    if let Ok(dir) = env::var("HOMETUBE_SERVER_DIR") {
        let p = PathBuf::from(dir);
        if p.join("src").join("index.ts").exists() {
            return Some(p);
        }
    }
    // Dev checkout: <repo>/desktop/src-tauri -> ../../server
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../server");
    if dev.join("src").join("index.ts").exists() {
        return Some(dev.canonicalize().unwrap_or(dev));
    }
    None
}

/// Locate bun for running the dev source checkout: PATH, then ~/.bun/bin;
/// falls back to a bare "bun" so the spawn error names it.
fn bun_exe() -> PathBuf {
    let name = if cfg!(windows) { "bun.exe" } else { "bun" };
    if let Ok(path) = env::var("PATH") {
        for dir in env::split_paths(&path) {
            let cand = dir.join(name);
            if cand.exists() {
                return cand;
            }
        }
    }
    if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
        let cand = PathBuf::from(home).join(".bun").join("bin").join(name);
        if cand.exists() {
            return cand;
        }
    }
    PathBuf::from(name)
}

/// Resolve the sidecar launch spec: (executable, args, working-dir). Order:
/// explicit HOMETUBE_SERVER binary, then the dev source checkout (wins over
/// the bundled copy so `tauri dev` runs code from the repo), then the sidecar
/// bundled in the app (which is the only candidate on a user machine).
/// Packaged binaries run with cwd = their own folder; a source checkout must
/// run with cwd=server so relative imports and node_modules resolve.
fn resolve_sidecar(state: &ServerState) -> Result<(PathBuf, Vec<String>, Option<PathBuf>), String> {
    if let Ok(bin) = env::var("HOMETUBE_SERVER") {
        let p = PathBuf::from(&bin);
        if !p.exists() {
            return Err(format!("HOMETUBE_SERVER not found: {bin}"));
        }
        let cwd = p.parent().map(|d| d.to_path_buf());
        return Ok((p, vec![], cwd));
    }
    if let Some(dir) = server_dir() {
        return Ok((bun_exe(), vec!["src/index.ts".into()], Some(dir)));
    }
    if let Some(p) = state.bundled.lock().unwrap().clone() {
        if p.exists() {
            ensure_executable(&p);
            let cwd = p.parent().map(|d| d.to_path_buf());
            return Ok((p, vec![], cwd));
        }
    }
    Err(String::from(
        "HomeTube server not found (set HOMETUBE_SERVER to a packaged binary, or HOMETUBE_SERVER_DIR to the directory containing src/index.ts)"))
}

/// Whether any sidecar (explicit binary, source server, or bundled copy)
/// can launch.
fn sidecar_available(state: &ServerState) -> bool {
    match env::var("HOMETUBE_SERVER") {
        Ok(bin) => PathBuf::from(bin).exists(),
        Err(_) => {
            server_dir().is_some()
                || state
                    .bundled
                    .lock()
                    .unwrap()
                    .as_ref()
                    .map(|p| p.exists())
                    .unwrap_or(false)
        }
    }
}

/// Bundled resources can lose the executable bit during packaging; restore it
/// before spawning (no-op on Windows, where extension decides executability).
#[cfg(unix)]
fn ensure_executable(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(md) = fs::metadata(path) {
        if md.permissions().mode() & 0o111 == 0 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
        }
    }
}

#[cfg(windows)]
fn ensure_executable(_path: &Path) {}

/// Locate the sidecar inside the app bundle: Resources/hometube-server/ holds
/// the bun-compiled binary (server/dist maps there), as
/// hometube-server(.exe).
fn bundled_sidecar(app: &tauri::AppHandle) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        "hometube-server/hometube-server.exe"
    } else {
        "hometube-server/hometube-server"
    };
    app.path()
        .resolve(exe, tauri::path::BaseDirectory::Resource)
        .ok()
        .filter(|p| p.exists())
}

/// Fetch + parse /api/status from the backend on this port (raw HTTP GET;
/// avoids pulling an HTTP client into the shell).
fn fetch_status_json(port: u16) -> Option<serde_json::Value> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream.set_read_timeout(Some(Duration::from_millis(750))).ok()?;
    stream
        .write_all(b"GET /api/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .ok()?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf).ok()?;
    serde_json::from_str(buf.split("\r\n\r\n").nth(1)?).ok()
}

/// True when a HomeTube /api/status answers on this port (raw HTTP GET;
/// avoids pulling an HTTP client into the shell for one probe).
fn probe_backend(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(750)));
    let _ = stream.write_all(
        b"GET /api/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n",
    );
    let mut buf = String::new();
    stream.read_to_string(&mut buf).is_ok() && buf.contains("\"status\":\"ok\"")
}

/// True when something accepts TCP on this port. A bind-based test is
/// unreliable here: both uvicorn and many dev servers set SO_REUSEADDR,
/// which lets a localhost bind "succeed" against an existing wildcard
/// listener while real clients would still collide.
fn port_in_use(port: u16) -> bool {
    TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        Duration::from_millis(200),
    )
    .is_ok()
}

/// Decide the port before spawning: adopt a running HomeTube, or fall back
/// to the next free port. Returns (port, adopted).
fn resolve_port(preferred: u16) -> Result<(u16, bool), String> {
    let end = preferred.saturating_add(PORT_SCAN_RANGE);
    for port in preferred..end {
        if probe_backend(port) {
            return Ok((port, true));
        }
        if !port_in_use(port) {
            return Ok((port, false));
        }
    }
    Err(format!("no free port in {preferred}..{end}"))
}

fn spawn_server(state: &ServerState) -> Result<(), String> {
    {
        let guard = state.child.lock().unwrap();
        if guard.is_some() {
            return Ok(()); // already running
        }
    }
    let (exe, args, cwd) = resolve_sidecar(state)?;
    let port = state.port.load(Ordering::SeqCst);
    // paths.py reads the same config.json, but pass DATA_DIR explicitly:
    // it beats a relative "data" resolved against the sidecar's cwd.
    let data_dir = read_config()
        .get("data_dir")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from);

    let mut cmd = Command::new(&exe);
    if let Some(dir) = &cwd {
        cmd.current_dir(dir);
    }
    cmd.args(&args)
        .env("PORT", port.to_string())
        // The backend exits itself if this shell dies (covers hard kills;
        // ExitRequested below covers clean shutdowns).
        .env("HOMETUBE_WATCH_PARENT", "1");
    if let Some(dir) = &data_dir {
        cmd.env("DATA_DIR", dir);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: the sidecar is a console binary, so without this
        // Windows pops a terminal window that the user can only close by
        // killing the server. Piped stdout/stderr below still capture logs.
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn {}: {e}", exe.display()))?;

    log(
        state,
        format!(
            "[desktop] spawned backend on :{port} (data: {}): {} {:?}",
            data_dir.as_deref().unwrap_or("default"),
            exe.display(),
            args
        ),
    );
    if let Some(stdout) = child.stdout.take() {
        pump(state.clone(), stdout);
    }
    if let Some(stderr) = child.stderr.take() {
        pump(state.clone(), stderr);
    }
    *state.child.lock().unwrap() = Some(child);
    Ok(())
}

fn healthy(state: &ServerState) -> bool {
    TcpStream::connect(("127.0.0.1", state.port.load(Ordering::SeqCst))).is_ok()
}

fn kill_server(state: &ServerState) {
    let mut guard = state.child.lock().unwrap();
    if let Some(mut child) = guard.take() {
        let _ = child.kill();
        let _ = child.wait();
        log(state, "[desktop] backend stopped");
    }
    state.adopted.store(false, Ordering::SeqCst);
}

fn status_of(state: &ServerState) -> ServerStatus {
    // Reap the child if it exited on its own so `running` stays truthful.
    let mut guard = state.child.lock().unwrap();
    if let Some(child) = guard.as_mut() {
        if let Ok(Some(_)) = child.try_wait() {
            *guard = None;
        }
    }
    let adopted = state.adopted.load(Ordering::SeqCst)
        // Dropped adoption if the adopted server itself went away.
        && healthy(state);
    let running = guard.is_some() || adopted;
    drop(guard);
    let healthy = healthy(state);
    let tools = healthy
        .then(|| {
            fetch_status_json(state.port.load(Ordering::SeqCst))
                .and_then(|v| v.get("tools").cloned())
                .map(|t| ToolStatus {
                    ffmpeg: t.get("ffmpeg").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
                    js_runtime: t.get("js_runtime").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
                    yt_dlp: t.get("yt_dlp").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
                    yt_dlp_version: t.get("yt_dlp_version").and_then(|s| s.as_str()).unwrap_or_default().to_string(),
                })
        })
        .flatten();
    ServerStatus {
        running,
        healthy,
        adopted,
        port: state.port.load(Ordering::SeqCst),
        backend_found: sidecar_available(state),
        tools,
    }
}

#[tauri::command]
fn server_status(state: State<ServerState>) -> ServerStatus {
    status_of(&state)
}

#[tauri::command]
fn server_logs(state: State<ServerState>, tail: Option<usize>) -> Vec<String> {
    let logs = state.logs.lock().unwrap();
    let n = tail.unwrap_or(200).min(logs.len());
    logs[logs.len() - n..].to_vec()
}

#[tauri::command]
fn server_log_path(state: State<ServerState>) -> Option<String> {
    state
        .log_path
        .lock()
        .unwrap()
        .as_ref()
        .map(|p| p.display().to_string())
}

/// Desktop UI (webview) log lines. The Vue app (src/logger.js) forwards
/// uncaught errors, unhandled rejections, Vue component errors, and
/// console.error/warn here so they land in the same ring buffer and rolling
/// log file as [backend]/[desktop] lines — client-side bugs become
/// diagnosable from hometube-desktop.log alone, without DevTools.
#[tauri::command]
fn ui_log(state: State<ServerState>, level: String, message: String) {
    let level = level.trim();
    if level.is_empty() {
        log(&state, format!("[ui] {message}"));
    } else {
        log(&state, format!("[ui:{level}] {message}"));
    }
}

#[tauri::command]
fn server_start(state: State<ServerState>) -> Result<ServerStatus, String> {
    if status_of(&state).running {
        return Ok(status_of(&state));
    }
    let (port, adopted) = resolve_port(preferred_port())?;
    state.port.store(port, Ordering::SeqCst);
    state.adopted.store(adopted, Ordering::SeqCst);
    if adopted {
        log(
            &state,
            format!("[desktop] adopting HomeTube already running on :{port} (external)"),
        );
    } else {
        spawn_server(&state)?;
    }
    Ok(status_of(&state))
}

#[tauri::command]
fn server_stop(state: State<ServerState>) -> Result<(), String> {
    let child_running = state.child.lock().unwrap().is_some();
    if !child_running && state.adopted.load(Ordering::SeqCst) {
        return Err(
            "that server was started outside HomeTube Desktop; stop it where it runs".into(),
        );
    }
    kill_server(&state);
    Ok(())
}

#[tauri::command]
fn storage_info() -> StorageInfo {
    storage_info_of()
}

// Launch-at-login (Settings ▸ Preferences); a LaunchAgent on macOS.
#[tauri::command]
fn autostart_get(app: tauri::AppHandle) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

#[tauri::command]
fn autostart_set(app: tauri::AppHandle, enabled: bool) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt;
    let m = app.autolaunch();
    if enabled {
        m.enable()
    } else {
        m.disable()
    }
    .map_err(|e| e.to_string())
}

/// Point the library at a new folder and restart the server so it picks it
/// up. The adopted (external) server is not ours to restart.
#[tauri::command]
fn set_data_dir(state: State<ServerState>, dir: String) -> Result<StorageInfo, String> {
    write_data_dir(&dir)?;
    log(&state, format!("[desktop] data dir set to {dir}"));
    let child_running = state.child.lock().unwrap().is_some();
    if child_running {
        kill_server(&state);
        // Reuse the current port: it was chosen for this child and just
        // died with it, so resolve_port could only wander (or wrongly
        // adopt some other instance).
        spawn_server(&state)?;
    } else if state.adopted.load(Ordering::SeqCst) {
        log(
            &state,
            "[desktop] external server keeps its previous data dir until restarted",
        );
    }
    Ok(storage_info_of())
}

// ---------------------------------------------------------------------------
// Export: copy library files to a user-picked folder under their real names
// ---------------------------------------------------------------------------

/// One export request. Source resolution mirrors the server's file route:
/// stored filename first, then an imported `file://` url, then a glob of the
/// downloads dir by extractor video id (files can exist under a name the DB
/// row never recorded). `name` is the destination file name
/// ("Artist - Title.mp3"), built and deduped by the UI.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportItem {
    kind: String, // downloads subdir: "music" | "videos"
    filename: Option<String>,
    url: Option<String>,
    video_id: Option<String>,
    name: String,
}

#[derive(Serialize)]
struct ExportSummary {
    copied: usize,
    failed: Vec<String>,
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn resolve_export_src(dl: &Path, item: &ExportItem) -> Option<PathBuf> {
    if let Some(f) = item.filename.as_deref().filter(|s| !s.is_empty()) {
        let p = dl.join(f);
        if p.is_file() {
            return Some(p);
        }
        let abs = PathBuf::from(f);
        if abs.is_file() {
            return Some(abs);
        }
    }
    if let Some(rest) = item
        .url
        .as_deref()
        .filter(|u| u.starts_with("file://"))
        .map(|u| &u[7..])
    {
        for cand in [
            dl.join(rest),
            PathBuf::from(rest),
            dl.join(percent_decode(rest)),
            PathBuf::from(percent_decode(rest)),
        ] {
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    let needle = item.video_id.as_deref().filter(|s| !s.is_empty())?;
    let rd = fs::read_dir(dl).ok()?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.file_name()
                .map(|n| n.to_string_lossy().contains(needle))
                .unwrap_or(false)
        {
            return Some(p);
        }
    }
    None
}

/// Never overwrite: "Song.mp3" collides into "Song (2).mp3", "Song (3).mp3"…
fn unique_target(dest: &Path, name: &str) -> PathBuf {
    let first = dest.join(name);
    if !first.exists() {
        return first;
    }
    let stem = first
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "track".into());
    let ext = first.extension().map(|s| s.to_string_lossy().to_string());
    for n in 2..1000 {
        let cand = match &ext {
            Some(e) => dest.join(format!("{stem} ({n}).{e}")),
            None => dest.join(format!("{stem} ({n})")),
        };
        if !cand.exists() {
            return cand;
        }
    }
    first
}

#[tauri::command]
fn export_items(dest_dir: String, items: Vec<ExportItem>) -> Result<ExportSummary, String> {
    // Same source of truth the server runs on (config.json data_dir; the
    // shell itself spawns the sidecar with DATA_DIR pointed there).
    let data_dir = read_config()
        .get("data_dir")
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or("no data_dir configured")?;
    let downloads = PathBuf::from(data_dir).join("downloads");
    let dest = PathBuf::from(&dest_dir);
    fs::create_dir_all(&dest).map_err(|e| format!("cannot create {dest_dir}: {e}"))?;
    let mut copied = 0;
    let mut failed = Vec::new();
    for item in &items {
        let kind = if item.kind == "videos" { "videos" } else { "music" };
        let Some(src) = resolve_export_src(&downloads.join(kind), item) else {
            failed.push(item.name.clone());
            continue;
        };
        let target = unique_target(&dest, &item.name);
        match fs::copy(&src, &target) {
            Ok(_) => copied += 1,
            Err(_) => failed.push(item.name.clone()),
        }
    }
    Ok(ExportSummary { copied, failed })
}

fn main() {
    let state = ServerState::default();
    let setup_state = state.clone();

    tauri::Builder::default()
        // Folder picker for the storage onboarding (dialog:default capability).
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        // One shell = one server. A second launch focuses this window; a
        // duplicate uvicorn would only fight over the port and SQLite.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            server_status,
            server_logs,
            server_log_path,
            ui_log,
            server_start,
            server_stop,
            storage_info,
            set_data_dir,
            export_items,
            autostart_get,
            autostart_set
        ])
        .on_window_event(|window, event| {
            // Closing the window keeps the server running; the tray (or
            // dock Reopen) brings it back, Quit stops everything.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .setup(move |app| {
            // Persist logs under the platform app-log dir (~/Library/Logs on
            // macOS, %APPDATA%/…/logs on Windows, ~/.local/share/… on Linux).
            if let Ok(dir) = app.path().app_log_dir() {
                open_log(&setup_state, &dir);
            }
            // Native menu bar: standard app/edit/window items (⌘C/⌘V in text
            // fields, ⌘W, etc.) plus ⌘, jumping to the in-app Settings pane.
            let settings_item =
                tauri::menu::MenuItem::with_id(app, "settings", "Settings…", true, Some("CmdOrCtrl:,"))?;
            let app_submenu = tauri::menu::SubmenuBuilder::new(app, "HomeTube")
                .about(None)
                .separator()
                .item(&settings_item)
                .separator()
                .services()
                .hide()
                .hide_others()
                .show_all()
                .separator()
                .quit()
                .build()?;
            let edit_submenu = tauri::menu::SubmenuBuilder::new(app, "Edit")
                .undo()
                .redo()
                .separator()
                .cut()
                .copy()
                .paste()
                .select_all()
                .build()?;
            let playpause_item = tauri::menu::MenuItem::with_id(
                app,
                "playpause",
                "Play/Pause",
                true,
                Some("CmdOrCtrl+P"),
            )?;
            let prev_item = tauri::menu::MenuItem::with_id(
                app,
                "prev",
                "Previous",
                true,
                Some("CmdOrCtrl+Alt+Left"),
            )?;
            let next_item = tauri::menu::MenuItem::with_id(
                app,
                "next",
                "Next",
                true,
                Some("CmdOrCtrl+Alt+Right"),
            )?;
            let playback_submenu = tauri::menu::SubmenuBuilder::new(app, "Playback")
                .item(&playpause_item)
                .item(&prev_item)
                .item(&next_item)
                .build()?;
            let window_submenu = tauri::menu::SubmenuBuilder::new(app, "Window")
                .minimize()
                .maximize()
                .separator()
                .close_window()
                .build()?;
            let main_menu = tauri::menu::MenuBuilder::new(app)
                .item(&app_submenu)
                .item(&edit_submenu)
                .item(&playback_submenu)
                .item(&window_submenu)
                .build()?;
            app.set_menu(main_menu)?;
            app.on_menu_event(|app, event| match event.id().as_ref() {
                "settings" => {
                    if let Some(window) = app.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                    let _ = tauri::Emitter::emit(app, "menu-settings", ());
                }
                "playpause" | "next" | "prev" => {
                    let _ = tauri::Emitter::emit(app, "menu-player", event.id().as_ref());
                }
                _ => {}
            });
            // Tray: Open restores the window, Quit ends the app (which
            // kills the server via ExitRequested).
            let open_item = tauri::menu::MenuItem::with_id(app, "open", "Open HomeTube", true, None::<&str>)?;
            let quit_item = tauri::menu::MenuItem::with_id(app, "quit", "Quit HomeTube", true, None::<&str>)?;
            let tray_menu = tauri::menu::Menu::with_items(app, &[&open_item, &quit_item])?;
            // Menu-bar glyph derived from mobile/assets/foreground-icon.png:
            // a black silhouette (rendered as a template so macOS tints it
            // for light/dark menu bars) with a brand-gradient fallback for
            // platforms without template support.
            #[cfg(target_os = "macos")]
            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-icon.png"))?;
            #[cfg(not(target_os = "macos"))]
            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-icon-color.png"))?;
            tauri::tray::TrayIconBuilder::with_id("main-tray")
                .tooltip("HomeTube")
                .icon(tray_icon)
                .icon_as_template(cfg!(target_os = "macos"))
                .menu(&tray_menu)
                .show_menu_on_left_click(true)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open" => {
                        if let Some(window) = app.get_webview_window("main") {
                            let _ = window.show();
                            let _ = window.unminimize();
                            let _ = window.set_focus();
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            // Register the bundled sidecar (packaged installs; absent in dev).
            *setup_state.bundled.lock().unwrap() = bundled_sidecar(&app.handle().clone());
            if let Some(p) = setup_state.bundled.lock().unwrap().as_ref() {
                log(&setup_state, format!("[desktop] bundled sidecar: {}", p.display()));
            }
            // Auto-start (or adopt) the backend; the UI polls server_status.
            let (port, adopted) = resolve_port(preferred_port()).unwrap_or_else(|e| {
                eprintln!("[desktop] {e}");
                (preferred_port(), false)
            });
            setup_state.port.store(port, Ordering::SeqCst);
            setup_state.adopted.store(adopted, Ordering::SeqCst);
            if adopted {
                log(
                    &setup_state,
                    format!("[desktop] adopting HomeTube already running on :{port} (external)"),
                );
            } else if let Err(e) = spawn_server(&setup_state) {
                eprintln!("[desktop] {e}");
                log(&setup_state, format!("[desktop] {e}"));
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building HomeTube desktop")
        .run(|app_handle, event| {
            match event {
                // Clean shutdown: kill the sidecar here. Hard kills (SIGKILL)
                // are covered by HOMETUBE_WATCH_PARENT on Unix; Windows needs
                // Job Objects (M1).
                tauri::RunEvent::ExitRequested { .. } => {
                    kill_server(&app_handle.state::<ServerState>());
                }
                // macOS: reopening from the Dock after the window closed.
                // (Reopen is a macOS-only RunEvent variant.)
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. } => {
                    if let Some(window) = app_handle.get_webview_window("main") {
                        let _ = window.show();
                        let _ = window.set_focus();
                    }
                }
                _ => {}
            }
        });
}
