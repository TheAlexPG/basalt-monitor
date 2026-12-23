# Basalt Monitor

An industrial-style **system-tray monitor** for the **Basalt** local LLM
inference server (OpenAI-compatible API). A thin-client **Rust + Tauri** app that watches the
server lifecycle and shows live stats — request throughput, cache-hit rate, GPU/VRAM, expert-cache
tiers and a recent-request table — plus one-click launchers for the server's batch scripts.

> Single self-contained `.exe`. No install, no runtime deps beyond WebView2 (present on Windows 10/11).

## Features

- **Lifecycle aware** — tracks the server automatically: `OFFLINE → LOADING (weight progress) → IDLE → GENERATING`.
- **Live metrics** (polled from `GET /metrics` + `/health` once per second):
  - decode / prefill throughput with a 60 s chart and sparkline
  - **prefix cache hit %**, reused-token totals, conversation-cache stats
  - per-request table (tokens, reuse %, tok/s, finish reason) and session totals
  - expert-cache tier map (VRAM / peer / RAM / SSD) and lookups/s
  - GPU load, VRAM, power, temperature, PCIe, CPU and RAM gauges
- **System tray** — hexagon icon whose status dot changes colour (green / amber / red).
  - **Left click**: show / hide the window. **Right click**: menu — *Open · Stop Basalt · Server log · Exit*.
- **Batch launchers** (the `.bat` files are never modified, only executed):
  - `▶ Start`    → `start_basalt.bat` (the server runs in the background, no console window; its output
    goes to `basalt-server.log` — the `SERVER LOG` chip opens it. `"show_window": true` in
    `basalt-launch.json` brings the window back)
  - `■ Stop`     → `stop_basalt.bat` (runs hidden — `taskkill`, no "press any key" window)
  - `⚡ Bench`    → `run_bench.bat`
  - `◧ OpenCode` → `opencode_basalt.bat`
- **Engine update** — the `⟳ Engine` button shows the installed Basalt version and lights up
  (`v0.9.0 → v0.10.0`) when GitHub has a newer release; two clicks update it (see
  [Updating the Basalt engine](#updating-the-basalt-engine)).
- **LAN / remote access** — the `⇄ LAN` button flips `server.host` between `127.0.0.1` and
  `0.0.0.0` and restarts Basalt; footer chips show ready-to-copy **Tailscale / LAN URLs**
  (`http://<ip>:8080/v1`).
- **Free the GPU when you are not using it:**
  - `⏏` on the loaded model chip unloads it now (`POST /v1/unload`); the server keeps running and
    the next request to that model loads it again.
  - The **`авто ⏏ 20 хв`** checkbox next to the chips makes Basalt unload a model by itself after
    20 minutes without requests (`"engine": {"idle-unload": 1200}` in `basalt_config.json`).
    The server reads this only at start, so toggling it restarts an idle Basalt with the same model
    loaded; while a request runs the checkbox refuses and changes nothing.
- **Model & concurrency insight** — MODALITY / VISION chips (input modalities + vision status),
  a `×N PAR` badge and `SLOT n/total` readout for parallel requests.
- **Industrial UI** — dark charcoal + amber, hazard stripes, rivets, Chakra Petch / Rajdhani /
  JetBrains Mono, canvas-drawn charts. Drag the window by its header.

## Requirements

- **Windows 10/11** (x64) with **WebView2** runtime (ships with Windows).
- To **build**: Rust (MSVC toolchain) and Visual Studio Build Tools. On machines that also have
  MSYS2/MinGW on `PATH`, use `build.ps1` — it loads the VC environment and forces the `cc` crate
  to use `cl.exe` (otherwise `vswhom-sys` compiles with GCC and fails to link under MSVC).

## Build

```powershell
# one-time asset generation (fonts + icons), needs Node.js and internet for fonts:
node tools\gen_icons.js
node tools\gen_fonts.js

# build (handles the MSVC-vs-MSYS2 quirk); optionally deploy the exe elsewhere:
.\build.ps1
.\build.ps1 -DeployTo "C:\path\to\basalt-monitor.exe"
```

Output: `target\release\basalt-monitor.exe`.

## Usage

1. Place `basalt-monitor.exe` in the folder that contains your Basalt `start_basalt.bat` /
   `stop_basalt.bat` / `run_bench.bat` and `basalt_config.json` (the app looks there, then walks up
   parent folders).
2. Run it. The window opens and a hexagon icon appears in the tray (may be under the overflow ▲).
3. `—` hides to tray, `✕` exits. Use the tray icon or the `▶ / ■ / ⚡ / ◧` buttons to control the server.

The server host/port are read from `basalt_config.json` (`server.host`, `server.port`); it defaults
to `127.0.0.1:8080`.

## First run — universal setup

The app is portable (no hard-coded paths). On launch it looks for Basalt next to the
`.exe` (walking up parent folders) and in a saved setting (`%APPDATA%\basalt-monitor\settings.json`).

- **Basalt found** → the monitor works as described above.
- **Basalt not found** → a **Setup** panel appears:
  - system checks — GPU (warns if not an NVIDIA Blackwell / RTX 50xx, which Basalt requires),
    free disk, OpenCode, Node/npm;
  - **"I already have Basalt"** → type the folder path → *Connect* (validates `bin\basalt.exe`,
    generates the missing `.bat` launchers, saves the folder);
  - **"Or install Basalt + a model"** → pick a model (14 choices, 14 GB – 428 GB, including **Mistral 5 Nano**, which needs Basalt 0.9+, and **Muse Glimmer 1.5 30B**, which needs Basalt 0.10+), an install
    folder (default `%USERPROFILE%\Basalt`) → *Download & Install*. It fetches the latest Basalt
    release from GitHub, extracts it, downloads the model from Hugging Face with **resume + live
    progress + cancel**, then generates `basalt_config.json` and the `.bat` launchers.
- The **OpenCode** button detects whether OpenCode is installed; if not, it becomes
  **Install OpenCode** (runs `npm i -g @opencode/cli` when Node is present, otherwise opens
  opencode.ai).

The launcher buttons (Start / Stop / Bench / OpenCode) run the `.bat` files in that folder; they
are disabled until a Basalt folder is set.

## Updating the Basalt engine

`⟳ Engine` checks `jesdga95/basalt` releases at start and every 6 hours. When a newer one exists the
button shows `current → latest`; click it, then click again to confirm. The update:

1. downloads the `windows-x64` zip (resumable) and verifies it against the release's `release.json` sha256;
2. unpacks it **beside** the current engine folder (`basalt-vX.Y.Z-windows-x64`);
3. copies the DLLs the zip does not carry (cuBLAS 13, FFmpeg) from the old `bin\`;
4. makes the server's `.venv` — `uv sync` when [uv](https://docs.astral.sh/uv) is installed, else
   `python -m venv` + `pip install` of the pinned packages;
5. runs `basalt config check` on your `basalt_config.json` with the new engine;
6. only then points `basalt-launch.json` (`basalt_dir`) at the new folder.

Models and `basalt_config.json` are not touched, a running server keeps running (the new engine is
used from its next start), and a failed update leaves the launcher on the old engine. The old folder
stays in place: to roll back, set `basalt_dir` in `basalt-launch.json` back to it; delete it when
you no longer need it.

Headless, e.g. from a script (progress goes to stdout when it is redirected):

```powershell
.\basalt-monitor.exe --check-update  [basalt folder] | Out-String
.\basalt-monitor.exe --update-engine [basalt folder] | Out-String
```

## Using Basalt from other devices

Basalt is already an OpenAI-compatible server — no proxy required.

1. Press **⇄ LAN** in the monitor: it flips `server.host` to `0.0.0.0` and restarts Basalt
   (allow it through Windows Firewall when prompted).
2. The footer shows ready-to-use URLs — click one to copy it:
   - **TS** — your Tailscale address; works from anywhere (encrypted mesh, no port forwarding);
   - **LAN** — your local-network address.
3. On any other device (Tailscale installed for the TS URL), point an OpenAI-compatible client
   at `http://<ip>:8080/v1`.

Set concurrency in `basalt_config.json` (`max-running`, e.g. `8`); the monitor then shows
`SLOT n/8` in the status bar and a `×N PAR` badge while several requests run at once.

## How it works

- **Backend (Rust / Tauri v2):** a background task polls `/metrics` and `/health` every second,
  derives the server state, updates the tray icon, and stores the latest snapshot. The frontend
  pulls it via a `get_state` command; launcher buttons call `launch`, which runs `basalt.ps1`
  (config-driven, settings in `basalt-launch.json`) or falls back to the classic `.bat` wrappers.
  The model chips call `load_model` → `POST /v1/load` to swap the loaded model without a restart.
  While the server is offline a chip click starts it with that model (`basalt.ps1 start --model NAME`:
  the server starts `--lazy` and loads the chosen model first, so there is no load-then-swap wait);
  `▶ Start Basalt` asks for that choice when the config has several models.
  `⏏` calls `unload_model` → `POST /v1/unload`; the auto-unload checkbox calls `set_auto_unload`,
  which edits `engine.idle-unload` and restarts the server (`--model NAME`, or `--lazy` when no model
  was loaded).
- **Frontend:** plain HTML/CSS/JS (no bundler), embedded into the `.exe`. Talks to Rust through
  `window.__TAURI_INTERNALS__.invoke`. Charts and gauges are drawn on `<canvas>` / SVG.

## Project layout

```
src/main.rs          Tauri app: tray, monitor task, launcher + window + LAN/net-url commands
src/installer.rs     download / extract / HF model fetch / config + bat generation / engine update
frontend/            index.html, style.css, app.js, fonts.css, fonts/
capabilities/        tauri capability (core:default)
icons/               tray PNGs (ok/warn/bad) + app.ico / icon.ico
tools/               gen_icons.js, gen_fonts.js (asset generators)
tauri.conf.json      window + build config
build.ps1            MSVC-safe release build
```

## License

MIT — see [LICENSE](LICENSE).
