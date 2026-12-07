#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

use serde_json::Value;
use tauri::{
    menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIcon, TrayIconEvent},
    AppHandle, Manager,
};
use tauri::image::Image;

const ICON_OK: &[u8] = include_bytes!("../icons/icon_ok.png");
const ICON_WARN: &[u8] = include_bytes!("../icons/icon_warn.png");
const ICON_BAD: &[u8] = include_bytes!("../icons/icon_bad.png");

const CREATE_NO_WINDOW: u32 = 0x08000000;

struct Shared {
    base_dir: PathBuf,
    tray: Mutex<Option<TrayIcon>>,
    snapshot: Mutex<Option<Value>>,
}

/// Find the folder with the bat files / basalt_config.json: next to the exe,
/// walking up a few levels (dev builds live deeper), then the known install path.
fn find_base() -> PathBuf {
    let mut dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    for _ in 0..5 {
        if dir.join("start_basalt.bat").exists() || dir.join("basalt_config.json").exists() {
            return dir;
        }
        if !dir.pop() {
            break;
        }
    }
    PathBuf::from(r"F:\ai\basalt")
}

fn read_server(base: &Path) -> (String, u16) {
    std::fs::read_to_string(base.join("basalt_config.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .map(|v| {
            let host = v
                .pointer("/server/host")
                .and_then(|x| x.as_str())
                .unwrap_or("127.0.0.1")
                .to_string();
            let port = v
                .pointer("/server/port")
                .and_then(|x| x.as_u64())
                .unwrap_or(8080) as u16;
            (host, port)
        })
        .unwrap_or_else(|| ("127.0.0.1".to_string(), 8080))
}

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

/// Run one of the bat files. `hidden` = no console window at all (stop),
/// otherwise `start "Title" bat` opens its own visible window.
fn run_bat(base: &Path, title: Option<&str>, bat: &str, hidden: bool) -> Result<(), String> {
    let mut cmd = std::process::Command::new("cmd");
    cmd.current_dir(base).creation_flags(CREATE_NO_WINDOW);
    if hidden {
        // `<nul` makes the bat's trailing `pause` return immediately, no window
        cmd.args(["/c", bat, "<nul"]);
    } else {
        let title = title.unwrap_or("Basalt");
        cmd.args(["/c", "start", &format!("\"{title}\""), bat]);
    }
    let out = cmd.output().map_err(|e| format!("cmd: {e}"))?;
    let code = out.status.code().unwrap_or(-1);
    if !out.status.success() && !(hidden && code == 128) {
        // 128 from taskkill = nothing to kill, that is fine for a hidden stop
        return Err(format!("{bat} exited with code {code}"));
    }
    Ok(())
}

fn do_stop(base: PathBuf) {
    tauri::async_runtime::spawn_blocking(move || {
        let _ = run_bat(&base, None, "stop_basalt.bat", true);
    });
}

#[tauri::command]
fn launch_bat(state: tauri::State<'_, Shared>, which: String) -> Result<String, String> {
    let base = state.base_dir.clone();
    let (title, bat, hidden) = match which.as_str() {
        "start" => (Some("Basalt"), "start_basalt.bat", false),
        "stop" => (None, "stop_basalt.bat", true),
        "bench" => (Some("Bench"), "run_bench.bat", false),
        "opencode" => (Some("OpenCode"), "opencode_basalt.bat", false),
        other => return Err(format!("unknown launcher: {other}")),
    };
    run_bat(&base, title, bat, hidden)?;
    Ok(bat.to_string())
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
fn get_state(app: AppHandle) -> Value {
    let st = app.state::<Shared>();
    let out = match st.snapshot.lock() {
        Ok(g) => g.clone().unwrap_or_else(|| serde_json::json!({ "status": "connecting" })),
        Err(_) => serde_json::json!({ "status": "connecting" }),
    };
    out
}

#[tauri::command]
fn start_window_drag(app: AppHandle) -> Result<(), String> {
    match app.get_webview_window("main") {
        Some(w) => w.start_dragging().map_err(|e| e.to_string()),
        None => Err("window not found".into()),
    }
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
    let active = m
        .pointer("/live/slots/active")
        .and_then(|x| x.as_i64())
        .unwrap_or(0);
    let queued = m.pointer("/live/queued").and_then(|x| x.as_i64()).unwrap_or(0);
    let state = m.pointer("/live/state").and_then(|x| x.as_str()).unwrap_or("idle");
    if running > 0 || active > 0 || queued > 0 || state != "idle" {
        "gen"
    } else {
        "idle"
    }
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

fn spawn_monitor(app: AppHandle) {
    let base = app.state::<Shared>().base_dir.clone();
    tauri::async_runtime::spawn(async move {
        let (host, port) = read_server(&base);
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
        let metrics_url = format!("http://{host}:{port}/metrics");
        let health_url = format!("http://{host}:{port}/health");
        let mut last_status = String::from("connecting");
        update_tray(&app, "connecting");
        loop {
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
            let status = derive_status(metrics.as_ref(), health.as_ref());
            if status != last_status {
                last_status = status.to_string();
                update_tray(&app, status);
            }
            let payload = serde_json::json!({
                "status": status,
                "data": metrics,
                "health": health,
                "server": { "host": host.as_str(), "port": port },
            });
            let st = app.state::<Shared>();
            if let Ok(mut g) = st.snapshot.lock() {
                *g = Some(payload);
            }
            tokio::time::sleep(Duration::from_millis(1000)).await;
        }
    });
}

fn main() {
    let base = find_base();

    tauri::Builder::default()
        .manage(Shared {
            base_dir: base,
            tray: Mutex::new(None),
            snapshot: Mutex::new(None),
        })
        .invoke_handler(tauri::generate_handler![launch_bat, hide_window, exit_app, get_state, start_window_drag])
        .setup(|app| {
            let handle = app.handle().clone();

            let open = MenuItemBuilder::with_id("open", "Відкрити монітор").build(app)?;
            let stop = MenuItemBuilder::with_id("stop", "Стоп Basalt").build(app)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let exit = MenuItemBuilder::with_id("exit", "Вийти").build(app)?;
            let menu = MenuBuilder::new(app)
                .item(&open)
                .item(&stop)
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
                        let base = app.state::<Shared>().base_dir.clone();
                        do_stop(base);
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
