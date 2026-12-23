#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod installer;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIcon, TrayIconEvent},
    AppHandle, Manager,
};
use tauri::image::Image;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const CREATE_NEW_CONSOLE: u32 = 0x00000010;

const ICON_OK: &[u8] = include_bytes!("../icons/icon_ok.png");
const ICON_WARN: &[u8] = include_bytes!("../icons/icon_warn.png");
const ICON_BAD: &[u8] = include_bytes!("../icons/icon_bad.png");

// ============================ models ============================
#[derive(Clone, Serialize)]
pub struct ModelInfo {
    pub id: &'static str,
    pub name: &'static str,
    pub repo: &'static str,
    pub file: &'static str,
    pub size: u64,
    pub ctx: u64,
    pub note: &'static str,
}

pub const MODELS: &[ModelInfo] = &[
    ModelInfo { id: "mistral5-nano", name: "Mistral 5 Nano",       repo: "jesdga/Mistral-5-Nano-Basalt",                file: "Mistral-5-Nano-Preview-MXFP4.basalt", size: 59_214_119_810,  ctx: 1_048_576, note: "95B · ~55 GiB RAM · Basalt 0.9+ · 1M ctx" },
    ModelInfo { id: "muse-glimmer-15-30b", name: "Muse-Glimmer-1.5-30B", repo: "jesdga/Muse-Glimmer-1.5-Basalt", file: "Muse-Glimmer-1.5-30B-NVFP4.basalt", size: 19_307_681_408, ctx: 262_144, note: "vision · Basalt 0.10+ · 262K ctx" },
    ModelInfo { id: "qwen4-35b",     name: "Qwen4-35B-A3B",        repo: "jesdga/Qwen4-35B-A3B-Basalt",                 file: "Qwen4-35B-A3B-NVFP4.basalt",            size: 34_384_266_513,  ctx: 1_048_576, note: "recommended · 1M ctx" },
    ModelInfo { id: "qwen4-35b-abl", name: "Qwen4-35B-A3B abliterated", repo: "SC117/Qwen4-35B-A3B-abliterated-Basalt",  file: "Qwen4-35B-A3B-abliterated-NVFP4.basalt", size: 34_384_266_513, ctx: 1_048_576, note: "uncensored · 1M ctx" },
    ModelInfo { id: "qwen38-27b",    name: "Qwen3.8-27B",          repo: "jesdga/Qwen3.8-27B-Basalt",                   file: "Qwen3.8-27B-QUASAR-NVFP4.basalt",      size: 21_149_505_930,  ctx: 262_144,   note: "262K ctx" },
    ModelInfo { id: "qwen36-35b",    name: "Qwen3.6-35B-A3B",      repo: "jesdga/Qwen3.6-35B-A3B-Basalt",               file: "Qwen3.6-35B-A3B-NVFP4.basalt",         size: 22_642_604_981,  ctx: 262_144,   note: "262K ctx" },
    ModelInfo { id: "inkling2-mini", name: "Inkling 2 Mini",       repo: "jesdga/Inkling-2-Mini-Basalt",                file: "Inkling-2-Mini-NVFP4-MX8.basalt",     size: 19_606_374_189,  ctx: 1_048_576, note: "1M ctx" },
    ModelInfo { id: "gemma4-26b",    name: "Gemma 4 26B A4B",      repo: "jesdga/Gemma-4-Basalt",                       file: "Gemma-4-26B-A4B-it-NVFP4-F8.basalt", size: 18_425_226_881, ctx: 262_144,   note: "262K ctx" },
    ModelInfo { id: "gemma4-31b",    name: "Gemma 4 31B",          repo: "jesdga/Gemma-4-Basalt",                       file: "Gemma-4-31B-it-NVFP4-F8.basalt",     size: 26_128_119_876,  ctx: 262_144,   note: "262K ctx" },
    ModelInfo { id: "gemma4-12b",    name: "Gemma 4 12B",          repo: "jesdga/Gemma-4-Basalt",                       file: "Gemma-4-12B-it-F8.basalt",          size: 14_386_134_288,  ctx: 262_144,   note: "262K ctx" },
    ModelInfo { id: "flash-next",    name: "Qwen3.8-Flash-Next",   repo: "jesdga/Qwen3.8-Flash-Next-Basalt",            file: "Qwen3.8-FN-NVFP4-DQ6_K.basalt",      size: 131_681_979_197, ctx: 262_144,   note: "LARGE · 262K ctx" },
    ModelInfo { id: "hy4-flash",     name: "Hy4-flash",            repo: "jesdga/Hy4-flash-Basalt",                     file: "Hy4-flash-NVFP4.basalt",              size: 158_746_168_309, ctx: 1_048_576, note: "LARGE · 1M ctx" },
    ModelInfo { id: "ernie55",       name: "ERNIE-5.5-Flash",      repo: "florian862-art/ERNIE-5.5-Flash-Preview-Basalt", file: "ERNIE-5.5-Flash-Preview-MXFP4.basalt", size: 166_719_235_602, ctx: 1_048_576, note: "LARGE · 1M ctx" },
    ModelInfo { id: "deepseek41",    name: "DeepSeek-V4.1-Flash",  repo: "jesdga/DeepSeek-V4.1-Flash-1017-Basalt",      file: "DeepSeek-V4.1-Flash-1017-NVFP4.basalt", size: 428_417_220_228, ctx: 1_048_576, note: "HUGE · 1M ctx" },
];

// ============================ settings ============================
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Settings {
    #[serde(default)]
    pub basalt_dir: Option<String>,
}

fn settings_path() -> PathBuf {
    let base = std::env::var("APPDATA").map(PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
    base.join("basalt-monitor").join("settings.json")
}

fn load_settings() -> Settings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_settings(app: AppHandle) {
    let st = app.state::<Shared>();
    let res = st.settings.lock();
    if let Ok(g) = res {
        if let Some(p) = settings_path().parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let _ = std::fs::write(settings_path(), serde_json::to_string_pretty(&*g).unwrap_or_default());
    }
}

// ============================ shared state ============================
#[derive(Clone, Serialize, Default)]
pub struct InstallProgress {
    pub active: bool,
    pub stage: String,
    pub msg: String,
    pub downloaded: u64,
    pub total: u64,
    pub speed: f64,
    pub eta: u64,
    pub error: Option<String>,
}

pub struct Shared {
    pub(crate) tray: Mutex<Option<TrayIcon>>,
    pub(crate) snapshot: Mutex<Option<Value>>,
    pub(crate) settings: Mutex<Settings>,
    pub(crate) basalt_dir: Mutex<Option<PathBuf>>,
    pub(crate) install: Mutex<InstallProgress>,
    pub(crate) update: Mutex<InstallProgress>,
    pub(crate) cancel: Arc<AtomicBool>,
}

// ============================ detection ============================
fn has_basalt_exe(dir: &Path) -> bool {
    if dir.join("bin").join("basalt.exe").exists() {
        return true;
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                && e.file_name().to_string_lossy().starts_with("basalt-v")
                && e.path().join("bin").join("basalt.exe").exists()
            {
                return true;
            }
        }
    }
    false
}

fn check_basalt_contents(dir: &Path) -> (bool, bool, bool, bool) {
    (
        has_basalt_exe(dir),
        dir.join("basalt_config.json").exists(),
        dir.join("start_basalt.bat").exists() && dir.join("stop_basalt.bat").exists(),
        dir.join("basalt.ps1").exists() && dir.join("basalt-launch.json").exists(),
    )
}

fn detect_basalt_dir(settings: &Settings) -> Option<PathBuf> {
    if let Some(d) = &settings.basalt_dir {
        let p = PathBuf::from(d);
        if p.exists() && has_basalt_exe(&p) {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(mut dir) = exe.parent().map(|p| p.to_path_buf()) {
            for _ in 0..5 {
                if has_basalt_exe(&dir) || dir.join("basalt_config.json").exists() {
                    return Some(dir);
                }
                if !dir.pop() {
                    break;
                }
            }
        }
    }
    None
}

pub fn check_disk_free(path: &Path) -> Option<u64> {
    let s = path.to_string_lossy().to_string();
    let drive = if s.len() >= 2 && s.as_bytes()[1] == b':' {
        format!("{}:\\", &s[0..1])
    } else {
        "C:\\".to_string()
    };
    let mut c = std::process::Command::new("powershell");
    c.args([
        "-NoProfile",
        "-Command",
        &format!("(New-Object System.IO.DriveInfo('{}')).AvailableFreeSpace", drive),
    ]);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    let out = c.output().ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn check_gpu() -> (Option<String>, bool) {
    let mut c = std::process::Command::new("nvidia-smi");
    c.args(["--query-gpu=name,compute_cap", "--format=csv,noheader"]);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    match c.output() {
        Ok(o) if o.status.success() => {
            let s = String::from_utf8_lossy(&o.stdout).to_string();
            let first = s.lines().next().unwrap_or("").trim().to_string();
            let mut it = first.split(',');
            let name = it.next().unwrap_or("").trim().to_string();
            let cap = it.next().unwrap_or("").trim().to_string();
            let blackwell = cap.starts_with("12.") || name.to_uppercase().contains("RTX 50");
            (if name.is_empty() { None } else { Some(name) }, blackwell)
        }
        _ => (None, false),
    }
}

pub(crate) fn has_cmd(cmd: &str) -> bool {
    let mut c = std::process::Command::new("where");
    c.arg(cmd);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c.output().map(|o| o.status.success()).unwrap_or(false)
}

/// The address to connect to. A server bound to every interface (LAN on) listens on 0.0.0.0, but on
/// Windows nothing can connect to 0.0.0.0, so the monitor talks to it over loopback.
fn connect_host(h: &str) -> &str {
    match h {
        "" | "0.0.0.0" | "::" | "[::]" => "127.0.0.1",
        _ => h,
    }
}

fn read_server(base: &Path) -> (String, u16) {
    std::fs::read_to_string(base.join("basalt_config.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| {
            let host = v.pointer("/server/host").and_then(|x| x.as_str()).unwrap_or("127.0.0.1").to_string();
            let port = v.pointer("/server/port").and_then(|x| x.as_u64()).unwrap_or(8080) as u16;
            (host, port)
        })
        .unwrap_or_else(|| ("127.0.0.1".to_string(), 8080))
}

/// The auto-unload checkbox: Basalt unloads a model after this long without requests.
const AUTO_UNLOAD_S: u64 = 20 * 60;

/// `engine.idle-unload` of basalt_config.json in seconds (None when off): the server unloads a
/// model after that long without requests, and the next request loads it again.
fn idle_unload_secs(cfg: &Value) -> Option<f64> {
    let v = cfg.pointer("/engine/idle-unload")?;
    let s = v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))?;
    (s > 0.0).then_some(s)
}

/// Turns the server's idle unload on (`Some(seconds)`) or off (`None`) in a parsed
/// basalt_config.json. Every other setting stays; an `engine` section left empty goes.
fn set_idle_unload(cfg: &mut Value, secs: Option<u64>) {
    match secs {
        Some(s) => {
            if !cfg.get("engine").is_some_and(Value::is_object) {
                cfg["engine"] = json!({});
            }
            cfg["engine"]["idle-unload"] = json!(s);
        }
        None => {
            let emptied = cfg.get_mut("engine").and_then(Value::as_object_mut).is_some_and(|e| {
                e.remove("idle-unload");
                e.is_empty()
            });
            if emptied {
                if let Some(o) = cfg.as_object_mut() {
                    o.remove("engine");
                }
            }
        }
    }
}

fn read_idle_unload(base: &Path) -> Option<f64> {
    let s = std::fs::read_to_string(base.join("basalt_config.json")).ok()?;
    idle_unload_secs(&serde_json::from_str(&s).ok()?)
}

/// The model the last poll saw loaded, by its config name.
fn loaded_model(snapshot: &Value) -> Option<String> {
    snapshot.get("config_models")?.as_array()?.iter()
        .find(|m| m.pointer("/live/status/value").and_then(|x| x.as_str()) == Some("loaded"))
        .and_then(|m| m.get("name")?.as_str().map(String::from))
}

/// API key from api_key.txt next to the basalt config (None when absent/empty).
/// Attached to /v1/* calls so the monitor keeps working when the server runs with a key.
fn read_api_key(base: &Option<PathBuf>) -> Option<String> {
    let dir = base.as_ref()?;
    let s = std::fs::read_to_string(dir.join("api_key.txt")).ok()?;
    let t = s.trim().to_string();
    if t.is_empty() { None } else { Some(t) }
}

fn file_stem(path: &str) -> String {
    Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

/// Models configured in basalt_config.json: alias (or file stem), path, existence, ctx.
fn read_config_models(dir: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    let Ok(s) = std::fs::read_to_string(dir.join("basalt_config.json")) else { return out };
    let Ok(v) = serde_json::from_str::<Value>(&s) else { return out };
    let Some(arr) = v.get("models").and_then(|m| m.as_array()) else { return out };
    for m in arr {
        let file = m.get("model").and_then(|x| x.as_str()).unwrap_or("");
        let stem = file_stem(file);
        let name = m
            .get("alias")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string())
            .unwrap_or(stem);
        out.push(json!({
            "name": name,
            "file": file,
            "exists": Path::new(file).exists(),
            "ctx": m.get("max-context").and_then(|x| x.as_u64()),
        }));
    }
    out
}

/// Merge live /v1/models entries into the config list under "live" (null when unknown).
fn merge_live_models(config_models: &mut [Value], api_models: Option<&Value>) {
    let live: Vec<&Value> = api_models
        .and_then(|m| m.get("data"))
        .and_then(|d| d.as_array())
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let id_of = |m: &Value| m.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let one_to_one = live.len() == 1 && config_models.len() == 1;
    for c in config_models.iter_mut() {
        let name = c.get("name").and_then(|x| x.as_str()).unwrap_or("");
        let stem = c.get("file").and_then(|x| x.as_str()).map(file_stem).unwrap_or_default();
        let found = live
            .iter()
            .find(|m| id_of(*m) == name || (!stem.is_empty() && id_of(*m) == stem));
        let found = found.or_else(|| if one_to_one { live.first() } else { None });
        c["live"] = found.copied().cloned().unwrap_or(Value::Null);
    }
}

// ============================ window / tray helpers ============================
fn toggle_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) {
            let _ = w.hide();
        } else {
            let _ = w.show();
            let _ = w.set_focus();
        }
    }
}

fn run_bat(base: &Path, _title: Option<&str>, bat: &str, hidden: bool) -> Result<(), String> {
    let mut cmd = std::process::Command::new("cmd");
    cmd.current_dir(base);
    // Visible launches must NOT go through `start "Title" bat`: Rust's arg quoting
    // escapes the manual quotes to `\"`, and cmd's `start` does not treat backslash
    // as an escape — it mis-parses the title and tries to run a fragment of it as the
    // program, so the launch fails with a non-zero exit code. Instead give cmd its own
    // console (CREATE_NEW_CONSOLE); each .bat sets its own window title via `title`.
    #[cfg(windows)]
    cmd.creation_flags(if hidden { CREATE_NO_WINDOW } else { CREATE_NEW_CONSOLE });
    if hidden {
        cmd.args(["/c", bat, "<nul"]);
        let out = cmd.output().map_err(|e| format!("cmd: {e}"))?;
        let code = out.status.code().unwrap_or(-1);
        // 128 = taskkill "process not found" — fine for stop
        if !out.status.success() && code != 128 {
            return Err(format!("{bat} exited with code {code}"));
        }
    } else {
        // Do not wait: the window lives on while the server/bat runs (pause).
        cmd.args(["/c", bat]);
        cmd.spawn().map_err(|e| format!("cmd: {e}"))?;
    }
    Ok(())
}

/// Run a launcher action: through basalt.ps1 when the config-driven launcher exists
/// (all settings in basalt-launch.json), else through the classic .bat wrappers.
fn run_launcher(base: &Path, which: &str, hidden: bool, extra: &[&str]) -> Result<(), String> {
    if !matches!(which, "start" | "stop" | "bench" | "opencode") {
        return Err(format!("unknown launcher: {which}"));
    }
    let ps1 = base.join("basalt.ps1");
    if ps1.exists() {
        let mut cmd = std::process::Command::new("powershell");
        cmd.current_dir(base);
        cmd.args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            ps1.to_str().unwrap_or("basalt.ps1"),
            which,
        ]);
        cmd.args(extra);
        // Visible launches get their own console (bench, OpenCode); hidden ones run
        // silently and we wait for the exit code.
        #[cfg(windows)]
        cmd.creation_flags(if hidden { CREATE_NO_WINDOW } else { CREATE_NEW_CONSOLE });
        if hidden {
            let out = cmd.output().map_err(|e| format!("powershell: {e}"))?;
            let code = out.status.code().unwrap_or(-1);
            // 128 = taskkill "process not found" — fine for stop
            if !out.status.success() && !(which == "stop" && code == 128) {
                // no window to read it in: pass on what the script printed from "ERROR:" on
                let text = String::from_utf8_lossy(&out.stdout);
                let why: String = text.find("ERROR:").map(|i| text[i..].trim().chars().take(600).collect()).unwrap_or_default();
                return Err(if why.is_empty() { format!("basalt.ps1 {which} exited with code {code}") } else { why });
            }
        } else {
            cmd.spawn().map_err(|e| format!("powershell: {e}"))?;
        }
        return Ok(());
    }
    // Fallback: the classic batch wrappers (never modified, only executed).
    let (title, bat) = match which {
        "start" => (Some("Basalt"), "start_basalt.bat"),
        "stop" => (None, "stop_basalt.bat"),
        "bench" => (Some("Bench"), "run_bench.bat"),
        _ => (Some("OpenCode"), "opencode_basalt.bat"),
    };
    run_bat(base, title, bat, hidden)
}

/// Start without a console: needs basalt.ps1 (it puts the server in the background and its
/// output in basalt-server.log). The classic start_basalt.bat may run the server inline.
fn start_server(base: &Path, extra: &[&str]) -> Result<(), String> {
    run_launcher(base, "start", base.join("basalt.ps1").exists(), extra)
}

fn open_server_log(base: &Path) -> Result<(), String> {
    let log = base.join("basalt-server.log");
    if !log.exists() {
        return Err("логу ще немає — спершу запусти сервер".to_string());
    }
    std::process::Command::new("notepad").arg(log).spawn().map(|_| ()).map_err(|e| format!("notepad: {e}"))
}

fn do_stop(base: PathBuf) {
    tauri::async_runtime::spawn_blocking(move || {
        let _ = run_launcher(&base, "stop", true, &[]);
    });
}

fn update_tray(app: &AppHandle, status: &str) {
    let state = app.state::<Shared>();
    let guard = match state.tray.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let Some(tray) = guard.as_ref() else { return };
    let bytes = match status {
        "idle" | "gen" => ICON_OK,
        "load" | "connecting" => ICON_WARN,
        _ => ICON_BAD,
    };
    if let Ok(img) = Image::from_bytes(bytes) {
        let _ = tray.set_icon(Some(img));
    }
    let tip = match status {
        "gen" => "Basalt Monitor — generating",
        "idle" => "Basalt Monitor — online",
        "load" => "Basalt Monitor — loading model",
        "connecting" => "Basalt Monitor — connecting",
        _ => "Basalt Monitor — offline",
    };
    let _ = tray.set_tooltip(Some(tip));
}

fn derive_status(metrics: Option<&Value>, health: Option<&Value>) -> &'static str {
    let m = match metrics {
        Some(v) => v,
        None => return "off",
    };
    if let Some(h) = health {
        if h.get("loading").and_then(|x| x.as_bool()).unwrap_or(false) {
            return "load";
        }
    }
    if m.get("load").is_some()
        || m.pointer("/startup/state").and_then(|x| x.as_str()) == Some("loading")
    {
        return "load";
    }
    let running = m.pointer("/engine/running").and_then(|x| x.as_i64()).unwrap_or(0);
    let active = m.pointer("/live/slots/active").and_then(|x| x.as_i64()).unwrap_or(0);
    let queued = m.pointer("/live/queued").and_then(|x| x.as_i64()).unwrap_or(0);
    let state = m.pointer("/live/state").and_then(|x| x.as_str()).unwrap_or("idle");
    if running > 0 || active > 0 || queued > 0 || state != "idle" {
        "gen"
    } else {
        "idle"
    }
}

fn spawn_monitor(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_millis(1500))
            .connect_timeout(Duration::from_millis(800))
            .build()
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("monitor: reqwest client: {e}");
                return;
            }
        };
        let mut last_status = String::from("connecting");
        update_tray(&app, "connecting");
        loop {
            let bd = app.state::<Shared>().basalt_dir.lock().ok().and_then(|g| g.clone());
            let (host, port) = match &bd {
                Some(d) => read_server(d),
                None => ("127.0.0.1".to_string(), 8080u16),
            };
            let to = connect_host(&host);
            let metrics_url = format!("http://{to}:{port}/metrics");
            let health_url = format!("http://{to}:{port}/health");

            let mres = client.get(&metrics_url).send().await;
            let mut metrics: Option<Value> = None;
            if let Ok(r) = mres {
                if r.status().is_success() {
                    metrics = r.json::<Value>().await.ok();
                }
            }
            let hres = client.get(&health_url).send().await;
            let mut health: Option<Value> = None;
            if let Ok(r) = hres {
                if r.status().is_success() {
                    health = r.json::<Value>().await.ok();
                }
            }
            let mut api_models: Option<Value> = None;
            {
                let models_url = format!("http://{to}:{port}/v1/models");
                let mut mreq = client.get(&models_url);
                if let Some(k) = read_api_key(&bd) {
                    mreq = mreq.header("Authorization", format!("Bearer {k}"));
                }
                if let Ok(r) = mreq.send().await {
                    if r.status().is_success() {
                        api_models = r.json::<Value>().await.ok();
                    }
                }
            }
            let mut config_models: Vec<Value> = Vec::new();
            if let Some(d) = &bd {
                config_models = read_config_models(d);
                merge_live_models(&mut config_models, api_models.as_ref());
            }
            let status = derive_status(metrics.as_ref(), health.as_ref());
            if status != last_status {
                last_status = status.to_string();
                update_tray(&app, status);
            }
            let idle_unload = bd.as_deref().and_then(read_idle_unload);
            let payload = json!({
                "status": status,
                "data": metrics,
                "health": health,
                "config_models": config_models,
                "server": { "host": host.as_str(), "port": port, "idle_unload": idle_unload },
            });
            let st = app.state::<Shared>();
            if let Ok(mut g) = st.snapshot.lock() {
                *g = Some(payload);
            }
            tokio::time::sleep(Duration::from_millis(1000)).await;
        }
    });
}

// ============================ commands ============================
#[tauri::command]
fn get_state(app: AppHandle) -> Value {
    let st = app.state::<Shared>();
    let mut out = {
        let g = st.snapshot.lock();
        match g {
            Ok(o) => o.clone().unwrap_or_else(|| json!({ "status": "connecting" })),
            Err(_) => json!({ "status": "connecting" }),
        }
    };
    if let Some(obj) = out.as_object_mut() {
        let bd = st.basalt_dir.lock().ok().and_then(|g| g.as_ref().map(|p| p.to_string_lossy().to_string()));
        obj.insert("basalt_dir".into(), bd.map(Value::String).unwrap_or(Value::Null));
        let inst = st.install.lock().ok().and_then(|g| serde_json::to_value(&*g).ok());
        obj.insert("install".into(), inst.unwrap_or_else(|| serde_json::to_value(InstallProgress::default()).unwrap()));
        let upd = st.update.lock().ok().and_then(|g| serde_json::to_value(&*g).ok());
        obj.insert("update".into(), upd.unwrap_or(Value::Null));
    }
    out
}

#[tauri::command]
fn get_setup(state: tauri::State<'_, Shared>) -> Value {
    let bd = state.basalt_dir.lock().ok().and_then(|g| g.clone());
    let (has_exe, has_config, has_bats, has_launcher) =
        bd.as_ref().map(|d| check_basalt_contents(d)).unwrap_or((false, false, false, false));
    let (gpu_name, gpu_blackwell) = check_gpu();
    let probe = bd.clone().or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from));
    let disk_free = probe.as_ref().and_then(|d| check_disk_free(d));
    let opencode = has_cmd("opencode");
    let node = has_cmd("node") && has_cmd("npm");
    let default_dir = std::env::var_os("USERPROFILE")
        .map(|u| PathBuf::from(u).join("Basalt").to_string_lossy().to_string());
    json!({
        "basalt_dir": bd.as_ref().map(|p| p.to_string_lossy().to_string()),
        "basalt_found": bd.is_some(),
        "has_exe": has_exe, "has_config": has_config, "has_bats": has_bats,
        "has_launcher": has_launcher,
        "gpu_name": gpu_name, "gpu_blackwell": gpu_blackwell,
        "disk_free": disk_free,
        "opencode_found": opencode, "node_found": node,
        "default_dir": default_dir,
    })
}

#[tauri::command]
fn get_models() -> Value {
    serde_json::to_value(MODELS).unwrap_or_else(|_| json!([]))
}

#[tauri::command]
fn point_to_dir(app: AppHandle, state: tauri::State<'_, Shared>, path: String) -> Result<Value, String> {
    let dir = PathBuf::from(&path);
    if !dir.exists() {
        return Err("folder does not exist".to_string());
    }
    if !has_basalt_exe(&dir) {
        return Err("no basalt.exe found there (expected bin\\basalt.exe or basalt-v*\\bin\\basalt.exe)".to_string());
    }
    let (_, has_config, has_bats, has_launcher) = check_basalt_contents(&dir);
    let mut bats_generated = false;
    let mut launcher_generated = false;
    if let Some(folder) = installer::find_basalt_folder_name(&dir) {
        if !has_bats {
            installer::generate_bats_pub(&dir, &folder)?;
            bats_generated = true;
        }
        if !has_launcher {
            installer::generate_launcher_pub(&dir, &folder)?;
            launcher_generated = true;
        }
    }
    {
        if let Ok(mut s) = state.settings.lock() {
            s.basalt_dir = Some(dir.to_string_lossy().to_string());
        }
        if let Ok(mut bd) = state.basalt_dir.lock() {
            *bd = Some(dir.clone());
        }
    }
    save_settings(app.clone());
    Ok(json!({ "ok": true, "dir": dir.to_string_lossy().to_string(), "has_config": has_config, "bats_generated": bats_generated, "launcher_generated": launcher_generated }))
}

#[tauri::command]
fn start_install(app: AppHandle, state: tauri::State<'_, Shared>, model: String, dir: String) -> Result<(), String> {
    {
        let g = state.install.lock().map_err(|e| e.to_string())?;
        if g.active {
            return Err("install already running".to_string());
        }
        if state.update.lock().map(|u| u.active).unwrap_or(false) {
            return Err("an engine update is running".to_string());
        }
    }
    let cancel = state.cancel.clone();
    let d = PathBuf::from(dir);
    tauri::async_runtime::spawn(installer::run_install(app, model, d, cancel));
    Ok(())
}

/// Installed vs latest Basalt engine version (GitHub releases).
#[tauri::command]
async fn check_engine_update(state: tauri::State<'_, Shared>) -> Result<Value, String> {
    let base = state.basalt_dir.lock().ok().and_then(|g| g.clone())
        .ok_or_else(|| "Basalt folder not set".to_string())?;
    Ok(installer::check_update(&base).await)
}

/// Update the engine to the latest release (side by side, old folder kept for rollback).
#[tauri::command]
fn start_engine_update(app: AppHandle, state: tauri::State<'_, Shared>) -> Result<(), String> {
    let base = state.basalt_dir.lock().ok().and_then(|g| g.clone())
        .ok_or_else(|| "Basalt folder not set".to_string())?;
    {
        let inst = state.install.lock().map_err(|e| e.to_string())?;
        let mut upd = state.update.lock().map_err(|e| e.to_string())?;
        if inst.active || upd.active {
            return Err("an install or update is already running".to_string());
        }
        // claim the slot before the task starts, so a double click cannot start two
        *upd = InstallProgress { active: true, stage: "check".to_string(), ..Default::default() };
    }
    let cancel = state.cancel.clone();
    tauri::async_runtime::spawn(async move {
        installer::run_update(installer::Sink::Update(app), base, cancel).await;
    });
    Ok(())
}

#[tauri::command]
fn cancel_install(state: tauri::State<'_, Shared>) {
    state.cancel.store(true, Ordering::Relaxed);
}

fn open_url_inner(url: &str) -> Result<(), String> {
    let mut c = std::process::Command::new("powershell");
    c.args(["-NoProfile", "-Command", &format!("Start-Process '{}'", url)]);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c.spawn().map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    open_url_inner(&url)
}

/// Toggle Basalt LAN exposure (server.host 0.0.0.0 vs 127.0.0.1) and restart the server.
#[tauri::command]
fn set_lan(_app: AppHandle, state: tauri::State<'_, Shared>, enabled: bool) -> Result<String, String> {
    let base = state.basalt_dir.lock().ok().and_then(|g| g.clone())
        .ok_or_else(|| "Basalt folder not set".to_string())?;
    let cfg_path = base.join("basalt_config.json");
    let mut cfg: Value = std::fs::read_to_string(&cfg_path).ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or_else(|| "cannot read basalt_config.json".to_string())?;
    cfg["server"]["host"] = json!(if enabled { "0.0.0.0" } else { "127.0.0.1" });
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&cfg).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    let b = base.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _ = run_launcher(&b, "stop", true, &[]);
        std::thread::sleep(Duration::from_millis(1200));
        let _ = start_server(&b, &[]);
    });
    Ok(if enabled { "lan-on" } else { "lan-off" }.to_string())
}

/// The auto-unload checkbox. Sets `engine.idle-unload` in basalt_config.json (20 min) or removes it.
/// A running server only reads it at start, so an idle one restarts with the model it had loaded
/// (none loaded: it comes up empty, `--lazy`); a busy one is left alone and nothing changes.
#[tauri::command]
async fn set_auto_unload(state: tauri::State<'_, Shared>, enabled: bool) -> Result<Value, String> {
    let base = state.basalt_dir.lock().ok().and_then(|g| g.clone())
        .ok_or_else(|| "Basalt folder not set".to_string())?;
    let snap = state.snapshot.lock().ok().and_then(|g| g.clone()).unwrap_or(Value::Null);
    let status = snap.get("status").and_then(|x| x.as_str()).unwrap_or("off").to_string();
    if status == "gen" || status == "load" {
        return Err("Basalt зараз зайнятий — спробуй, коли допрацює запит".to_string());
    }
    let cfg_path = base.join("basalt_config.json");
    let mut cfg: Value = std::fs::read_to_string(&cfg_path).ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .ok_or_else(|| "cannot read basalt_config.json".to_string())?;
    set_idle_unload(&mut cfg, enabled.then_some(AUTO_UNLOAD_S));
    std::fs::write(&cfg_path, serde_json::to_string_pretty(&cfg).unwrap_or_default())
        .map_err(|e| e.to_string())?;
    let restart = status == "idle";
    let model = loaded_model(&snap);
    if restart {
        let m = model.clone();
        tauri::async_runtime::spawn_blocking(move || {
            run_launcher(&base, "stop", true, &[])?;
            std::thread::sleep(Duration::from_millis(1200));
            match &m {
                Some(name) => start_server(&base, &["--model", name.as_str()]),
                None => start_server(&base, &["--lazy"]),
            }
        })
        .await
        .map_err(|e| e.to_string())??;
    }
    Ok(json!({ "enabled": enabled, "minutes": AUTO_UNLOAD_S / 60, "restarted": restart, "model": model }))
}

/// One reachable network URL for the Basalt API (Tailscale / LAN / public).
#[derive(Clone, Serialize)]
struct NetUrl {
    label: &'static str,
    ip: String,
    url: String,
}

fn octets(ip: &std::net::IpAddr) -> Vec<u32> {
    match ip {
        std::net::IpAddr::V4(v4) => v4.octets().iter().map(|&b| b as u32).collect(),
        std::net::IpAddr::V6(_) => Vec::new(),
    }
}

fn is_private_v4(o: &[u32]) -> bool {
    o.len() == 4
        && (o[0] == 10
            || (o[0] == 192 && o[1] == 168)
            || (o[0] == 172 && (16..=31).contains(&o[1])))
}

/// 100.64.0.0/10 — carrier-grade NAT, where Tailscale addresses live.
fn is_cgnat_v4(o: &[u32]) -> bool {
    o.len() == 4 && o[0] == 100 && (64..=127).contains(&o[1])
}

#[tauri::command]
fn get_net_urls(state: tauri::State<'_, Shared>) -> Vec<NetUrl> {
    let port = state.basalt_dir.lock().ok()
        .and_then(|g| g.as_ref().map(|d| read_server(d).1))
        .unwrap_or(8080);
    let mut out: Vec<NetUrl> = Vec::new();
    let mut seen = [false; 3]; // 0=TS, 1=LAN, 2=WAN
    let skip = ["vethernet", "hyper", "vmware", "virtualbox", "wsl", "loopback", "isatap", "pseudo"];
    if let Ok(ifas) = local_ip_address::list_afinet_netifas() {
        for (name, ip) in ifas {
            if !ip.is_ipv4() || ip.is_loopback() {
                continue;
            }
            let nl = name.to_lowercase();
            if skip.iter().any(|s| nl.contains(s)) {
                continue;
            }
            let o = octets(&ip);
            let idx = if nl.contains("tailscale") || is_cgnat_v4(&o) {
                0
            } else if is_private_v4(&o) {
                1
            } else {
                2
            };
            if seen[idx] {
                continue;
            }
            seen[idx] = true;
            let ip_s = ip.to_string();
            out.push(NetUrl {
                label: match idx {
                    0 => "TS",
                    1 => "LAN",
                    _ => "WAN",
                },
                url: format!("http://{ip_s}:{port}/v1"),
                ip: ip_s,
            });
        }
    }
    out.sort_by_key(|u| match u.label {
        "TS" => 0,
        "LAN" => 1,
        _ => 2,
    });
    out
}

/// Copy text to the Windows clipboard via clip.exe (stdin, no extra window).
#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    use std::io::Write;
    let mut c = std::process::Command::new("clip");
    c.stdin(std::process::Stdio::piped());
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    let mut child = c.spawn().map_err(|e| format!("clip: {e}"))?;
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(text.as_bytes());
    }
    let _ = child.wait();
    Ok(())
}

#[tauri::command]
fn install_opencode() -> Result<String, String> {
    if has_cmd("node") && has_cmd("npm") {
        let mut c = std::process::Command::new("cmd");
        // no `start "Title"`: Rust escapes the quotes and cmd mis-parses it (see run_bat).
        // /k keeps the window open after npm finishes so the user can read the result.
        c.args(["/k", "npm i -g @opencode/cli@latest"]);
        #[cfg(windows)]
        c.creation_flags(CREATE_NEW_CONSOLE);
        c.spawn().map_err(|e| e.to_string())?;
        Ok("npm".to_string())
    } else {
        open_url_inner("https://opencode.ai")?;
        Ok("site".to_string())
    }
}

#[tauri::command]
async fn launch(state: tauri::State<'_, Shared>, which: String, model: Option<String>) -> Result<String, String> {
    let base = state.basalt_dir.lock().ok().and_then(|g| g.clone())
        .ok_or_else(|| "Basalt folder not set — run Setup first".to_string())?;
    // start with a chosen model: basalt.ps1 starts the server unloaded (--lazy) and
    // loads that model first, instead of the first config entry.
    let model = model.unwrap_or_default();
    // a hidden start waits for the server to answer: keep that off the UI thread
    tauri::async_runtime::spawn_blocking(move || {
        match which.as_str() {
            "start" if !model.is_empty() => start_server(&base, &["--model", model.as_str()])?,
            "start" => start_server(&base, &[])?,
            other => run_launcher(&base, other, other == "stop", &[])?,
        }
        Ok(which)
    })
    .await
    .map_err(|e| e.to_string())?
}

/// Open the background server's output (basalt-server.log) in Notepad.
#[tauri::command]
fn open_log(state: tauri::State<'_, Shared>) -> Result<(), String> {
    let base = state.basalt_dir.lock().ok().and_then(|g| g.clone())
        .ok_or_else(|| "Basalt folder not set".to_string())?;
    open_server_log(&base)
}

/// Switch the loaded model: POST /v1/load {"model": NAME}; the router swaps engines.
#[tauri::command]
async fn load_model(state: tauri::State<'_, Shared>, model: String) -> Result<Value, String> {
    // the server answers when the weights are in: 20 s for a 34 GB pack, minutes for the largest
    model_control(&state, "/v1/load", model, 1800).await
}

/// Eject a model: POST /v1/unload {"model": NAME} frees its VRAM. The server stays up with
/// auto-load on, so the next request that names the model loads it again.
#[tauri::command]
async fn unload_model(state: tauri::State<'_, Shared>, model: String) -> Result<Value, String> {
    model_control(&state, "/v1/unload", model, 120).await
}

async fn model_control(
    state: &tauri::State<'_, Shared>,
    route: &str,
    model: String,
    timeout_s: u64,
) -> Result<Value, String> {
    let (host, port, key) = {
        let bd = state.basalt_dir.lock().ok().and_then(|g| g.clone());
        let (h, p) = match &bd {
            Some(d) => read_server(d),
            None => ("127.0.0.1".to_string(), 8080u16),
        };
        (h, p, read_api_key(&bd))
    };
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(timeout_s))
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client
        .post(format!("http://{}:{port}{route}", connect_host(&host)))
        .json(&json!({ "model": model }));
    if let Some(k) = key {
        req = req.header("Authorization", format!("Bearer {k}"));
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("server unreachable: {e}"))?;
    let status = resp.status();
    let body: Value = resp.json().await.unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        let detail = body
            .pointer("/error/message")
            .and_then(|x| x.as_str())
            .or_else(|| body.get("error").and_then(|x| x.as_str()))
            .unwrap_or("");
        if detail.is_empty() {
            return Err(format!("HTTP {}", status.as_u16()));
        }
        return Err(format!("HTTP {}: {detail}", status.as_u16()));
    }
    Ok(body)
}

#[tauri::command]
fn hide_window(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.hide();
    }
}

#[tauri::command]
fn exit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn start_window_drag(app: AppHandle) -> Result<(), String> {
    match app.get_webview_window("main") {
        Some(w) => w.start_dragging().map_err(|e| e.to_string()),
        None => Err("window not found".into()),
    }
}

/// Headless modes (no window, progress on stdout when it is redirected):
///   basalt-monitor.exe --check-update  [basalt folder]
///   basalt-monitor.exe --update-engine [basalt folder]
fn run_cli(args: &[String]) -> Option<i32> {
    let mode = args.get(1)?.as_str();
    if mode != "--check-update" && mode != "--update-engine" {
        return None;
    }
    use std::io::Write;
    let dir = args.get(2).map(PathBuf::from).or_else(|| detect_basalt_dir(&load_settings()));
    let Some(dir) = dir else {
        let _ = writeln!(std::io::stdout(), "Basalt folder not found — pass it as the second argument");
        return Some(2);
    };
    let update = mode == "--update-engine";
    Some(tauri::async_runtime::block_on(async move {
        if update {
            let cancel = Arc::new(AtomicBool::new(false));
            if installer::run_update(installer::Sink::Cli, dir, cancel).await { 0 } else { 1 }
        } else {
            let v = installer::check_update(&dir).await;
            let _ = writeln!(std::io::stdout(), "{v}");
            if v["error"].is_null() { 0 } else { 1 }
        }
    }))
}

// ============================ main ============================
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(code) = run_cli(&args) {
        std::process::exit(code);
    }
    let settings = load_settings();
    let basalt_dir = detect_basalt_dir(&settings);

    tauri::Builder::default()
        .manage(Shared {
            tray: Mutex::new(None),
            snapshot: Mutex::new(None),
            settings: Mutex::new(settings),
            basalt_dir: Mutex::new(basalt_dir),
            install: Mutex::new(InstallProgress::default()),
            update: Mutex::new(InstallProgress::default()),
            cancel: Arc::new(AtomicBool::new(false)),
        })
        .invoke_handler(tauri::generate_handler![
            launch, hide_window, exit_app, get_state, start_window_drag,
            get_setup, get_models, point_to_dir, start_install, cancel_install,
            install_opencode, open_url, set_lan, set_auto_unload, get_net_urls, copy_text, load_model, unload_model,
            check_engine_update, start_engine_update, open_log
        ])
        .setup(|app| {
            let handle = app.handle().clone();

            let open = MenuItemBuilder::with_id("open", "Відкрити монітор").build(app)?;
            let stop = MenuItemBuilder::with_id("stop", "Стоп Basalt").build(app)?;
            let log = MenuItemBuilder::with_id("log", "Лог сервера").build(app)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let exit = MenuItemBuilder::with_id("exit", "Вийти").build(app)?;
            let menu = MenuBuilder::new(app)
                .item(&open)
                .item(&stop)
                .item(&log)
                .item(&sep)
                .item(&exit)
                .build()?;

            let tray = TrayIconBuilder::new()
                .icon(Image::from_bytes(ICON_WARN)?)
                .tooltip("Basalt Monitor")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        toggle_window(tray.app_handle());
                    }
                })
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "open" => toggle_window(app),
                    "stop" => {
                        let base = app.state::<Shared>().basalt_dir.lock().ok().and_then(|g| g.clone());
                        if let Some(b) = base {
                            do_stop(b);
                        }
                    }
                    "log" => {
                        let base = app.state::<Shared>().basalt_dir.lock().ok().and_then(|g| g.clone());
                        if let Some(b) = base {
                            let _ = open_server_log(&b);
                        }
                    }
                    "exit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            let state = app.state::<Shared>();
            if let Ok(mut guard) = state.tray.lock() {
                *guard = Some(tray);
            }

            spawn_monitor(handle);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_unload_on_adds_engine_section_and_keeps_the_rest() {
        let mut cfg = json!({"models": [{"alias": "A"}], "server": {"host": "0.0.0.0", "port": 8080}, "version": 2});
        set_idle_unload(&mut cfg, Some(1200));
        assert_eq!(cfg.pointer("/engine/idle-unload"), Some(&json!(1200)));
        assert_eq!(idle_unload_secs(&cfg), Some(1200.0));
        assert_eq!(cfg["server"]["host"], json!("0.0.0.0"));
        assert_eq!(cfg["models"][0]["alias"], json!("A"));
        assert_eq!(cfg["version"], json!(2));
    }

    #[test]
    fn auto_unload_off_removes_only_its_key() {
        let mut cfg = json!({"engine": {"idle-unload": 1200, "vram-reserve-mib": 500}, "version": 2});
        set_idle_unload(&mut cfg, None);
        assert_eq!(cfg["engine"], json!({"vram-reserve-mib": 500}));
        assert_eq!(idle_unload_secs(&cfg), None);
    }

    #[test]
    fn auto_unload_off_drops_an_engine_section_left_empty() {
        let mut cfg = json!({"engine": {"idle-unload": 1200}, "version": 2});
        set_idle_unload(&mut cfg, None);
        assert_eq!(cfg, json!({"version": 2}));
        // nothing to remove: unchanged
        set_idle_unload(&mut cfg, None);
        assert_eq!(cfg, json!({"version": 2}));
    }

    #[test]
    fn idle_unload_reads_numbers_and_numeric_strings_only() {
        assert_eq!(idle_unload_secs(&json!({"engine": {"idle-unload": "600"}})), Some(600.0));
        assert_eq!(idle_unload_secs(&json!({"engine": {"idle-unload": 0}})), None);
        assert_eq!(idle_unload_secs(&json!({"engine": {"idle-unload": "off"}})), None);
        assert_eq!(idle_unload_secs(&json!({"version": 2})), None);
    }

    #[test]
    fn loaded_model_comes_from_the_snapshot() {
        let snap = json!({"config_models": [
            {"name": "A", "live": {"status": {"value": "unloaded"}}},
            {"name": "B", "live": {"status": {"value": "loaded"}}},
        ]});
        assert_eq!(loaded_model(&snap).as_deref(), Some("B"));
        assert_eq!(loaded_model(&json!({"config_models": [{"name": "A", "live": null}]})), None);
    }
}
