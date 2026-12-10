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

pub fn generate_bats_pub(dir: &Path, folder: &str) -> Result<(), String> {
    let _ = folder;
    generate_bats(dir)
}

pub fn generate_launcher_pub(dir: &Path, folder: &str) -> Result<(), String> {
    generate_launcher(dir, folder, "Basalt")
}

fn generate_config(dir: &Path, model_path: &Path, ctx: u64, host: &str, port: u16, alias: &str) -> Result<(), String> {
    let mp = model_path.to_string_lossy().replace('\\', "/");
    let cfg = json!({
        "version": 2,
        "models": [ { "alias": alias, "model": mp, "gpu": "0", "max-context": ctx, "kv": "int8" } ],
        "server": { "host": host, "port": port }
    });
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
    }
    if (Test-Path $launchPath) {
        try {
            $j = Get-Content $launchPath -Raw | ConvertFrom-Json
            if ($j.basalt_dir)    { $c.basalt_dir = [string]$j.basalt_dir }
            if ($j.server_config) { $c.server_config = [string]$j.server_config }
            if ($j.title)         { $c.title = [string]$j.title }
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

# Wait until the freshly started server answers, then ask it to load $Name.
function Wait-AndLoadModel {
    param([string]$Name)
    $base = Get-ServerBase
    Write-Host "waiting for the server to come up..."
    for ($i = 0; $i -lt 120; $i++) {
        Start-Sleep -Milliseconds 500
        if (Get-Health $base) { return (Switch-Model -Name $Name) }
    }
    Write-Host "ERROR: the server did not answer at $base - see the server window."
    return 1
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
    # cmd /S /c: the outer quotes added by Start-Process are stripped, the line
    # runs verbatim in a fresh console; `pause` keeps the window after the server exits.
    $inner = "title $($cfg.title) & cd /d `"$basaltDir`" & $line & pause"
    Start-Process -FilePath $env:ComSpec -ArgumentList "/S", "/c", $inner -WorkingDirectory $root
    Write-Host "started: basalt serve (key=$UseKey, config=$($cfg.server_config), model=$Model, extra=$($Extra -join ' '))"
    if ($Model) { return (Wait-AndLoadModel -Name $Model) }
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
            Write-Host "loading: $Name (the server keeps going - watch its window)"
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
        Write-Host "ERROR: the model did not load in time - see the server window."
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
        Get-Content $MyInvocation.MyCommand.Path -TotalCount 33| Write-Host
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
    });
    std::fs::write(
        dir.join("basalt-launch.json"),
        serde_json::to_string_pretty(&cfg).unwrap_or_default(),
    )
    .map_err(|e| e.to_string())
}

/// Thin .bat wrappers: all logic and settings live in basalt.ps1 + basalt-launch.json.
fn generate_bats(dir: &Path) -> Result<(), String> {
    let start = "@echo off\r\nrem Thin wrapper - all settings live in basalt-launch.json, logic in basalt.ps1.\r\nrem Starts the Basalt server in its own window; extra flags pass through.\r\npowershell -NoProfile -ExecutionPolicy Bypass -File \"%~dp0basalt.ps1\" start --pick %*\r\nif errorlevel 1 pause\r\n";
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

    // 4. config + launcher (ps1 + launch.json) + bat wrappers
    set_prog(&app, "config", "Generating config and launcher files…", 0, 0, 0.0, 0);
    let (host, port) = ("127.0.0.1".to_string(), 8080u16);
    if let Err(e) = generate_config(&dir, &model_path, model.ctx, &host, port, &model.name) {
        set_err(&app, e);
        return;
    }
    if let Err(e) = generate_launcher(&dir, &folder_name, &format!("Basalt - {}", model.name)) {
        set_err(&app, e);
        return;
    }
    if let Err(e) = generate_bats(&dir) {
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
