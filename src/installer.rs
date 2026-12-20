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
/// Used only when the GitHub API cannot be reached during a fresh install.
const FALLBACK_TAG: &str = "v0.10.0";

/// Where progress goes: the onboarding installer, the engine updater, or stdout (CLI mode).
#[derive(Clone)]
pub enum Sink {
    Install(AppHandle),
    Update(AppHandle),
    Cli,
}

impl Sink {
    fn set(&self, p: crate::InstallProgress) {
        match self {
            Sink::Install(app) => {
                let st = app.state::<crate::Shared>();
                let res = st.install.lock();
                if let Ok(mut g) = res {
                    *g = p;
                }
            }
            Sink::Update(app) => {
                let st = app.state::<crate::Shared>();
                let res = st.update.lock();
                if let Ok(mut g) = res {
                    *g = p;
                }
            }
            Sink::Cli => {
                use std::io::Write;
                let mut line = format!("[{}] {}", p.stage, p.error.as_deref().unwrap_or(&p.msg));
                if p.total > 0 {
                    line += &format!(" {:.1}/{:.1} MB", p.downloaded as f64 / 1e6, p.total as f64 / 1e6);
                }
                let _ = writeln!(std::io::stdout(), "{line}");
            }
        }
    }

    fn prog(&self, stage: &str, msg: &str, dl: u64, total: u64, speed: f64, eta: u64) {
        self.set(crate::InstallProgress {
            active: true,
            stage: stage.to_string(),
            msg: msg.to_string(),
            downloaded: dl,
            total,
            speed,
            eta,
            error: None,
        });
    }

    fn step(&self, stage: &str, msg: &str) {
        self.prog(stage, msg, 0, 0, 0.0, 0);
    }

    fn err(&self, e: String) {
        self.set(crate::InstallProgress {
            stage: "error".to_string(),
            error: Some(e),
            ..Default::default()
        });
    }

    fn done(&self, msg: &str) {
        self.set(crate::InstallProgress {
            stage: "done".to_string(),
            msg: msg.to_string(),
            ..Default::default()
        });
    }

    fn idle(&self) {
        self.set(crate::InstallProgress::default());
    }
}

fn hidden(program: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    #[cfg(windows)]
    c.creation_flags(CREATE_NO_WINDOW);
    c
}

/// Last few lines of a command's output, for error messages.
fn tail(out: &std::process::Output) -> String {
    let mut s = String::from_utf8_lossy(&out.stderr).to_string();
    s.push_str(&String::from_utf8_lossy(&out.stdout));
    let lines: Vec<&str> = s.lines().map(|l| l.trim()).filter(|l| !l.is_empty()).collect();
    let from = lines.len().saturating_sub(4);
    lines[from..].join(" | ")
}

/// JSON file as a Value; tolerates the UTF-8 BOM that Windows PowerShell writes.
fn read_json(path: &Path) -> Option<Value> {
    let s = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(s.trim_start_matches('\u{feff}')).ok()
}

/// (major, minor, patch) from "v0.9.0" or "basalt-v0.9.0-windows-x64".
pub fn parse_ver(s: &str) -> Option<(u32, u32, u32)> {
    let i = s.find('v')?;
    let rest = &s[i + 1..];
    let end = rest.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(rest.len());
    let mut it = rest[..end].split('.').filter(|p| !p.is_empty()).map(|p| p.parse::<u32>().ok());
    Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
}

fn ver_str(v: (u32, u32, u32)) -> String {
    format!("v{}.{}.{}", v.0, v.1, v.2)
}

pub struct Release {
    pub tag: String,
    pub zip_name: String,
    pub zip_url: String,
    /// From the release's release.json, when it ships one.
    pub sha256: Option<String>,
    pub min_driver: Option<u64>,
}

fn fallback_release() -> Release {
    Release {
        tag: FALLBACK_TAG.to_string(),
        zip_name: format!("basalt-{FALLBACK_TAG}-windows-x64.zip"),
        zip_url: format!(
            "https://github.com/jesdga95/basalt/releases/download/{FALLBACK_TAG}/basalt-{FALLBACK_TAG}-windows-x64.zip"
        ),
        sha256: None,
        min_driver: None,
    }
}

async fn latest_release(client: &reqwest::Client) -> Result<Release, String> {
    let resp = client
        .get(GH_LATEST)
        .header(reqwest::header::USER_AGENT, "basalt-monitor")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("GitHub API: HTTP {}", resp.status().as_u16()));
    }
    let json: Value = resp.json().await.map_err(|e| e.to_string())?;
    let tag = json["tag_name"].as_str().ok_or("GitHub API: no tag_name")?.to_string();
    let assets = json["assets"].as_array().cloned().unwrap_or_default();
    let name_of = |x: &Value| x["name"].as_str().unwrap_or("").to_string();
    let url_of = |x: &Value| x["browser_download_url"].as_str().map(|s| s.to_string());

    let zip = assets.iter().find(|x| name_of(x).contains("windows-x64.zip"));
    let zip_name = zip.map(name_of).unwrap_or_else(|| format!("basalt-{tag}-windows-x64.zip"));
    let zip_url = zip.and_then(url_of).unwrap_or_else(|| {
        format!("https://github.com/jesdga95/basalt/releases/download/{tag}/{zip_name}")
    });

    // release.json (newer releases): sha256 per asset + the minimum NVIDIA driver branch
    let mut sha256 = None;
    let mut min_driver = None;
    if let Some(meta_url) = assets.iter().find(|x| name_of(x) == "release.json").and_then(url_of) {
        if let Ok(r) = client.get(&meta_url).send().await {
            if let Ok(meta) = r.json::<Value>().await {
                min_driver = meta["min_driver"].as_u64();
                sha256 = meta["assets"]
                    .as_array()
                    .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(zip_name.as_str())))
                    .and_then(|x| x["sha256"].as_str())
                    .map(|s| s.to_lowercase());
            }
        }
    }
    Ok(Release { tag, zip_name, zip_url, sha256, min_driver })
}

fn sha256_file(path: &Path) -> Option<String> {
    let cmd = format!("(Get-FileHash -Algorithm SHA256 -LiteralPath '{}').Hash", path.display());
    let out = hidden("powershell").args(["-NoProfile", "-Command", &cmd]).output().ok()?;
    let h = String::from_utf8_lossy(&out.stdout).trim().to_lowercase();
    if h.len() == 64 { Some(h) } else { None }
}

/// Major version of the installed NVIDIA driver ("616.92" -> 616).
fn driver_major() -> Option<u64> {
    let out = hidden("nvidia-smi")
        .args(["--query-gpu=driver_version", "--format=csv,noheader"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).to_string();
    s.lines().next()?.trim().split('.').next()?.parse().ok()
}

/// Stream-download `url` to `dest`, resuming from an existing partial file.
/// Updates progress on `app`. Returns bytes on disk, or Err("cancelled").
async fn download(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    sink: &Sink,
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
    // 416 on a resume = the file on disk is already complete
    if existing > 0 && resp.status().as_u16() == 416 {
        return Ok(existing);
    }
    if !resp.status().is_success() {
        return Err(format!("download {label}: HTTP {}", resp.status().as_u16()));
    }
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
    sink.prog(stage, &format!("Downloading {label}…"), downloaded, grand_total, 0.0, 0);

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
            sink.prog(stage, &format!("Downloading {label}…"), downloaded, grand_total, speed, eta);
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
    let status = hidden("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &cmd])
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("Expand-Archive failed".to_string())
    }
}

/// The `basalt-v*` engine folder in `dest`; the newest version when there are several
/// (an engine update leaves the previous folder in place).
fn find_basalt_folder(dest: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dest).ok()?.flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("basalt-v"))
                .unwrap_or(false)
        })
        .max_by_key(|p| {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            (p.join("bin").join("basalt.exe").exists(), parse_ver(&name).unwrap_or((0, 0, 0)))
        })
}

pub fn find_basalt_folder_name(dir: &Path) -> Option<String> {
    find_basalt_folder(dir).and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
}

pub fn generate_bats_pub(dir: &Path, folder: &str) -> Result<(), String> {
    let _ = folder;
    generate_bats(dir)
}

pub fn generate_launcher_pub(dir: &Path, folder: &str) -> Result<(), String> {
    generate_launcher(dir, folder, "Basalt")
}

fn generate_config(dir: &Path, model_path: &Path, ctx: u64, host: &str, port: u16, alias: &str) -> Result<(), String> {
    let mp = model_path.to_string_lossy().replace('\\', "/");
    let mut cfg = json!({
        "version": 2,
        "models": [ { "alias": alias, "model": mp, "gpu": "0", "max-context": ctx, "kv": "int8" } ],
        "server": { "host": host, "port": port }
    });
    if alias == "Muse-Glimmer-1.5-30B" {
        let profile = &mut cfg["models"][0];
        profile["max-running"] = json!(4);
        profile["vision"] = json!("dynamic");
        profile["reasoning-effort"] = json!("medium");
        profile["fit-max-tokens"] = json!(true);
    }
    std::fs::write(
        dir.join("basalt_config.json"),
        serde_json::to_string_pretty(&cfg).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())
}

/// The config-driven launcher (same script as the one shipped in the Basalt folder).
const PS1_TEMPLATE: &str = r##"# basalt.ps1 - config-driven launcher for the Basalt server.
#
# Every setting lives in basalt-launch.json next to this file.
# The .bat files are thin wrappers that delegate here:
#
#   start_basalt.bat        ->  basalt.ps1 start
#   start_basalt_key.bat    ->  basalt.ps1 start --key
#   stop_basalt.bat         ->  basalt.ps1 stop
#   opencode_basalt.bat     ->  basalt.ps1 opencode
#   opencode_basalt_key.bat ->  basalt.ps1 opencode --key
#   run_bench.bat           ->  basalt.ps1 bench
#
# Usage:
#   .\basalt.ps1                                same as: start
#   .\basalt.ps1 start [--key|--no-key] [basalt serve args...]
#       --model <name>   load THIS model first (not the first config entry)
#       --pick           ask which model to load (menu) when there are several
#   .\basalt.ps1 stop                           taskkill /F /T /IM basalt.exe
#   .\basalt.ps1 restart [--key|--no-key] [args...]
#   .\basalt.ps1 status                         health of the running server
#   .\basalt.ps1 opencode [folder] [--key|--no-key]
#   .\basalt.ps1 bench [bench.py args...]       context-sweep benchmark
#   .\basalt.ps1 models                         configured models + live status
#   .\basalt.ps1 model <name>                   switch the loaded model
#   .\basalt.ps1 key on|off                     toggle api_key.enabled
#
# basalt-launch.json keys (all optional):
#   basalt_dir     folder with bin\basalt.exe        (default: basalt-v0.7.1-windows-x64)
#   server_config  server config file next to this   (default: basalt_config.json)
#   api_key        { enabled: bool, file: string }   (default: { false, api_key.txt })
#   extra_args     [string] appended to every serve  (e.g. ["--drafter","mtp"])
#   title          server window title               (default: Basalt)
#   show_window    true = server in its own window   (default: false = background, log in basalt-server.log)

[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Command = "",
    [Parameter(ValueFromRemainingArguments = $true)]
    [string[]]$Rest
)

$ErrorActionPreference = "Stop"
# [string[]] turns an unbound $Rest ($null) into one empty string; drop empties
# so they never reach `basalt serve` as a stray "" argument.
$Rest = @($Rest | Where-Object { $_ })
$root = $PSScriptRoot
if (-not $root) { $root = Split-Path -Parent $MyInvocation.MyCommand.Path }
$launchPath = Join-Path $root "basalt-launch.json"

# ---------- launch config ----------
function Read-LaunchConfig {
    $c = [pscustomobject]@{
        basalt_dir    = "basalt-v0.7.1-windows-x64"
        server_config = "basalt_config.json"
        api_enabled   = $false
        api_file      = "api_key.txt"
        extra_args    = @()
        title         = "Basalt"
        show_window   = $false
    }
    if (Test-Path $launchPath) {
        try {
            $j = Get-Content $launchPath -Raw | ConvertFrom-Json
            if ($j.basalt_dir)    { $c.basalt_dir = [string]$j.basalt_dir }
            if ($j.server_config) { $c.server_config = [string]$j.server_config }
            if ($j.title)         { $c.title = [string]$j.title }
            if ($null -ne $j.show_window) { $c.show_window = [bool]$j.show_window }
            if ($j.extra_args)    { $c.extra_args = @($j.extra_args | ForEach-Object { [string]$_ }) }
            if ($j.api_key) {
                if ($null -ne $j.api_key.enabled) { $c.api_enabled = [bool]$j.api_key.enabled }
                if ($j.api_key.file) { $c.api_file = [string]$j.api_key.file }
            }
        } catch {
            Write-Warning "basalt-launch.json is not valid JSON, using defaults: $_"
        }
    }
    return $c
}

$cfg = Read-LaunchConfig
$basaltDir = Join-Path $root $cfg.basalt_dir
$exe       = Join-Path $basaltDir "bin\basalt.exe"
$confPath  = Join-Path $root $cfg.server_config
$keyFile   = Join-Path $root $cfg.api_file
$logFile   = Join-Path $root "basalt-server.log"
# where the server's output is, for messages
$outputAt  = if ($cfg.show_window) { "the server window" } else { $logFile }

function Get-ServerBase {
    $ip = "127.0.0.1"; $port = 8080
    if (Test-Path $confPath) {
        try {
            $j = Get-Content $confPath -Raw | ConvertFrom-Json
            if ($j.server.host) { $ip = [string]$j.server.host }
            if ($j.server.port) { $port = [int]$j.server.port }
        } catch { }
    }
    if (-not $ip -or $ip -eq "0.0.0.0") { $ip = "127.0.0.1" }
    return "http://${ip}:${port}"
}

function Get-Health($BaseUrl) {
    try { return Invoke-RestMethod "$BaseUrl/health" -TimeoutSec 3 } catch { return $null }
}

function Get-AuthHeaders {
    if (Test-Path $keyFile) {
        $k = (Get-Content $keyFile -Raw).Trim()
        if ($k) { return @{ Authorization = "Bearer $k" } }
    }
    return @{}
}

function Split-Invocation {
    param([string[]]$Items, [bool]$DefaultKey)
    $useKey = $DefaultKey
    $model = ""
    $pick = $false
    $takeModel = $false
    $positional = New-Object System.Collections.Generic.List[string]
    foreach ($it in $Items) {
        if ($takeModel) { $model = $it; $takeModel = $false }
        elseif ($it -eq "--key") { $useKey = $true }
        elseif ($it -eq "--no-key") { $useKey = $false }
        elseif ($it -eq "--pick") { $pick = $true }
        elseif ($it -eq "--model") { $takeModel = $true }
        elseif ($it -like "--model=*") { $model = $it.Substring(8) }
        else { $positional.Add($it) }
    }
    return [pscustomobject]@{ useKey = $useKey; model = $model; pick = $pick; positional = $positional.ToArray() }
}

# Names of the models in the server config (alias, else the file stem).
function Get-ConfigModelNames {
    $names = @()
    if (Test-Path $confPath) {
        try {
            $j = Get-Content $confPath -Raw | ConvertFrom-Json
            foreach ($entry in $j.models) {
                $n = $entry.alias
                if (-not $n) { $n = [System.IO.Path]::GetFileNameWithoutExtension([string]$entry.model) }
                $names += [string]$n
            }
        } catch { }
    }
    return ,$names
}

# Menu: which model to load first. Returns "" when there is nothing to choose.
function Select-StartModel {
    $names = Get-ConfigModelNames
    if ($names.Count -lt 2) { return "" }
    Write-Host "Which model to load?"
    for ($i = 0; $i -lt $names.Count; $i++) { Write-Host ("  {0}) {1}" -f ($i + 1), $names[$i]) }
    while ($true) {
        $ans = Read-Host "number [1]"
        if (-not $ans) { return $names[0] }
        $n = 0
        if ([int]::TryParse($ans, [ref]$n) -and $n -ge 1 -and $n -le $names.Count) { return $names[$n - 1] }
    }
}

# The model name as the config spells it; "" (after printing the list) when unknown.
function Resolve-ModelName {
    param([string]$Name)
    $names = Get-ConfigModelNames
    foreach ($n in $names) { if ($n -ieq $Name) { return $n } }
    Write-Host "ERROR: no model '$Name' in $($cfg.server_config). Configured: $($names -join ', ')"
    return ""
}

# Wait until the freshly started server answers; $false when it exits or stays silent.
function Wait-Server {
    param($Proc)
    $base = Get-ServerBase
    Write-Host "waiting for the server to come up..."
    for ($i = 0; $i -lt 120; $i++) {
        Start-Sleep -Milliseconds 500
        if (Get-Health $base) { return $true }
        if ($Proc -and $Proc.HasExited) {
            Write-Host "ERROR: the server stopped during startup ($outputAt):"
            if (Test-Path $logFile) { Get-Content $logFile -Tail 6 -Encoding UTF8 | Write-Host }
            return $false
        }
    }
    Write-Host "ERROR: the server did not answer at $base - see $outputAt."
    return $false
}

function Start-ServerWindow {
    param([bool]$UseKey, [string[]]$Extra, [string]$Model = "")
    if (-not (Test-Path $exe)) {
        Write-Host "ERROR: basalt.exe not found: $exe"
        return 1
    }
    if ($Model) {
        $Model = Resolve-ModelName -Name $Model
        if (-not $Model) { return 1 }
    }
    $h = Get-Health (Get-ServerBase)
    if ($h) {
        if ($Model -and $h.model -ne $Model) {
            Write-Host "basalt is already running ($($h.model)) - switching to $Model."
            return (Switch-Model -Name $Model)
        }
        Write-Host "basalt is already running ($($h.model), loaded=$($h.loaded)) - nothing to do."
        return 0
    }
    $line = "`"$exe`" serve --config `"$confPath`""
    # --lazy: the server comes up with nothing loaded, so the chosen model is the
    # first (and only) load instead of loading the first config entry and swapping.
    if ($Model) { $line += " --lazy" }
    if ($UseKey) { $line += " --api-key-file `"$keyFile`"" }
    foreach ($a in $cfg.extra_args) { $line += " `"$a`"" }
    foreach ($a in $Extra)          { $line += " `"$a`"" }
    # cmd /S /c runs the line verbatim in a console of its own.
    if ($cfg.show_window) {
        # `pause` keeps the window after the server exits.
        $inner = "title $($cfg.title) & cd /d `"$basaltDir`" & $line & pause"
        $proc = Start-Process -FilePath $env:ComSpec -ArgumentList "/S", "/c", $inner -WorkingDirectory $root -PassThru
    } else {
        # No window: the output goes to basalt-server.log (the previous run's is kept as .prev).
        # A redirected Python stdout takes the ANSI code page and a block buffer: force UTF-8, unbuffered.
        if (Test-Path $logFile) { Move-Item $logFile "$logFile.prev" -Force -ErrorAction SilentlyContinue }
        $env:PYTHONIOENCODING = "utf-8"
        $env:PYTHONUNBUFFERED = "1"
        $inner = "cd /d `"$basaltDir`" & $line > `"$logFile`" 2>&1"
        $proc = Start-Process -FilePath $env:ComSpec -ArgumentList "/S", "/c", $inner -WorkingDirectory $root -WindowStyle Hidden -PassThru
    }
    Write-Host "started: basalt serve (key=$UseKey, config=$($cfg.server_config), model=$Model, extra=$($Extra -join ' '))"
    # in its own window without a chosen model there is nothing to wait for
    if ($cfg.show_window -and -not $Model) { return 0 }
    if (-not (Wait-Server -Proc $proc)) { return 1 }
    if ($Model) { return (Switch-Model -Name $Model) }
    return 0
}

# start/restart: --model wins, --pick asks, otherwise the server's default (first entry).
function Get-StartModel {
    param($Inv)
    if ($Inv.model) { return $Inv.model }
    if ($Inv.pick)  { return (Select-StartModel) }
    return ""
}

function Stop-Server {
    # taskkill writes "ERROR: ... not found" to stderr when nothing runs; with
    # EAP=Stop that would raise NativeCommandError in Windows PowerShell 5.1.
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    taskkill /F /T /IM basalt.exe 2>&1 | Out-Null
    $code = $LASTEXITCODE
    $ErrorActionPreference = $prevEap
    if ($code -eq 0)       { Write-Host "basalt stopped, VRAM freed." }
    elseif ($code -eq 128) { Write-Host "basalt is not running." }
    else                   { Write-Host "taskkill exited with code $code." }
    return $code
}

function Show-Status {
    $base = Get-ServerBase
    $h = Get-Health $base
    if (-not $h) { Write-Host "server not responding at $base"; return 1 }
    Write-Host "url:      $base"
    Write-Host "model:    $($h.model)"
    Write-Host "loaded:   $($h.loaded)   loading: $($h.loading)"
    Write-Host "context:  $($h.max_context)"
    Write-Host "images:   $($h.images)   api_key: $($h.api_key)"
    return 0
}

function Show-Models {
    if (-not (Test-Path $confPath)) { Write-Host "ERROR: config not found: $confPath"; return 1 }
    $j = Get-Content $confPath -Raw | ConvertFrom-Json
    $base = Get-ServerBase
    $live = $null
    try { $live = Invoke-RestMethod "$base/v1/models" -Headers (Get-AuthHeaders) -TimeoutSec 3 } catch { }
    $liveMap = @{}
    $liveList = @()
    if ($live -and $live.data) { foreach ($m in $live.data) { $liveMap[$m.id] = $m; $liveList += $m } }
    # no alias in the config -> the API may report the model's internal name instead
    # of the file stem; when there is exactly one of each, they are the same model.
    $oneToOne = ($liveList.Count -eq 1 -and @($j.models).Count -eq 1)
    foreach ($entry in $j.models) {
        $name = $entry.alias
        if (-not $name) { $name = [System.IO.Path]::GetFileNameWithoutExtension([string]$entry.model) }
        $exists = Test-Path ([string]$entry.model)
        $st = "?"
        if ($liveMap.ContainsKey($name)) { $st = $liveMap[$name].status.value }
        elseif ($oneToOne) { $st = $liveList[0].status.value }
        elseif ($live) { $st = "not listed" }
        $mark = " "
        if (-not $exists) { $mark = "!" }
        Write-Host ("{0} {1,-34} {2,-11} ctx={3,-8} {4}" -f $mark, $name, $st, $entry.'max-context', $entry.model)
    }
    if (-not $live) { Write-Host "(server offline at $base - statuses unknown)" }
    Write-Host "switch a model:  .\basalt.ps1 model <name>"
    return 0
}

function Switch-Model {
    param([string]$Name)
    if (-not $Name) { Write-Host "usage: .\basalt.ps1 model <name>"; return 1 }
    $base = Get-ServerBase
    try {
        $body = @{ model = $Name } | ConvertTo-Json -Compress
        $r = Invoke-RestMethod "$base/v1/load" -Method Post -ContentType "application/json" -Body $body -Headers (Get-AuthHeaders) -TimeoutSec 15
        Write-Host "swap requested: $Name"
        if ($r) { Write-Host ($r | ConvertTo-Json -Depth 5 -Compress) }
        return 0
    } catch {
        # the request can outlive its timeout while the weights load: not a failure
        # when the server says it is loading (or already serving) that model.
        $h = Get-Health $base
        if ($h -and $h.model -eq $Name -and ($h.loading -or $h.loaded)) {
            Write-Host "loading: $Name (the server keeps going - see $outputAt)"
            return 0
        }
        Write-Host "ERROR: load request failed: $_"
        return 1
    }
}

function Set-KeyFlag {
    param([string]$State)
    if (-not $State) { $State = "" }
    $State = $State.Trim().ToLower()
    if ($State -ne "on" -and $State -ne "off") { Write-Host "usage: .\basalt.ps1 key on|off"; return 1 }
    $obj = $null
    if (Test-Path $launchPath) {
        try { $obj = Get-Content $launchPath -Raw | ConvertFrom-Json } catch { $obj = $null }
    }
    if (-not $obj) {
        $obj = [pscustomobject]@{
            basalt_dir    = $cfg.basalt_dir
            server_config = $cfg.server_config
            api_key       = [pscustomobject]@{ enabled = $false; file = $cfg.api_file }
            extra_args    = @($cfg.extra_args)
            title         = $cfg.title
        }
    }
    if (-not $obj.PSObject.Properties["api_key"]) {
        $obj | Add-Member -NotePropertyName api_key -NotePropertyValue ([pscustomobject]@{ enabled = $false; file = $cfg.api_file }) -Force
    }
    if (-not $obj.api_key.PSObject.Properties["file"]) {
        $obj.api_key | Add-Member -NotePropertyName file -NotePropertyValue $cfg.api_file -Force
    }
    $obj.api_key.enabled = ($State -eq "on")
    $obj | ConvertTo-Json -Depth 6 | Set-Content -Path $launchPath -Encoding UTF8
    Write-Host "api_key.enabled = ($State -eq 'on')  ->  $launchPath"
    if ($State -eq "on" -and -not (Test-Path $keyFile)) {
        Write-Host "note: key file not found: $keyFile - create it or set api_key.file in basalt-launch.json"
    }
    return 0
}

function Start-OpenCode {
    param([string[]]$Positional, [bool]$UseKey)
    $folder = $null
    if ($Positional.Count -gt 0) { $folder = $Positional[0] }
    $base = Get-ServerBase
    $h = Get-Health $base
    if (-not $h) {
        $code = Start-ServerWindow -UseKey $UseKey -Extra @()
        if ($code -ne 0) { return $code }
    }
    Write-Host "waiting for the model to load..."
    $loaded = $false
    for ($i = 0; $i -lt 600; $i++) {
        Start-Sleep -Seconds 2
        $h = Get-Health $base
        if ($h -and $h.loaded) { $loaded = $true; break }
        if ($i % 8 -eq 7) { Write-Host "." -NoNewline }
    }
    if (-not $loaded) {
        Write-Host ""
        Write-Host "ERROR: the model did not load in time - see $outputAt."
        return 1
    }
    Write-Host ""
    if ($folder) {
        if (-not (Test-Path $folder)) { Write-Host "ERROR: folder not found: $folder"; return 1 }
        Set-Location $folder
    }
    opencode
    return 0
}

function Start-Bench {
    param([string[]]$BenchArgs)
    $py = Join-Path $basaltDir ".venv\Scripts\python.exe"
    if (-not (Test-Path $py)) {
        $found = Get-Command python -ErrorAction SilentlyContinue
        if (-not $found) { Write-Host "ERROR: no python found (expected $py)"; return 1 }
        $py = "python"
    }
    $benchPy = Join-Path $root "bench\bench.py"
    if (-not (Test-Path $benchPy)) { Write-Host "ERROR: bench\bench.py not found"; return 1 }
    & $py $benchPy @BenchArgs
    return $LASTEXITCODE
}

# ---------- dispatch ----------
$cmd = $Command.Trim().ToLower()
if (-not $cmd) { $cmd = "start" }
$known = @("start", "stop", "restart", "status", "opencode", "bench", "models", "model", "key", "help")
if ($known -notcontains $cmd) {
    # not a known command: treat everything as pass-through flags for `start`
    # (old batch behavior: start_basalt.bat --drafter mtp ...)
    $Rest = @($cmd) + $Rest
    $cmd = "start"
}

switch ($cmd) {
    "start" {
        $inv = Split-Invocation -Items $Rest -DefaultKey $cfg.api_enabled
        exit (Start-ServerWindow -UseKey $inv.useKey -Extra $inv.positional -Model (Get-StartModel $inv))
    }
    "stop" {
        exit (Stop-Server)
    }
    "restart" {
        $inv = Split-Invocation -Items $Rest -DefaultKey $cfg.api_enabled
        Stop-Server | Out-Null
        Start-Sleep -Milliseconds 1500
        exit (Start-ServerWindow -UseKey $inv.useKey -Extra $inv.positional -Model (Get-StartModel $inv))
    }
    "status" {
        exit (Show-Status)
    }
    "models" {
        exit (Show-Models)
    }
    "model" {
        $name = $null
        if ($Rest.Count -gt 0) { $name = $Rest[0] }
        exit (Switch-Model -Name $name)
    }
    "key" {
        $state = $null
        if ($Rest.Count -gt 0) { $state = $Rest[0] }
        exit (Set-KeyFlag -State $state)
    }
    "opencode" {
        $inv = Split-Invocation -Items $Rest -DefaultKey $cfg.api_enabled
        exit (Start-OpenCode -Positional $inv.positional -UseKey $inv.useKey)
    }
    "bench" {
        $code = Start-Bench -BenchArgs $Rest
        Write-Host ""
        Write-Host "results: bench\results.json (or --out)"
        $null = Read-Host "press Enter to close"
        exit $code
    }
    "help" {
        Get-Content $MyInvocation.MyCommand.Path -TotalCount 34 | Write-Host
        exit 0
    }
}
"##;

fn generate_launcher(dir: &Path, folder: &str, title: &str) -> Result<(), String> {
    std::fs::write(dir.join("basalt.ps1"), PS1_TEMPLATE).map_err(|e| e.to_string())?;
    let cfg = json!({
        "basalt_dir": folder,
        "server_config": "basalt_config.json",
        "api_key": { "enabled": false, "file": "api_key.txt" },
        "extra_args": [],
        "title": title,
        "show_window": false,
    });
    std::fs::write(
        dir.join("basalt-launch.json"),
        serde_json::to_string_pretty(&cfg).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())
}

/// Thin .bat wrappers: all logic and settings live in basalt.ps1 + basalt-launch.json.
fn generate_bats(dir: &Path) -> Result<(), String> {
    let start = "@echo off\r\nrem Thin wrapper - all settings live in basalt-launch.json, logic in basalt.ps1.\r\nrem Starts the Basalt server in the background (log: basalt-server.log); extra flags pass through.\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0basalt.ps1\" start --pick %*\r\nif errorlevel 1 pause\r\n";
    let start_key = "@echo off\r\nrem Thin wrapper - same as start_basalt.bat but forces the API key ON for this run.\r\nrem Key lives in api_key.txt (path: api_key.file in basalt-launch.json).\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0basalt.ps1\" start --key --pick %*\r\nif errorlevel 1 pause\r\n";
    let stop = "@echo off\r\nrem Thin wrapper - stop = taskkill /F /T /IM basalt.exe (logic in basalt.ps1).\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0basalt.ps1\" stop\r\nif errorlevel 1 pause\r\n";
    let oc = "@echo off\r\nrem Thin wrapper - starts the server if it is not running yet (settings in basalt-launch.json),\r\nrem waits for the model to load, then opens OpenCode in the folder you run this from (or %1).\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0basalt.ps1\" opencode %*\r\nif errorlevel 1 pause\r\n";
    let oc_key = "@echo off\r\nrem Thin wrapper - same as opencode_basalt.bat but forces the API key ON for the server.\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0basalt.ps1\" opencode --key %*\r\nif errorlevel 1 pause\r\n";
    std::fs::write(dir.join("start_basalt.bat"), start).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("start_basalt_key.bat"), start_key).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("stop_basalt.bat"), stop).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("opencode_basalt.bat"), oc).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("opencode_basalt_key.bat"), oc_key).map_err(|e| e.to_string())?;
    if dir.join("bench").join("bench.py").exists() {
        let bench = "@echo off\r\nrem Thin wrapper - context sweep benchmark against the running server (basalt.ps1 bench).\r\nrem Results: bench\\results.json. Pick a model with --model <name>.\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0basalt.ps1\" bench %*\r\n";
        std::fs::write(dir.join("run_bench.bat"), bench).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub async fn run_install(app: AppHandle, model_id: String, dir: PathBuf, cancel: Arc<AtomicBool>) {
    cancel.store(false, Ordering::Relaxed);
    let sink = Sink::Install(app.clone());
    let model = match crate::MODELS.iter().find(|m| m.id == model_id) {
        Some(m) => m,
        None => {
            sink.err("unknown model".to_string());
            return;
        }
    };

    let client = match reqwest::Client::builder().user_agent("basalt-monitor").build() {
        Ok(c) => c,
        Err(e) => {
            sink.err(format!("http client: {e}"));
            return;
        }
    };

    if let Err(e) = std::fs::create_dir_all(&dir) {
        sink.err(format!("create dir: {e}"));
        return;
    }

    // disk space pre-check (release ~110MB + model + 2GB margin)
    let need = model.size + 3_000_000_000;
    if let Some(free) = crate::check_disk_free(&dir) {
        if free < need {
            sink.err(format!("not enough disk space: need ~{} GB, free ~{} GB", need / 1_000_000_000, free / 1_000_000_000));
            return;
        }
    }

    // 1. release
    sink.prog("release", "Fetching latest release…", 0, 0, 0.0, 0);
    let rel = latest_release(&client).await.unwrap_or_else(|_| fallback_release());

    let zip_path = dir.join(format!("_{}", rel.zip_name));
    if let Err(e) = fetch_release_zip(&client, &rel, &zip_path, &sink, &cancel).await {
        if e == "cancelled" { sink.idle(); return; }
        sink.err(e);
        return;
    }

    // 2. extract
    sink.prog("extract", "Extracting Basalt…", 0, 0, 0.0, 0);
    if let Err(e) = extract_zip(&zip_path, &dir) {
        sink.err(e);
        return;
    }
    let _ = std::fs::remove_file(&zip_path);
    let basalt_folder = match find_basalt_folder(&dir) {
        Some(f) => f,
        None => {
            sink.err("basalt folder not found after extraction".to_string());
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
    if let Err(e) = download(&client, &hf_url, &model_path, &sink, "model", &label, &cancel).await {
        if e == "cancelled" { sink.idle(); return; }
        sink.err(e);
        return;
    }

    // 4. config + launcher (ps1 + launch.json) + bat wrappers
    sink.prog("config", "Generating config and launcher files…", 0, 0, 0.0, 0);
    let (host, port) = ("127.0.0.1".to_string(), 8080u16);
    if let Err(e) = generate_config(&dir, &model_path, model.ctx, &host, port, &model.name) {
        sink.err(e);
        return;
    }
    if let Err(e) = generate_launcher(&dir, &folder_name, &format!("Basalt - {}", model.name)) {
        sink.err(e);
        return;
    }
    if let Err(e) = generate_bats(&dir) {
        sink.err(e);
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
    sink.prog("done", "Install complete — Basalt is ready", 0, 0, 0.0, 0);
}

// ============================ engine update ============================

/// Download the release zip (resumable) and check it against release.json's sha256.
async fn fetch_release_zip(
    client: &reqwest::Client,
    rel: &Release,
    zip_path: &Path,
    sink: &Sink,
    cancel: &Arc<AtomicBool>,
) -> Result<(), String> {
    download(client, &rel.zip_url, zip_path, sink, "release", &format!("Basalt {}", rel.tag), cancel).await?;
    if let Some(want) = &rel.sha256 {
        sink.step("verify", "Verifying the download…");
        match sha256_file(zip_path) {
            Some(got) if &got == want => {}
            Some(got) => {
                let _ = std::fs::remove_file(zip_path);
                return Err(format!("checksum mismatch for {} (got {got}) — download removed, try again", rel.zip_name));
            }
            None => return Err("could not compute the download's checksum".to_string()),
        }
    }
    Ok(())
}

/// Folder name of the engine the launcher uses now (basalt-launch.json), else the newest `basalt-v*`.
pub fn current_engine(dir: &Path) -> Option<String> {
    if let Some(v) = read_json(&dir.join("basalt-launch.json")) {
        if let Some(f) = v["basalt_dir"].as_str() {
            if dir.join(f).join("bin").join("basalt.exe").exists() {
                return Some(f.to_string());
            }
        }
    }
    find_basalt_folder_name(dir)
}

fn engine_version(folder: &str) -> Option<(u32, u32, u32)> {
    let name = Path::new(folder).file_name().map(|n| n.to_string_lossy().to_string())?;
    parse_ver(&name)
}

/// Installed vs latest engine. Never fails: a network error comes back as "error".
pub async fn check_update(dir: &Path) -> Value {
    let cur = current_engine(dir).as_deref().and_then(engine_version);
    let mut out = json!({
        "current": cur.map(ver_str),
        "latest": Value::Null,
        "available": false,
        "error": Value::Null,
    });
    let client = match reqwest::Client::builder()
        .user_agent("basalt-monitor")
        .timeout(std::time::Duration::from_secs(15))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            out["error"] = json!(e.to_string());
            return out;
        }
    };
    match latest_release(&client).await {
        Ok(rel) => {
            let latest = parse_ver(&rel.tag);
            out["available"] = json!(match (cur, latest) {
                (Some(c), Some(l)) => l > c,
                (None, Some(_)) => true,
                _ => false,
            });
            out["latest"] = json!(rel.tag);
        }
        Err(e) => out["error"] = json!(e),
    }
    out
}

/// Pinned server dependencies: requirements.txt, else pyproject.toml's `dependencies = [...]`.
fn python_requirements(engine: &Path) -> Vec<String> {
    let clean = |l: &str| l.split('#').next().unwrap_or("").trim().to_string();
    if let Ok(s) = std::fs::read_to_string(engine.join("requirements.txt")) {
        return s.lines().map(clean).filter(|l| !l.is_empty()).collect();
    }
    let Ok(s) = std::fs::read_to_string(engine.join("pyproject.toml")) else { return Vec::new() };
    let mut out = Vec::new();
    let mut inside = false;
    for line in s.lines() {
        let t = line.trim();
        if !inside {
            inside = t.starts_with("dependencies") && t.contains('[') && !t.contains(']');
            continue;
        }
        if t.starts_with(']') {
            break;
        }
        if let Some(dep) = t.split('"').nth(1) {
            out.push(dep.to_string());
        }
    }
    out
}

/// Make the server's `.venv` in the new engine folder: `uv sync` (what Basalt documents),
/// else a plain venv + pip with the pinned packages.
fn setup_python_env(engine: &Path, old_engine: Option<&Path>) -> Result<(), String> {
    let mut notes: Vec<String> = Vec::new();
    if engine.join("uv.lock").exists() && crate::has_cmd("uv") {
        match hidden("uv").arg("sync").current_dir(engine).output() {
            Ok(o) if o.status.success() => return Ok(()),
            Ok(o) => notes.push(format!("uv sync: {}", tail(&o))),
            Err(e) => notes.push(format!("uv: {e}")),
        }
    }
    let deps = python_requirements(engine);
    if deps.is_empty() {
        notes.push("no requirements.txt / pyproject.toml dependencies found".to_string());
        return Err(format!("python environment: {}", notes.join(" ; ")));
    }
    let venv = engine.join(".venv");
    let mut bases: Vec<PathBuf> = Vec::new();
    if let Some(old) = old_engine {
        let p = old.join(".venv").join("Scripts").join("python.exe");
        if p.exists() {
            bases.push(p);
        }
    }
    bases.push(PathBuf::from("python"));
    bases.push(PathBuf::from("py"));
    let mut made = false;
    for b in &bases {
        match hidden(b).args(["-m", "venv", "--clear"]).arg(&venv).output() {
            Ok(o) if o.status.success() => {
                made = true;
                break;
            }
            Ok(o) => notes.push(format!("{} -m venv: {}", b.display(), tail(&o))),
            Err(e) => notes.push(format!("{}: {e}", b.display())),
        }
    }
    if !made {
        return Err(format!(
            "python environment: {} — install uv (https://docs.astral.sh/uv) or Python 3.12+ and retry",
            notes.join(" ; ")
        ));
    }
    let py = venv.join("Scripts").join("python.exe");
    match hidden(&py)
        .args(["-m", "pip", "install", "--disable-pip-version-check"])
        .args(&deps)
        .current_dir(engine)
        .output()
    {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!("pip install: {}", tail(&o))),
        Err(e) => Err(format!("pip: {e}")),
    }
}

/// DLLs the release zip does not carry (cuBLAS 13, FFmpeg): take them from the old engine's bin.
fn carry_over_dlls(old_bin: &Path, new_bin: &Path) -> Result<usize, String> {
    let mut n = 0;
    let Ok(entries) = std::fs::read_dir(old_bin) else { return Ok(0) };
    for e in entries.flatten() {
        let p = e.path();
        let is_dll = p.extension().map(|x| x.to_string_lossy().eq_ignore_ascii_case("dll")).unwrap_or(false);
        let Some(name) = p.file_name() else { continue };
        let dest = new_bin.join(name);
        if is_dll && !dest.exists() {
            std::fs::copy(&p, &dest).map_err(|e| format!("copy {}: {e}", p.display()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// `basalt config check FILE` with the new engine: Some(errors) when it refuses the config.
/// Reads the file only — no server, no model load, no GPU.
fn config_refused(engine: &Path, config: &Path) -> Option<String> {
    if !config.exists() {
        return None;
    }
    let out = hidden(engine.join("bin").join("basalt.exe"))
        .args(["config", "check"])
        .arg(config)
        .current_dir(engine)
        .output()
        .ok()?;
    // 0 = fine, 1 = errors, 2 = could not be checked (older engines have no such command)
    if out.status.code() == Some(1) { Some(tail(&out)) } else { None }
}

/// Point the launcher at `folder` (basalt-launch.json keeps every other setting).
fn switch_engine(dir: &Path, folder: &str) -> Result<(), String> {
    let path = dir.join("basalt-launch.json");
    if path.exists() {
        let mut v = read_json(&path).ok_or("basalt-launch.json is not valid JSON — fix it and retry")?;
        v["basalt_dir"] = json!(folder);
        return std::fs::write(&path, serde_json::to_string_pretty(&v).unwrap_or_default())
            .map_err(|e| e.to_string());
    }
    generate_launcher(dir, folder, "Basalt")?;
    if !dir.join("start_basalt.bat").exists() {
        generate_bats(dir)?;
    }
    Ok(())
}

/// Update the Basalt engine to the latest release. The new version is unpacked beside the
/// old one and the launcher is switched only when everything is ready, so a failed or
/// cancelled update leaves the working setup untouched; the old folder stays for rollback.
/// A running server is not interrupted — it picks the new engine up at its next start.
pub async fn run_update(sink: Sink, dir: PathBuf, cancel: Arc<AtomicBool>) -> bool {
    cancel.store(false, Ordering::Relaxed);
    match update_inner(&sink, &dir, &cancel).await {
        Ok(msg) => {
            sink.done(&msg);
            true
        }
        Err(e) if e == "cancelled" => {
            sink.idle();
            false
        }
        Err(e) => {
            sink.err(e);
            false
        }
    }
}

async fn update_inner(sink: &Sink, dir: &Path, cancel: &Arc<AtomicBool>) -> Result<String, String> {
    sink.step("check", "Checking the latest Basalt release…");
    let client = reqwest::Client::builder()
        .user_agent("basalt-monitor")
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let rel = latest_release(&client).await?;
    let latest = parse_ver(&rel.tag).ok_or_else(|| format!("unexpected release tag {}", rel.tag))?;
    let old_folder = current_engine(dir);
    let cur = old_folder.as_deref().and_then(engine_version);
    if let Some(c) = cur {
        if latest <= c {
            return Ok(format!("Basalt {} is already the latest", ver_str(c)));
        }
    }
    if let (Some(min), Some(have)) = (rel.min_driver, driver_major()) {
        if have < min {
            return Err(format!(
                "Basalt {} needs an NVIDIA driver of the R{min} branch or newer (installed: {have}) — update the driver first",
                rel.tag
            ));
        }
    }
    if let Some(free) = crate::check_disk_free(dir) {
        if free < 3_000_000_000 {
            return Err(format!("not enough disk space: need ~3 GB, free ~{:.1} GB", free as f64 / 1e9));
        }
    }

    let zip_path = dir.join(format!("_{}", rel.zip_name));
    fetch_release_zip(&client, &rel, &zip_path, sink, cancel).await?;

    sink.step("extract", &format!("Extracting Basalt {}…", rel.tag));
    extract_zip(&zip_path, dir)?;
    let folder = rel.zip_name.trim_end_matches(".zip").to_string();
    let engine = dir.join(&folder);
    if !engine.join("bin").join("basalt.exe").exists() {
        return Err(format!("{folder}\\bin\\basalt.exe not found after extraction"));
    }
    let _ = std::fs::remove_file(&zip_path);

    let old_engine = old_folder.as_ref().map(|f| dir.join(f));
    if let Some(old) = &old_engine {
        sink.step("deps", "Carrying over cuBLAS / FFmpeg DLLs…");
        carry_over_dlls(&old.join("bin"), &engine.join("bin"))?;
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }

    sink.step("python", "Setting up the server's Python environment…");
    let (eng, old) = (engine.clone(), old_engine.clone());
    tauri::async_runtime::spawn_blocking(move || setup_python_env(&eng, old.as_deref()))
        .await
        .map_err(|e| e.to_string())??;
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".to_string());
    }

    sink.step("config", "Checking basalt_config.json against the new engine…");
    if let Some(errors) = config_refused(&engine, &dir.join("basalt_config.json")) {
        return Err(format!(
            "Basalt {} refuses basalt_config.json, the launcher still uses the old engine: {errors}",
            rel.tag
        ));
    }

    switch_engine(dir, &folder)?;
    Ok(match cur {
        Some(c) => format!("Basalt {} installed (was {}) — restart the server to use it", rel.tag, ver_str(c)),
        None => format!("Basalt {} installed — restart the server to use it", rel.tag),
    })
}
