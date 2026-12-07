use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x08000000;
const GH_LATEST: &str = "https://api.github.com/repos/jesdga95/basalt/releases/latest";

fn set_prog(app: &AppHandle, stage: &str, msg: &str, dl: u64, total: u64, speed: f64, eta: u64) {
    let st = app.state::<crate::Shared>();
    let res = st.install.lock();
    if let Ok(mut g) = res {
        *g = crate::InstallProgress {
            active: true,
            stage: stage.to_string(),
            msg: msg.to_string(),
            downloaded: dl,
            total,
            speed,
            eta,
            error: None,
        };
    }
}

fn set_err(app: &AppHandle, e: String) {
    let st = app.state::<crate::Shared>();
    let res = st.install.lock();
    if let Ok(mut g) = res {
        g.active = false;
        g.stage = "error".to_string();
        g.error = Some(e);
    }
}

fn set_idle(app: &AppHandle) {
    let st = app.state::<crate::Shared>();
    let res = st.install.lock();
    if let Ok(mut g) = res {
        *g = crate::InstallProgress::default();
    }
}

async fn latest_release(client: &reqwest::Client) -> Result<(String, String), String> {
    let resp = client
        .get(GH_LATEST)
        .header(reqwest::header::USER_AGENT, "basalt-monitor")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let json: Value = resp.json().await.map_err(|e| e.to_string())?;
    let tag = json["tag_name"].as_str().unwrap_or("v0.7.1").to_string();
    let url = json["assets"]
        .as_array()
        .and_then(|a| {
            a.iter().find(|x| {
                x["name"]
                    .as_str()
                    .unwrap_or("")
                    .contains("windows-x64.zip")
            })
        })
        .and_then(|x| x["browser_download_url"].as_str())
        .map(|s| s.to_string());
    Ok((
        tag.clone(),
        url.unwrap_or_else(|| {
            format!(
                "https://github.com/jesdga95/basalt/releases/download/{tag}/basalt-{tag}-windows-x64.zip"
            )
        }),
    ))
}

/// Stream-download `url` to `dest`, resuming from an existing partial file.
/// Updates progress on `app`. Returns bytes on disk, or Err("cancelled").
async fn download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    app: &AppHandle,
    stage: &str,
    label: &str,
    cancel: &Arc<AtomicBool>,
) -> Result<u64, String> {
    use tokio::io::AsyncWriteExt;

    let existing = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
    let mut req = client.get(url);
    if existing > 0 {
        req = req.header(reqwest::header::RANGE, format!("bytes={existing}-"));
    }
    let mut resp = req.send().await.map_err(|e| e.to_string())?;
    let partial = resp.status().as_u16() == 206;
    let cl = resp.content_length().unwrap_or(0);
    let grand_total = if partial { existing + cl } else { cl };

    let mut file = if partial {
        tokio::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(dest)
            .await
            .map_err(|e| e.to_string())?
    } else {
        tokio::fs::File::create(dest).await.map_err(|e| e.to_string())?
    };

    let mut downloaded = if partial { existing } else { 0 };
    let mut last = Instant::now();
    let mut last_bytes = downloaded;
    set_prog(app, stage, &format!("Downloading {label}…"), downloaded, grand_total, 0.0, 0);

    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if cancel.load(Ordering::Relaxed) {
            let _ = file.flush().await;
            return Err("cancelled".to_string());
        }
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        downloaded += chunk.len() as u64;
        let now = Instant::now();
        if now.duration_since(last).as_secs_f64() >= 0.4 {
            let dt = now.duration_since(last).as_secs_f64();
            let speed = (downloaded - last_bytes) as f64 / dt.max(0.001);
            let eta = if speed > 1.0 {
                ((grand_total.saturating_sub(downloaded)) as f64 / speed) as u64
            } else {
                0
            };
            set_prog(app, stage, &format!("Downloading {label}…"), downloaded, grand_total, speed, eta);
            last = now;
            last_bytes = downloaded;
        }
    }
    let _ = file.flush().await;
    Ok(downloaded)
}

fn extract_zip(zip: &Path, dest: &Path) -> Result<(), String> {
    let cmd = format!(
        "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
        zip.display(),
        dest.display()
    );
    let mut c = std::process::Command::new("powershell");
    c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &cmd]);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    let status = c.status().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Expand-Archive failed".to_string())
    }
}

fn find_basalt_folder(dest: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dest).ok()?.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("basalt-v"))
                .unwrap_or(false)
        })
}

pub fn find_basalt_folder_name(dir: &Path) -> Option<String> {
    find_basalt_folder(dir).and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
}

pub fn generate_bats_pub(dir: &Path, folder: &str, host: &str, port: u16, model_name: &str) -> Result<(), String> {
    generate_bats(dir, folder, host, port, model_name)
}

fn generate_config(dir: &Path, model_path: &Path, ctx: u64, host: &str, port: u16) -> Result<(), String> {
    let mp = model_path.to_string_lossy().replace('\\', "/");
    let cfg = json!({
        "version": 2,
        "models": [ { "model": mp, "gpu": "0", "max-context": ctx, "kv": "int8" } ],
        "server": { "host": host, "port": port }
    });
    std::fs::write(
        dir.join("basalt_config.json"),
        serde_json::to_string_pretty(&cfg).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())
}

fn generate_bats(dir: &Path, folder: &str, host: &str, port: u16, model_name: &str) -> Result<(), String> {
    let start = format!(
        "@echo off\r\nrem Basalt + {model}, OpenAI-compatible API on http://{host}:{port}/v1\r\nrem Settings live in basalt_config.json next to this file.\r\ntitle Basalt - {model}\r\ncd /d \"%~dp0{folder}\"\r\nbin\\basalt.exe serve --config \"%~dp0basalt_config.json\" %*\r\npause\r\n",
        model = model_name, host = host, port = port, folder = folder
    );
    std::fs::write(dir.join("start_basalt.bat"), start).map_err(|e| e.to_string())?;

    let stop = "@echo off\r\nrem Stops the basalt server and frees the VRAM.\r\ntaskkill /F /T /IM basalt.exe\r\npause\r\n";
    std::fs::write(dir.join("stop_basalt.bat"), stop).map_err(|e| e.to_string())?;

    let oc = format!(
        "@echo off\r\nrem Starts the basalt server (if not running yet), waits for the model, then opens OpenCode.\r\ncurl -s -o nul http://{host}:{port}/health\r\nif errorlevel 1 start \"Basalt\" \"%~dp0start_basalt.bat\"\r\necho Waiting for the model to load...\r\n:wait\r\ncurl -s http://{host}:{port}/health | findstr /C:\"\\\"loaded\\\": true\" >nul\r\nif errorlevel 1 ( timeout /t 2 /nobreak >nul & goto wait )\r\nif not \"%~1==\"\" cd /d \"%~1\"\r\nopencode\r\n",
        host = host, port = port
    );
    std::fs::write(dir.join("opencode_basalt.bat"), oc).map_err(|e| e.to_string())?;

    if dir.join("bench").join("bench.py").exists() {
        let bench = format!(
            "@echo off\r\nrem Context sweep benchmark against the running server (start_basalt.bat first).\r\ncd /d \"%~dp0\"\r\n{folder}\\.venv\\Scripts\\python.exe bench\\bench.py %*\r\npause\r\n",
            folder = folder
        );
        std::fs::write(dir.join("run_bench.bat"), bench).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub async fn run_install(app: AppHandle, model_id: String, dir: PathBuf, cancel: Arc<AtomicBool>) {
    cancel.store(false, Ordering::Relaxed);
    let model = match crate::MODELS.iter().find(|m| m.id == model_id) {
        Some(m) => m,
        None => {
            set_err(&app, "unknown model".to_string());
            return;
        }
    };

    let client = match reqwest::Client::builder().user_agent("basalt-monitor").build() {
        Ok(c) => c,
        Err(e) => {
            set_err(&app, format!("http client: {e}"));
            return;
        }
    };

    if let Err(e) = std::fs::create_dir_all(&dir) {
        set_err(&app, format!("create dir: {e}"));
        return;
    }

    // disk space pre-check (release ~110MB + model + 2GB margin)
    let need = model.size + 3_000_000_000;
    if let Some(free) = crate::check_disk_free(&dir) {
        if free < need {
            set_err(&app, format!("not enough disk space: need ~{} GB, free ~{} GB", need / 1_000_000_000, free / 1_000_000_000));
            return;
        }
    }

    // 1. release
    set_prog(&app, "release", "Fetching latest release…", 0, 0, 0.0, 0);
    let (tag, zip_url) = latest_release(&client).await.unwrap_or_else(|_| {
        (
            "v0.7.1".to_string(),
            "https://github.com/jesdga95/basalt/releases/download/v0.7.1/basalt-v0.7.1-windows-x64.zip".to_string(),
        )
    });

    let zip_path = dir.join("_release.zip");
    if let Err(e) = download(&client, &zip_url, &zip_path, &app, "release", &format!("Basalt {tag}"), &cancel).await {
        if e == "cancelled" { set_idle(&app); return; }
        set_err(&app, e);
        return;
    }

    // 2. extract
    set_prog(&app, "extract", "Extracting Basalt…", 0, 0, 0.0, 0);
    if let Err(e) = extract_zip(&zip_path, &dir) {
        set_err(&app, e);
        return;
    }
    let _ = std::fs::remove_file(&zip_path);
    let basalt_folder = match find_basalt_folder(&dir) {
        Some(f) => f,
        None => {
            set_err(&app, "basalt folder not found after extraction".to_string());
            return;
        }
    };
    let folder_name = basalt_folder
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    // 3. model
    let models_dir = dir.join("models");
    let _ = std::fs::create_dir_all(&models_dir);
    let model_path = models_dir.join(&model.file);
    let hf_url = format!("https://huggingface.co/{}/resolve/main/{}", model.repo, model.file);
    let label = format!("{} ({} GB)", model.name, model.size as f64 / 1e9);
    if let Err(e) = download(&client, &hf_url, &model_path, &app, "model", &label, &cancel).await {
        if e == "cancelled" { set_idle(&app); return; }
        set_err(&app, e);
        return;
    }

    // 4. config + bats
    set_prog(&app, "config", "Generating config and bat files…", 0, 0, 0.0, 0);
    let (host, port) = ("127.0.0.1".to_string(), 8080u16);
    if let Err(e) = generate_config(&dir, &model_path, model.ctx, &host, port) {
        set_err(&app, e);
        return;
    }
    if let Err(e) = generate_bats(&dir, &folder_name, &host, port, model.name) {
        set_err(&app, e);
        return;
    }

    // 5. persist + done
    {
        let st = app.state::<crate::Shared>();
        if let Ok(mut s) = st.settings.lock() {
            s.basalt_dir = Some(dir.to_string_lossy().to_string());
        }
        if let Ok(mut bd) = st.basalt_dir.lock() {
            *bd = Some(dir.clone());
        }
        crate::save_settings(app.clone());
    }
    set_prog(&app, "done", "Install complete — Basalt is ready", 0, 0, 0.0, 0);
}
