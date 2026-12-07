# Build basalt-monitor.exe (release).
#
# Handles the MSVC-vs-MSYS2 quirk: if a MinGW g++ is on PATH (e.g. C:\msys64), the `cc` crate
# (via vswhom-sys) compiles with GCC and fails to link under MSVC. This script loads the VC
# environment and forces `cc` to use cl.exe.
#
#   .\build.ps1                     # build only -> target\release\basalt-monitor.exe
#   .\build.ps1 -DeployTo "C:\x\basalt-monitor.exe"   # build + copy the exe
param([string]$DeployTo = "")

$ErrorActionPreference = "Stop"
$proj = $PSScriptRoot
$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path

$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$vs = & $vswhere -latest -property installationPath
$bat = Join-Path $vs "VC\Auxiliary\Build\vcvars64.bat"
$cmdLine = "call `"$bat`" >nul 2>&1 && set"
& cmd /c $cmdLine | ForEach-Object {
  if ($_ -match '^([^=]+)=(.*)$') {
    $n = $matches[1]; $v = $matches[2]          # save $v BEFORE the inner -match
    if ($n -match '^[A-Za-z0-9_]+$') { Set-Item -Path "env:$n" -Value $v }
  }
}
$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path

$cl = (Get-Command cl.exe -ErrorAction SilentlyContinue).Source
if ($cl) {
  $env:CC_x86_64_pc_windows_msvc = $cl
  $env:CXX_x86_64_pc_windows_msvc = $cl
} else {
  Write-Warning "cl.exe not found; vswhom-sys may fail to link"
}

Set-Location $proj
cargo build --release
if ($LASTEXITCODE -ne 0) { Write-Host "BUILD FAILED"; exit 1 }

$exe = Join-Path $proj "target\release\basalt-monitor.exe"
$mb = [math]::Round((Get-Item $exe).Length / 1MB, 2)
Write-Host "OK: $exe ($mb MB)"
if ($DeployTo) {
  Copy-Item $exe $DeployTo -Force
  Write-Host "deployed -> $DeployTo"
}
