/* ============ Basalt Monitor frontend ============ */
const Internals = window.__TAURI_INTERNALS__;
const invoke = (cmd, args) => Internals.invoke(cmd, args || {});

const $ = s => document.querySelector(s);
const clamp = (v, a, b) => Math.max(a, Math.min(b, v));
const fmtInt = n => Math.round(n).toLocaleString('en-US');
const fmtK = n => n >= 1e6 ? (n / 1e6).toFixed(1) + 'M' : n >= 1e3 ? (n / 1e3).toFixed(1) + 'K' : String(Math.round(n));
const gib = b => (b / 1073741824).toFixed(1);
const txt = (id, v) => { $(id).textContent = v; };
const html = (id, v) => { $(id).innerHTML = v; };

let status = 'connecting';
let upSince = null;
let hist = new Array(60).fill(0);
let serverAddr = '127.0.0.1:8080';
let metaModel = '';
let lastGen = null;      // last seen "live" object for the gen row
let hexCells = [];

/* ---------- static build ---------- */
(function buildHex() {
  const f = $('#hexfield');
  for (let i = 0; i < 264; i++) {
    const d = document.createElement('span');
    d.className = 'hex';
    f.appendChild(d);
    hexCells.push(d);
  }
})();

/* ---------- charts ---------- */
function fitCanvas(cv, h) {
  const dpr = window.devicePixelRatio || 1;
  const w = cv.clientWidth || cv.width;
  cv.width = w * dpr; cv.height = h * dpr;
  const g = cv.getContext('2d');
  g.setTransform(dpr, 0, 0, dpr, 0, 0);
  return { g, W: w, H: h };
}
function cssVar(name) { return getComputedStyle(document.documentElement).getPropertyValue(name).trim(); }
function toRgba(hex, a) {
  hex = (hex || '').trim().replace('#', '');
  if (hex.length === 3) hex = hex.split('').map(c => c + c).join('');
  const n = parseInt(hex, 16) || 0;
  return `rgba(${(n >> 16) & 255},${(n >> 8) & 255},${n & 255},${a})`;
}
function drawChart() {
  const cv = $('#chart');
  const { g, W, H } = fitCanvas(cv, 132);
  const acc = cssVar('--accent'), muted = cssVar('--muted'), line = cssVar('--line');
  g.clearRect(0, 0, W, H);
  const padL = 36, padR = 10, padT = 10, padB = 16;
  const w = W - padL - padR, h = H - padT - padB;
  const ymax = Math.max(600, Math.ceil(Math.max(...hist, 1) / 100) * 100 + 100);
  const X = i => padL + w * i / (hist.length - 1);
  const Y = v => padT + h * (1 - v / ymax);

  g.font = '8.5px "JetBrains Mono", monospace';
  g.lineWidth = 1;
  for (let i = 0; i <= 4; i++) {
    const y = Math.round(padT + h * (1 - i / 4)) + .5;
    g.strokeStyle = toRgba(line || '#2b2b32', 1);
    g.beginPath(); g.moveTo(padL, y); g.lineTo(W - padR, y); g.stroke();
    g.fillStyle = muted; g.textAlign = 'right';
    g.fillText(String(Math.round(ymax * i / 4)), padL - 5, y + 3);
  }
  g.textAlign = 'left'; g.fillText('-60s', padL, H - 4);
  g.textAlign = 'right'; g.fillText('now', W - padR, H - 4);

  if (status === 'off') {
    g.strokeStyle = toRgba(muted, .6); g.setLineDash([5, 5]);
    g.beginPath(); g.moveTo(padL, Y(0)); g.lineTo(W - padR, Y(0)); g.stroke();
    g.setLineDash([]);
    g.fillStyle = muted; g.textAlign = 'center';
    g.font = '600 11px "Chakra Petch", sans-serif';
    g.fillText('N O   S I G N A L', padL + w / 2, padT + h / 2);
    return;
  }

  g.beginPath();
  g.moveTo(X(0), Y(hist[0]));
  for (let i = 1; i < hist.length; i++) g.lineTo(X(i), Y(hist[i]));
  g.strokeStyle = acc; g.lineWidth = 2;
  g.shadowColor = acc; g.shadowBlur = 8;
  g.stroke();
  g.shadowBlur = 0;
  g.lineTo(X(hist.length - 1), padT + h); g.lineTo(X(0), padT + h); g.closePath();
  const grad = g.createLinearGradient(0, padT, 0, padT + h);
  grad.addColorStop(0, toRgba(acc, .28)); grad.addColorStop(1, toRgba(acc, 0));
  g.fillStyle = grad; g.fill();

  const last = hist[hist.length - 1];
  g.fillStyle = acc;
  g.beginPath(); g.arc(X(hist.length - 1), Y(last), 3, 0, 7); g.fill();
  if (last > 0) {
    g.font = '600 9.5px "JetBrains Mono", monospace'; g.textAlign = 'right';
    g.fillText(last.toFixed(0), X(hist.length - 1) - 6, Y(last) - 6);
  }
}
function drawSpark() {
  const cv = $('#spark');
  const { g, W, H } = fitCanvas(cv, 46);
  const acc = cssVar('--accent');
  g.clearRect(0, 0, W, H);
  const ymax = Math.max(600, Math.max(...hist, 1));
  const X = i => 2 + (W - 4) * i / (hist.length - 1);
  const Y = v => H - 4 - (H - 10) * (v / ymax);
  g.beginPath(); g.moveTo(X(0), Y(hist[0]));
  for (let i = 1; i < hist.length; i++) g.lineTo(X(i), Y(hist[i]));
  g.strokeStyle = acc; g.lineWidth = 1.5; g.shadowColor = acc; g.shadowBlur = 5; g.stroke(); g.shadowBlur = 0;
  g.lineTo(X(hist.length - 1), H - 2); g.lineTo(X(0), H - 2); g.closePath();
  const grad = g.createLinearGradient(0, 0, 0, H);
  grad.addColorStop(0, toRgba(acc, .25)); grad.addColorStop(1, toRgba(acc, 0));
  g.fillStyle = grad; g.fill();
}

/* ---------- hardware ---------- */
const C_RING = 194.8;
function setRing(ringId, numId, pct) {
  $(ringId).style.strokeDashoffset = (C_RING * (1 - clamp(pct, 0, 100) / 100)).toFixed(1);
  txt(numId, Math.round(pct));
}
function setFill(id, pct) { $(id).style.width = clamp(pct, 0, 100).toFixed(1) + '%'; }

function bindHardware(d) {
  const hw = d.hardware, hs = d.hardware_static;
  if (!hw) return;
  const g = (hw.gpus || [])[0];
  if (hs && hs.gpus && hs.gpus[0]) txt('#hwName', hs.gpus[0].name);
  if (hs) txt('#hwStatic', `DRIVER ${hs.driver || '—'} · CUDA ${hs.cuda || '—'}`);
  if (hs && hs.threads) txt('#cpuCap', hs.threads + ' threads');
  if (g) {
    setRing('#gpuRing', '#gpuNum', g.util || 0);
    setFill('#vramFill', (g.mem_used / (g.mem_total || 1)) * 100);
    txt('#vramVal', `${gib(g.mem_used || 0)} / ${gib(g.mem_total || 0)} GiB`);
    const plim = g.power_limit || 600;
    setFill('#powFill', (g.power || 0) / plim * 100);
    txt('#powVal', `${Math.round(g.power || 0)} / ${Math.round(plim)} W`);
    setFill('#tmpFill', g.temp || 0);
    txt('#tmpVal', `${Math.round(g.temp || 0)} °C`);
    $('#tmpFill').classList.toggle('hot', (g.temp || 0) > 80);
    txt('#pcieRx', (g.pcie_rx_mb || 0).toFixed(1));
    txt('#pcieTx', (g.pcie_tx_mb || 0).toFixed(1));
    txt('#smClock', Math.round(g.sm_clock || 0));
    txt('#memClock', Math.round(g.mem_clock || 0));
    const vp = g.vram_parts;
    if (vp) {
      txt('#vpExperts', gib(vp.experts || 0) + 'G');
      txt('#vpKv', Math.round((vp.kv || 0) / 1048576) + 'M');
      txt('#vpOther', gib(vp.other || 0) + 'G');
    }
  }
  setRing('#cpuRing', '#cpuNum', hw.cpu || 0);
  setFill('#ramFill', (hw.ram_used / (hw.ram_total || 1)) * 100);
  txt('#ramVal', `${gib(hw.ram_used || 0)} / ${gib(hw.ram_total || 0)} GiB`);
}

/* ---------- requests table ---------- */
function chipClass(finish) {
  if (finish === 'stop') return 'stop';
  if (finish === 'length') return 'length';
  return 'err';
}
function bindTable(d) {
  const tb = $('#reqBody');
  for (const tr of [...tb.querySelectorAll('tr:not(#liveRow)')]) tr.remove();
  const reqs = d.requests || [];
  txt('#reqMeta', `RECENT ${Math.min(reqs.length, 6)} / ${fmtInt((d.totals || {}).requests || 0)}`);
  for (const r of reqs.slice(0, 6)) {
    const reuse = r.prompt_tokens ? (r.reused / r.prompt_tokens * 100) : 0;
    const wpx = clamp((r.decode_tok_s || 0) / 700 * 46, 3, 46);
    const tr = document.createElement('tr');
    tr.innerHTML =
      `<td>${r.id || '—'}</td><td>${fmtInt(r.prompt_tokens || 0)}</td><td>${reuse.toFixed(1)}%</td>` +
      `<td>${fmtInt(r.output_tokens || 0)}</td>` +
      `<td><span class="mini" style="width:${wpx.toFixed(0)}px"></span>${(r.decode_tok_s || 0).toFixed(1)}</td>` +
      `<td><span class="chip ${chipClass(r.finish)}">${r.finish || '—'}</span></td>`;
    tb.appendChild(tr);
  }
}
function bindLiveRow(d) {
  const lv = d.live || {};
  if (!lv.generated && !lv.tok_s) { $('#liveRow').style.display = 'none'; return; }
  $('#liveRow').style.display = '';
  txt('#livePrompt', fmtInt(lv.prompt_tokens || 0));
  txt('#liveReuse', '—');
  txt('#liveOut', fmtInt(lv.generated || 0));
  txt('#liveRate', (lv.tok_s || 0).toFixed(1));
}

/* ---------- experts ---------- */
function bindExperts(d) {
  const em = d.experts_map || {};
  const eng = d.engine || {};
  const tier = em.tier || [];
  const routed = em.routed || [];
  if (eng.expert_total) txt('#expertTotal', fmtInt(eng.expert_total));
  if (eng.expert_cache_mib) txt('#expertCache', (eng.expert_cache_mib / 1024).toFixed(1) + ' GiB');
  const counts = [0, 0, 0, 0];
  let lookups = 0;
  for (let i = 0; i < tier.length; i++) counts[clamp(tier[i], 0, 3)]++;
  for (const r of routed) lookups += r || 0;
  txt('#lookups', fmtInt(lookups));
  const len = tier.length || 1;
  txt('#lgVram', fmtInt(counts[0]) + ` (${(counts[0] / len * 100).toFixed(0)}%)`);
  txt('#lgPeer', fmtInt(counts[1]));
  txt('#lgRam', fmtInt(counts[2]));
  txt('#lgSsd', fmtInt(counts[3]));
  const busy = status === 'gen';
  for (let i = 0; i < hexCells.length; i++) {
    const c = hexCells[i];
    const t = tier.length ? clamp(tier[i % tier.length], 0, 3) : 0;
    c.style.background = `var(--hex${t})`;
    c.style.opacity = tier.length ? (busy ? (.45 + Math.random() * .55).toFixed(2) : '.8') : '.25';
  }
}

/* ---------- main data bind ---------- */
function bindData(d, h) {
  const eng = d.engine || {};
  const lv = d.live || {};
  const totals = d.totals || {};
  const reqs = d.requests || [];
  const best = d.best || {};
  lastGen = lv;

  if (eng.version) txt('#tbver', 'v' + eng.version);
  metaModel = [
    eng.model || '—',
    eng.quant ? eng.quant.toUpperCase() : null,
    eng.kv ? 'KV ' + String(eng.kv).toUpperCase() : null,
    eng.max_context ? (eng.max_context >= 1048576 ? (eng.max_context / 1048576) + 'M CTX' : fmtK(eng.max_context) + ' CTX') : null,
  ].filter(Boolean).join(' · ');

  /* history chart */
  const h60 = (d.history && d.history.tok_s) || [];
  hist = h60.slice(-60);
  while (hist.length < 60) hist.unshift(0);

  /* hero */
  if (status === 'gen') {
    txt('#heroLabel', 'DECODE — LIVE');
    txt('#tokRate', (lv.tok_s || 0).toFixed(1));
    txt('#heroSub', `${fmtInt(lv.generated || 0)} tok generated · ${(lv.elapsed_s || 0).toFixed(1)}s · ${(lv.phase || 'answering')}`);
  } else if (status === 'idle' && reqs.length) {
    const r = reqs[0];
    txt('#heroLabel', 'DECODE — LAST REQUEST');
    txt('#tokRate', (r.decode_tok_s || 0).toFixed(1));
    txt('#heroSub', `${r.id || '—'} · ${fmtInt(r.output_tokens || 0)} tok · ${r.path || ''}`);
  } else if (status === 'load') {
    txt('#heroLabel', 'DECODE —');
    txt('#tokRate', '—');
    txt('#heroSub', 'waiting for model load');
  } else {
    txt('#heroLabel', 'DECODE —');
    txt('#tokRate', '———');
    txt('#heroSub', 'no server · start basalt to begin');
  }

  /* chips */
  const r0 = reqs[0];
  txt('#cTTFT', r0 && r0.ttft_s != null ? r0.ttft_s.toFixed(2) + 's' : '—');
  txt('#cPre', best.prefill && best.prefill.tok_s ? fmtK(best.prefill.tok_s) : '—');
  let off = 0, acc = 0;
  for (const r of reqs) { off += r.drafts_offered || 0; acc += r.drafts_accepted || 0; }
  txt('#cDraft', off ? (acc / off * 100).toFixed(1) + '%' : '—');
  txt('#cDraftLen', r0 && r0.draft_len != null ? r0.draft_len.toFixed(2) : '—');
  const modal = (d.models && d.models[0] && d.models[0].architecture && d.models[0].architecture.input_modalities) || [];
  txt('#cModal', modal.length ? modal.join('+') : '—');
  txt('#cVision', h && h.images != null ? (h.images ? 'ON' : 'OFF') : '—');

  /* cache */
  const prompt = totals.prompt || 0, reused = totals.reused || 0;
  const pct = prompt ? (reused / prompt * 100) : 0;
  txt('#cachePct', prompt ? pct.toFixed(1) : '—');
  setFill('#cacheFill', pct);
  txt('#cPrompt', prompt ? fmtInt(prompt) : '—');
  txt('#cReused', reused ? fmtInt(reused) : '—');
  txt('#cLastReuse', r0 && r0.prompt_tokens ? (r0.reused / r0.prompt_tokens * 100).toFixed(1) + '%' : '—');
  txt('#cacheSince', `SESSION · ${fmtInt(totals.requests || 0)} REQ`);
  const conv = d.conversation || {};
  txt('#cParked', fmtInt(conv.parked || 0));
  txt('#cRestored', fmtInt(conv.restored || 0));
  txt('#cEvict', fmtInt(conv.evictions || 0));
  txt('#cRefused', fmtInt(conv.refused || 0));

  /* requests grid */
  const written = totals.written || 0, decodeMs = totals.decode_ms || 0;
  html('#gReq', fmtInt(totals.requests || 0));
  html('#gOut', written ? fmtK(written) + ' <small>tok</small>' : '—');
  html('#gAvg', decodeMs > 0 ? Math.round(written / (decodeMs / 1000)) + ' <small>t/s</small>' : '—');
  html('#gBestD', best.decode && best.decode.tok_s ? Math.round(best.decode.tok_s) + ' <small>t/s</small>' : '—');
  html('#gBestP', best.prefill && best.prefill.tok_s ? fmtK(best.prefill.tok_s) + ' <small>t/s</small>' : '—');
  txt('#gWritten', written ? fmtInt(written) : '—');

  bindTable(d);
  bindLiveRow(d);
  bindExperts(d);
  bindHardware(d);
  upSince = totals.since || null;
}

/* ---------- status handling ---------- */
function applyStatus() {
  const led = $('#led');
  led.className = 'led' + (
    status === 'gen' ? ' ok pulse' :
    status === 'idle' ? ' ok' :
    status === 'load' ? ' warn pulse' :
    status === 'off' ? ' bad' : '');
  $('#device').classList.toggle('offline', status === 'off');
  $('#loadbar').style.display = status === 'load' ? 'flex' : 'none';
  $('#liveRow').style.display = status === 'gen' ? '' : 'none';
  txt('#stateText', {
    connecting: 'CONNECTING…',
    off: 'OFFLINE · SERVER NOT RESPONDING',
    load: 'LOADING MODEL',
    idle: 'ONLINE · IDLE',
    gen: 'ONLINE · GENERATING',
  }[status] || status);
}

function applyPhase(d, h) {
  if (status === 'off') { txt('#phase', serverAddr); return; }
  if (status === 'connecting') { txt('#phase', '—'); return; }
  if (status === 'load') {
    const pct = (d && d.load && d.load.percent) ?? (h && h.percent) ?? null;
    const gibv = d && d.load && d.load.gib;
    const fill = $('#loadFill');
    if (pct != null) {
      fill.classList.remove('indet');
      fill.style.width = clamp(pct, 0, 100) + '%';
      txt('#loadText', `LOADING WEIGHTS — ${Math.round(pct)}%` + (gibv ? ` · ${gibv.toFixed(1)} GiB placed` : ''));
      txt('#phase', `LOADING ${Math.round(pct)}%`);
    } else {
      fill.classList.add('indet');
      txt('#loadText', 'LOADING WEIGHTS…');
      txt('#phase', 'LOADING');
    }
    return;
  }
  const lv = (d && d.live) || {};
  const slots = lv.slots || {};
  const running = (d && d.engine && d.engine.running) || 0;
  if (status === 'gen') {
    const ph = lv.phase ? String(lv.phase).toUpperCase() : 'GENERATING';
    txt('#phase', `${ph}${lv.generated ? ' · ' + fmtInt(lv.generated) + ' TOK' : ''}${running > 1 ? ' · ×' + running + ' PAR' : ''}`);
  } else {
    txt('#phase', `QUEUE ${lv.queued || 0} · SLOT ${slots.active || 0}/${slots.total || 0}${running > 0 ? ' · RUN ' + running : ''}`);
  }
}

function fmtUp(s) {
  const h = Math.floor(s / 3600), m = Math.floor(s % 3600 / 60), ss = Math.floor(s % 60);
  return [h, m, ss].map(n => String(n).padStart(2, '0')).join(':');
}

let lastPayload = null;
let currentBasaltDir = null;
function render(p) {
  lastPayload = p;
  status = p.status || 'off';
  if (p.server) {
    serverAddr = `${p.server.host}:${p.server.port}`;
    txt('#footAddr', `http://${serverAddr}`);
    txt('#lLanF', p.server.host || '—');
    $('#lLan').classList.toggle('lanon', p.server.host === '0.0.0.0');
  }
  renderAutoUnload(p.server);
  currentBasaltDir = p.basalt_dir || null;
  if (!currentBasaltDir) showOnboarding(); else hideOnboarding();
  if (p.install) renderInstall(p.install);
  renderUpdate(p.update);
  renderNet();
  renderModels(p);
  applyStatus();
  updateLauncherStates();
  if (p.data) bindData(p.data, p.health);
  applyPhase(p.data, p.health);
  drawChart(); drawSpark();
}

/* ---------- tickers ---------- */
setInterval(() => {
  let up = '--:--:--';
  if (status !== 'off' && upSince) up = fmtUp(Math.max(0, Date.now() / 1000 - upSince));
  const p = lastPayload;
  txt('#metaRow', p && p.data
    ? `${metaModel} · UP ${up}`
    : (status === 'off' ? `${serverAddr} · no response · UP ${up}` : `${serverAddr} · waiting…`));
  const dot = $('#pollDot');
  if (status !== 'off') dot.classList.toggle('blink');
}, 1000);

/* ---------- toast ---------- */
let toastTimer = null;
function toast(msg, ms) {
  const t = $('#toast');
  t.textContent = msg;
  t.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => t.classList.remove('show'), ms || 3000);
}

/* ---------- onboarding + launcher state ---------- */
let setupInfo = null;
let modelsList = [];
let obVisible = false;
let obLoaded = false;

const LAUNCH_MSG = {
  start: 'basalt.ps1 start — сервер запускається у фоні…',
  stop: 'basalt.ps1 stop — taskkill /F /T /IM basalt.exe',
  bench: 'basalt.ps1 bench — консоль бенчмарку · результати в bench\\results.json',
  opencode: 'basalt.ps1 opencode — сервер + OpenCode у вікні термінала',
};
const LAUNCH_MSG_BAT = {
  start: 'start_basalt.bat — вікно сервера відкривається…',
  stop: 'stop_basalt.bat — taskkill /F /T /IM basalt.exe',
  bench: 'run_bench.bat — консоль бенчмарку · результати в bench\\results.json',
  opencode: 'opencode_basalt.bat — сервер + OpenCode у вікні термінала',
};
const launchMsg = w => ((setupInfo && setupInfo.has_launcher) ? LAUNCH_MSG : LAUNCH_MSG_BAT)[w];

function setDis(id, on) { $(id).classList.toggle('dis', on); }

function updateLauncherStates() {
  const noBasalt = !currentBasaltDir;
  setDis('#lStart', noBasalt || status !== 'off');
  setDis('#lStop', noBasalt || status === 'off');
  setDis('#lBench', noBasalt || status === 'off' || status === 'load');
  setDis('#lUpdate', noBasalt);
  const viaPs1 = setupInfo ? setupInfo.has_launcher : false;
  if (setupInfo) {
    $('#lStart .f').textContent = viaPs1 ? 'basalt.ps1 start' : 'start_basalt.bat';
    $('#lStop .f').textContent = viaPs1 ? 'basalt.ps1 stop' : 'stop_basalt.bat';
    $('#lBench .f').textContent = viaPs1 ? 'basalt.ps1 bench' : 'run_bench.bat';
    $('#lStart').title = viaPs1
      ? 'Запускає сервер через basalt.ps1 (налаштування: basalt-launch.json)'
      : 'Opens the server window (start_basalt.bat)';
  }
  const oc = $('#lOpencode');
  const ocInstalled = setupInfo ? setupInfo.opencode_found : true;
  if (!ocInstalled) {
    oc.dataset.mode = 'install';
    oc.querySelector('.ic').textContent = '⬇';
    oc.querySelector('.t').textContent = 'Install OC';
    oc.querySelector('.f').textContent = 'opencode.ai';
    oc.title = 'OpenCode не знайдено — встановити';
    setDis('#lOpencode', false);
  } else {
    oc.dataset.mode = 'launch';
    oc.querySelector('.ic').textContent = '◧';
    oc.querySelector('.t').textContent = 'OpenCode';
    oc.querySelector('.f').textContent = viaPs1 ? 'basalt.ps1 opencode' : 'opencode_basalt.bat';
    oc.title = 'Starts the server if needed, then OpenCode';
    setDis('#lOpencode', noBasalt);
  }
}

/* ---------- launcher clicks ---------- */
/* The server starts in the background and answers after a few seconds: say so right away,
   and do not let a second click start a second server meanwhile. */
let starting = false;
async function startServer(model) {
  if (starting) { toast('сервер уже запускається…'); return; }
  starting = true;
  toast(model ? 'запускаю сервер з ' + model + '…' : launchMsg('start'));
  try { await invoke('launch', model ? { which: 'start', model } : { which: 'start' }); }
  catch (e) { toast('помилка запуску: ' + e, 12000); }
  finally { starting = false; }
}
for (const [id, which] of [['#lStart', 'start'], ['#lStop', 'stop'], ['#lBench', 'bench']]) {
  $(id).addEventListener('click', async () => {
    if ($(id).classList.contains('dis')) return;
    // several models: choose first, so the server loads the wanted one straight away
    if (which === 'start' && canPickStartModel()) {
      setPickMode(true);
      toast('обери модель для запуску ↑');
      return;
    }
    if (which === 'start') { await startServer(); return; }
    try { await invoke('launch', { which }); toast(launchMsg(which)); }
    catch (e) { toast('помилка запуску: ' + e); }
  });
}
$('#lOpencode').addEventListener('click', async () => {
  const oc = $('#lOpencode');
  if (oc.classList.contains('dis')) return;
  if (oc.dataset.mode === 'install') {
    try {
      const r = await invoke('install_opencode');
      toast(r === 'npm' ? 'npm i -g @opencode/cli — див. вікно консолі' : 'відкриваю opencode.ai');
    } catch (e) { toast('помилка: ' + e); }
    return;
  }
  try { await invoke('launch', { which: 'opencode' }); toast(launchMsg('opencode')); }
  catch (e) { toast('помилка запуску: ' + e); }
});
$('#lLan').addEventListener('click', async () => {
  const on = lastPayload && lastPayload.server && lastPayload.server.host === '0.0.0.0';
  const next = !on;
  try {
    await invoke('set_lan', { enabled: next });
    toast(next ? 'LAN ON — Basalt рестартує (host 0.0.0.0)' : 'LAN OFF — Basalt рестартує (host 127.0.0.1)');
  } catch (e) { toast('помилка LAN: ' + e); }
});

/* ---------- auto-unload checkbox (basalt_config.json engine.idle-unload) ---------- */
let autoUlBusy = false;
let autoUlHoldUntil = 0;     // keeps the box as clicked until the poll has read the new config
function renderAutoUnload(server) {
  if (!server || autoUlBusy || Date.now() < autoUlHoldUntil) return;
  const secs = server.idle_unload || 0;
  $('#autoUlBox').checked = secs > 0;
  $('#autoUl').classList.toggle('on', secs > 0);
  txt('#autoUlMin', (secs > 0 ? Math.max(1, Math.round(secs / 60)) : 20) + ' хв');
}
$('#autoUlBox').addEventListener('change', async () => {
  const box = $('#autoUlBox');
  const next = box.checked;
  autoUlBusy = true;
  box.disabled = true;
  $('#autoUl').classList.add('wait');
  if (status === 'idle') toast('Basalt перезапускається, щоб застосувати…');
  try {
    const r = await invoke('set_auto_unload', { enabled: next });
    const min = (r && r.minutes) || 20;
    const tail = r && r.restarted
      ? (r.model ? ' Basalt перезапущено з ' + r.model + '.' : ' Basalt перезапущено без моделі: завантажить її з першим запитом.')
      : ' Діятиме з наступного старту Basalt.';
    toast((next
      ? 'Авто-вивантаження ON: після ' + min + ' хв без запитів модель звільнить відеопам\'ять.'
      : 'Авто-вивантаження OFF: модель лишається завантаженою.') + tail, 6000);
    $('#autoUl').classList.toggle('on', next);
    autoUlHoldUntil = Date.now() + 2500;
  } catch (e) {
    box.checked = !next;
    toast('авто-вивантаження: ' + e, 6000);
  } finally {
    autoUlBusy = false;
    box.disabled = false;
    $('#autoUl').classList.remove('wait');
  }
});

/* ---------- engine update (Basalt release from GitHub) ---------- */
let engineInfo = null;       // { current, latest, available, error }
let engineChecking = false;
let updArmedAt = 0;          // first click arms, a second one within 8 s starts the update
let lastUpdStage = '';
let lastEngineDir = null;
let updErrDismissed = false; // click on the error bar hides it until the next run

function renderEngineBtn() {
  const b = $('#lUpdate');
  const e = engineInfo;
  const cur = (e && e.current) || 'v—';
  const avail = !!(e && e.available && e.latest);
  b.classList.toggle('upd', avail);
  txt('#lUpdF', avail ? `${cur} → ${e.latest}` : cur);
  b.title = avail
    ? `Доступний Basalt ${e.latest} (зараз ${cur}) — клік, щоб оновити движок.\nСтара версія лишається поруч, конфіг і моделі не чіпаються.`
    : e && e.error ? `Не вдалося перевірити оновлення: ${e.error}`
    : e && e.latest ? `Движок Basalt актуальний (${cur}). Клік — перевірити ще раз.`
    : 'Оновити движок Basalt до останнього релізу';
}
async function checkEngine() {
  if (engineChecking || !currentBasaltDir) return engineInfo;
  engineChecking = true;
  try { engineInfo = await invoke('check_engine_update'); }
  catch (e) { engineInfo = { current: engineInfo && engineInfo.current, latest: null, available: false, error: String(e) }; }
  engineChecking = false;
  renderEngineBtn();
  return engineInfo;
}
function renderUpdate(u) {
  const bar = $('#updbar');
  const stage = (u && u.stage) || '';
  const active = !!(u && u.active);
  $('#lUpdate').classList.toggle('busy', active);
  if (currentBasaltDir !== lastEngineDir) {   // folder set / changed: (re)check
    lastEngineDir = currentBasaltDir;
    if (currentBasaltDir) checkEngine();
  }
  if (stage !== lastUpdStage) {
    const prev = lastUpdStage;
    lastUpdStage = stage;
    updErrDismissed = false;
    if (stage === 'done' && prev) { toast('✓ ' + u.msg); checkEngine(); }
    if (stage === 'error' && prev) toast('помилка оновлення движка');
  }
  if (active) {
    bar.style.display = 'flex';
    bar.classList.remove('err');
    const fill = $('#updFill');
    if (u.total > 0) {
      fill.classList.remove('indet');
      fill.style.width = clamp(u.downloaded / u.total * 100, 0, 100) + '%';
    } else {
      fill.classList.add('indet');
    }
    let t = (u.msg || 'Engine update…').toUpperCase();
    if (u.total > 0) t += ` · ${(u.downloaded / 1e6).toFixed(0)} / ${(u.total / 1e6).toFixed(0)} MB`;
    txt('#updText', t);
  } else if (stage === 'error' && !updErrDismissed) {
    bar.style.display = 'flex';
    bar.classList.add('err');
    txt('#updText', '✗ ENGINE UPDATE: ' + (u.error || 'failed'));
  } else {
    bar.style.display = 'none';
  }
}
$('#lUpdate').addEventListener('click', async () => {
  const b = $('#lUpdate');
  if (b.classList.contains('dis')) return;
  if (b.classList.contains('busy')) { toast('оновлення движка вже йде…'); return; }
  const armed = Date.now() - updArmedAt < 8000 && engineInfo && engineInfo.available;
  if (!armed) {
    toast('перевіряю останній реліз Basalt…');
    const e = await checkEngine();
    if (!e || e.error) { toast('не вдалося перевірити оновлення: ' + ((e && e.error) || '?')); return; }
    if (!e.available) { toast(`движок актуальний: ${e.current || e.latest}`); return; }
    updArmedAt = Date.now();
    toast(`доступний Basalt ${e.latest} (зараз ${e.current || '?'}) — клікни ще раз, щоб оновити`);
    return;
  }
  updArmedAt = 0;
  try {
    await invoke('start_engine_update');
    toast(status === 'off' ? 'оновлюю движок…' : 'оновлюю движок — сервер працює далі, новий стартує після рестарту');
  } catch (e) { toast('помилка: ' + e); }
});
$('#updbar').addEventListener('click', () => {
  if (!$('#updbar').classList.contains('err')) return;
  updErrDismissed = true;
  $('#updbar').style.display = 'none';
});
setInterval(checkEngine, 6 * 3600 * 1000);

/* ---------- onboarding ---------- */
function showOnboarding() {
  if (obVisible) return;
  obVisible = true;
  $('#onboard').style.display = 'flex';
  $('#launch').style.display = 'none';
  $('#content').style.display = 'none';
  if (!obLoaded) loadSetup();
}
function hideOnboarding() {
  if (!obVisible) return;
  obVisible = false;
  $('#onboard').style.display = 'none';
  $('#launch').style.display = '';
  $('#content').style.display = '';
}
async function loadSetup() {
  obLoaded = true;
  try {
    setupInfo = await invoke('get_setup');
    renderChecks();
    if (!modelsList.length) {
      modelsList = await invoke('get_models');
      populateModels();
    }
    if (setupInfo.default_dir && !$('#obDir').value) $('#obDir').value = setupInfo.default_dir;
  } catch (e) {
    $('#obSub').textContent = 'setup scan failed: ' + e;
  }
}
function obCheck(k, v, cls, note) {
  return `<div class="ob-check"><span class="dot ${cls}"></span><span class="k">${k}</span><span class="v">${v}${note ? ' · ' + note : ''}</span></div>`;
}
function renderChecks() {
  const s = setupInfo || {};
  const rows = [];
  if (s.gpu_name) {
    rows.push(obCheck('GPU', s.gpu_name, s.gpu_blackwell ? 'ok' : 'warn', s.gpu_blackwell ? 'Blackwell ✓' : 'не Blackwell'));
  } else {
    rows.push(obCheck('GPU', 'nvidia-smi не знайдено', 'bad', 'потрібна NVIDIA Blackwell'));
  }
  if (s.disk_free != null) {
    rows.push(obCheck('Диск', (s.disk_free / 1e9).toFixed(0) + ' GB вільно', s.disk_free > 4e10 ? 'ok' : 'warn', ''));
  }
  rows.push(obCheck('OpenCode', s.opencode_found ? 'встановлено' : 'не знайдено', s.opencode_found ? 'ok' : 'warn', s.opencode_found ? '' : 'кнопка → Install'));
  rows.push(obCheck('Node', s.node_found ? 'є (npm)' : 'нема', s.node_found ? 'ok' : 'warn', s.node_found ? '' : 'для npm-інстаłu'));
  $('#obChecks').innerHTML = rows.join('');
}
function populateModels() {
  const sel = $('#obModel');
  sel.innerHTML = modelsList.map(m => {
    const gb = (m.size / 1e9).toFixed(1);
    return `<option value="${m.id}">${m.name} — ${gb} GB · ${m.note}</option>`;
  }).join('');
  updateModelSize();
}
function updateModelSize() {
  const m = modelsList.find(x => x.id === $('#obModel').value);
  if (m) {
    const ctx = m.ctx >= 1048576 ? (m.ctx / 1048576) + 'M' : Math.round(m.ctx / 1024) + 'K';
    $('#obSize').innerHTML = `модель <b>${(m.size / 1e9).toFixed(1)} GB</b> · контекст <b>${ctx}</b> · + реліз ~0.11 GB`;
  }
}
function fmtEta(s) {
  if (s < 60) return s + 's';
  if (s < 3600) return Math.floor(s / 60) + 'м ' + (s % 60) + 'с';
  return Math.floor(s / 3600) + 'г ' + Math.floor((s % 3600) / 60) + 'хв';
}
function renderInstall(inst) {
  const show = inst && (inst.active || inst.stage === 'done' || inst.error);
  $('#obProgress').style.display = show ? 'flex' : 'none';
  if (!show) { $('#obError').style.display = 'none'; return; }
  const stageTxt = inst.stage === 'done' ? '✓ ' + inst.msg
    : inst.stage === 'error' ? '✗ помилка'
    : (inst.msg || inst.stage);
  $('#obStage').textContent = stageTxt;
  const pct = inst.total > 0 ? (inst.downloaded / inst.total * 100) : 0;
  $('#obFill').style.width = clamp(pct, 0, 100) + '%';
  let stats = '';
  if (inst.active && inst.total > 0) {
    stats = `${(inst.downloaded / 1e9).toFixed(2)} / ${(inst.total / 1e9).toFixed(2)} GB`;
    if (inst.speed > 0) stats += ` · ${(inst.speed / 1e6).toFixed(1)} MB/s`;
    if (inst.eta > 0) stats += ` · ETA ${fmtEta(inst.eta)}`;
  }
  $('#obStats').textContent = stats;
  $('#obCancel').style.display = (inst.active && inst.stage !== 'done' && !inst.error) ? '' : 'none';
  if (inst.error) { $('#obError').style.display = 'block'; $('#obError').textContent = inst.error; }
  else { $('#obError').style.display = 'none'; }
}

/* onboarding wiring */
$('#obRefresh').addEventListener('click', () => { obLoaded = false; loadSetup(); });
$('#obModel').addEventListener('change', updateModelSize);
$('#obPointBtn').addEventListener('click', async () => {
  const path = $('#obPath').value.trim();
  const msg = $('#obPointMsg');
  if (!path) { msg.className = 'ob-msg err'; msg.textContent = 'вкажи шлях до теки Basalt'; return; }
  msg.className = 'ob-msg'; msg.textContent = 'перевіряю…';
  try {
    const r = await invoke('point_to_dir', { path });
    msg.className = 'ob-msg ok';
    msg.textContent = '✓ підключено: ' + r.dir + (r.bats_generated ? ' · батники створено' : '') + (r.has_config ? '' : ' · УВАГА: config не знайдено');
  } catch (e) {
    msg.className = 'ob-msg err'; msg.textContent = '✗ ' + e;
  }
});
$('#obInstall').addEventListener('click', async () => {
  const model = $('#obModel').value;
  const dir = $('#obDir').value.trim();
  const err = $('#obError');
  err.style.display = 'none';
  if (!dir) { toast('вкажи теку інстаłu'); return; }
  try { await invoke('start_install', { model, dir }); toast('інстаł розпочато'); }
  catch (e) { err.style.display = 'block'; err.textContent = String(e); }
});
$('#obCancel').addEventListener('click', async () => {
  try { await invoke('cancel_install'); toast('скасовано'); } catch (e) {}
});
$('#minBtn').addEventListener('click', () => invoke('hide_window'));
$('#closeBtn').addEventListener('click', () => invoke('exit_app'));

// window drag by header — explicit command (buttons excluded so they stay clickable)
document.querySelector('.titlebar').addEventListener('mousedown', (e) => {
  if (e.button !== 0) return;
  if (e.target.closest('button')) return;
  invoke('start_window_drag').catch(() => {});
});

/* ---------- network urls (TS / LAN chips, click = copy) ---------- */
let netUrls = [];
let lastNetKey = '';
async function loadNetUrls() {
  try { netUrls = (await invoke('get_net_urls')) || []; } catch (e) { netUrls = []; }
  lastNetKey = '';
  renderNet();
}
function renderNet() {
  const host = (lastPayload && lastPayload.server && lastPayload.server.host) || '';
  const lanOn = host === '0.0.0.0';
  const key = netUrls.map(u => u.label + u.ip).join('|') + '#' + lanOn;
  if (key === lastNetKey) return;
  lastNetKey = key;
  $('#netRow').innerHTML = netUrls.map(u =>
    `<span class="netchip${u.label === 'TS' ? ' ts' : ''}${lanOn ? '' : ' off'}" data-url="${u.url}" title="${lanOn ? 'Клік — скопіювати ' + u.url : 'LAN вимкнено — увімкни ⇄ LAN, щоб URL працював'}">${u.label} <b>${u.ip}</b> ⧉</span>`
  ).join('');
}
$('#logBtn').addEventListener('click', async () => {
  try { await invoke('open_log'); } catch (e) { toast(String(e)); }
});
$('#netRow').addEventListener('click', async (ev) => {
  const chip = ev.target.closest('.netchip');
  if (!chip || !chip.dataset.url) return;
  try {
    await invoke('copy_text', { text: chip.dataset.url });
    toast('скопійовано: ' + chip.dataset.url);
  } catch (e) { toast('помилка копіювання: ' + e); }
});

/* ---------- model picker (basalt_config.json + live /v1/models) ---------- */
let currentModels = [];
let lastModelKey = '';
/* Start with a chosen model needs basalt.ps1 (--model) and 2+ usable models. */
function canPickStartModel() {
  return !!(setupInfo && setupInfo.has_launcher)
    && currentModels.filter(m => m.exists).length > 1;
}
function setPickMode(on) { $('#modelRow').classList.toggle('pick', on); }
function renderModels(p) {
  const row = $('#modelRow');
  const wrap = $('#mChips');
  const models = p.config_models || [];
  currentModels = models;
  if (!models.length) { row.style.display = 'none'; return; }
  row.style.display = 'flex';
  const key = status + '|' + models.map(m => {
    const st = m.live ? ((m.live.status && m.live.status.value) || (m.live.asleep ? 'asleep' : '?')) : 'offline';
    return m.name + ':' + st + ':' + (m.exists ? 1 : 0);
  }).join(',');
  if (key === lastModelKey) return;
  lastModelKey = key;
  if (status !== 'off') setPickMode(false);
  const offline = status === 'off';
  wrap.innerHTML = models.map((m, i) => {
    let st = 'offline';
    if (m.live) st = (m.live.status && m.live.status.value) || (m.live.asleep ? 'asleep' : 'unknown');
    const loaded = st === 'loaded';
    const dot = loaded ? 'loaded'
      : (st === 'loading' || st === 'starting') ? 'loading'
      : st === 'failed' ? 'failed'
      : st === 'asleep' ? 'asleep' : '';
    const ctx = (m.live && m.live.meta && m.live.meta.n_ctx) || m.ctx || 0;
    const ctxTxt = ctx >= 1048576 ? (ctx / 1048576) + 'M' : ctx ? Math.round(ctx / 1024) + 'K' : '';
    const tip = [m.file, 'статус: ' + st + (m.exists ? '' : ' · ФАЙЛ ВІДСУТНІЙ'), loaded ? 'ця модель завантажена' : offline ? 'клік — запустити сервер одразу з цією моделлю' : 'клік — завантажити цю модель'].join('\n');
    const eject = loaded || st === 'asleep'
      ? `<span class="eject" title="Вивантажити: звільнити відеопам'ять.\nНаступний запит до цієї моделі завантажить її сам.">⏏</span>` : '';
    return `<span class="mchip${loaded ? ' loaded' : ''}${m.exists ? '' : ' missing'}" data-i="${i}" title="${tip}"><span class="dot ${dot}"></span>${m.name}${ctxTxt ? ` <span class="ctx">${ctxTxt}</span>` : ''}${eject}</span>`;
  }).join('');
}
$('#mChips').addEventListener('click', async (ev) => {
  const chip = ev.target.closest('.mchip');
  if (!chip || chip.classList.contains('missing')) return;
  const m = currentModels[+chip.dataset.i];
  if (!m) return;
  if (ev.target.closest('.eject')) {
    try {
      toast('вивантажую ' + m.name + '…');
      const r = await invoke('unload_model', { model: m.name });
      const st = r && r.status;
      toast(!st || st === 'unloaded' || st === 'not loaded'
        ? m.name + ' вивантажено: завантажиться з наступним запитом'
        : 'сервер відповів: ' + st);
    } catch (e) { toast('помилка вивантаження: ' + e); }
    return;
  }
  const st = m.live ? ((m.live.status && m.live.status.value) || '') : '';
  if (st === 'loaded') { toast('модель уже завантажена: ' + m.name); return; }
  if (status === 'off') {
    // offline: start the server with this model as its first (and only) load
    if (!(setupInfo && setupInfo.has_launcher)) { toast('сервер офлайн — спершу Start Basalt'); return; }
    setPickMode(false);
    await startServer(m.name);
    return;
  }
  try {
    toast('перемикаю на ' + m.name + '…');
    await invoke('load_model', { model: m.name });
  } catch (e) { toast('помилка перемикання: ' + e); }
});

/* ---------- resize / init ---------- */
new ResizeObserver(() => { drawChart(); drawSpark(); }).observe(document.body);

applyStatus();
drawChart(); drawSpark();
loadNetUrls();
loadSetup(); // once at startup: launcher labels (ps1 vs bat) + onboarding data
async function poll() {
  try {
    const s = await invoke('get_state');
    render(s);
  } catch (e) {
    /* IPC not ready yet */
  }
}
poll();
setInterval(poll, 1000);
