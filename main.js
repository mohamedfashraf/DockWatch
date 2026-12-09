const { app, BrowserWindow, ipcMain, Tray, Menu, Notification, nativeImage, nativeTheme, shell, screen } = require('electron');
const fs = require('fs');
const path = require('path');
const smart = require('./src/smart');
const { JsonStore } = require('./src/store');

app.setAppUserModelId('com.dockwatch.app');
if (!app.requestSingleInstanceLock()) app.quit();

const ICON = path.join(__dirname, 'assets', 'icon.png');
const TRAY_ICON = path.join(__dirname, 'assets', 'tray.png');

let win = null;
let tray = null;
let quitting = false;
let settings;
let history;
let bench;
let benching = false;
let pollTimer = null;
let hotplugTimer = null;
let lastSig = null;
let prevSerials = null;
const memo = {}; // per-serial alert memory

const state = { drives: [], lastScan: null, scanning: false, error: null, env: null, bench: {} };

const DEFAULTS = {
  pollMinutes: 5,
  tempWarn: 50,
  notify: true,
  noWake: true,
  minimizeToTray: true,
  launchAtLogin: false,
  unit: 'C',
  view: 'auto',
  theme: 'system',
  density: 'comfortable',
  muted: [],
  historyDays: 1,
};

const themeColors = () => (nativeTheme.shouldUseDarkColors ? { bg: '#000000', fg: '#a1a1a1' } : { bg: '#ffffff', fg: '#666666' });
function applyTheme() {
  nativeTheme.themeSource = ['dark', 'light'].includes(settings.data.theme) ? settings.data.theme : 'system';
  if (!win || win.isDestroyed()) return;
  const c = themeColors();
  win.setBackgroundColor(c.bg);
  if (process.platform !== 'darwin' && win.setTitleBarOverlay) win.setTitleBarOverlay({ color: c.bg, symbolColor: c.fg, height: 52 });
}

// ---------------- window / tray ----------------
// ~80% of the screen's work area, capped so it never feels huge; good on 13–14" laptops.
function initialSize() {
  const { width: sw, height: sh } = screen.getPrimaryDisplay().workAreaSize;
  return {
    width: Math.round(Math.min(1240, Math.max(860, sw * 0.8))),
    height: Math.round(Math.min(800, Math.max(560, sh * 0.82))),
  };
}

function createWindow() {
  const size = initialSize();
  win = new BrowserWindow({
    ...size,
    center: true,
    minWidth: 820,
    minHeight: 540,
    show: false,
    backgroundColor: themeColors().bg,
    title: 'DockWatch',
    icon: ICON,
    titleBarStyle: 'hidden',
    titleBarOverlay: process.platform === 'darwin' ? undefined : { color: themeColors().bg, symbolColor: themeColors().fg, height: 52 },
    trafficLightPosition: { x: 18, y: 18 },
    webPreferences: { preload: path.join(__dirname, 'preload.js'), contextIsolation: true, nodeIntegration: false, sandbox: true },
  });
  win.loadFile(path.join(__dirname, 'renderer', 'index.html'));
  win.once('ready-to-show', () => { if (!process.argv.includes('--hidden')) win.show(); });
  win.webContents.setWindowOpenHandler(() => ({ action: 'deny' }));
  win.webContents.on('will-navigate', (e) => e.preventDefault());
  win.on('close', (e) => {
    if (!quitting && settings.data.minimizeToTray) {
      e.preventDefault();
      win.hide();
      if (!settings.data.trayHintShown) {
        settings.data.trayHintShown = true; settings.save();
        notify('DockWatch is still running', 'Monitoring continues in the system tray. Right-click the tray icon to quit.');
      }
    }
  });
}

function showWin() {
  if (!win) return;
  if (win.isMinimized()) win.restore();
  win.show();
  win.focus();
}

function createTray() {
  const img = nativeImage.createFromPath(TRAY_ICON);
  tray = new Tray(img.isEmpty() ? nativeImage.createFromPath(ICON) : img);
  tray.on('click', showWin);
  updateTray();
}

function updateTray() {
  if (!tray) return;
  const ds = state.drives.filter((d) => !d.asleep && d.health);
  const worst = ds.reduce((w, d) => (d.health.score != null && d.health.score < w ? d.health.score : w), 101);
  const tip = ds.length
    ? `DockWatch — ${ds.length} drive${ds.length > 1 ? 's' : ''}, lowest health ${worst}%\n` + ds.map((d) => `${d.model}: ${d.temp ?? '–'}°C`).join('\n')
    : 'DockWatch — no drives';
  tray.setToolTip(tip.slice(0, 127));
  tray.setContextMenu(Menu.buildFromTemplate([
    { label: 'Open DockWatch', click: showWin },
    { label: 'Scan now', click: () => refresh(true) },
    { type: 'separator' },
    ...ds.slice(0, 6).map((d) => ({ label: `${d.health.level === 'good' ? '●' : '▲'}  ${d.model} — ${d.temp ?? '–'}°C`, enabled: false })),
    ...(ds.length ? [{ type: 'separator' }] : []),
    { label: 'Quit', click: () => { quitting = true; app.quit(); } },
  ]));
}

function push() {
  if (win && !win.isDestroyed()) win.webContents.send('state', state);
}

function notify(title, body) {
  if (!settings.data.notify || !Notification.isSupported()) return;
  const n = new Notification({ title, body, icon: ICON });
  n.on('click', showWin);
  n.show();
}

// ---------------- scanning ----------------
async function refresh(manual = false) {
  if (state.scanning) return state;
  state.scanning = true;
  push();
  try {
    state.env = await smart.environment();
    if (!state.env.smartctl) {
      state.drives = [];
      state.error = 'smartctl-missing';
    } else {
      const fresh = await smart.collect({ noWake: settings.data.noWake && !manual });
      state.drives = fresh.map((d) => {
        if (!d.asleep) return d;
        const prev = state.drives.find((p) => p.id === d.id && !p.missing);
        return prev && prev.model ? { ...prev, asleep: true } : { ...d, model: 'Sleeping drive', health: { score: null, level: 'unknown', issues: [], label: 'Asleep' }, attrs: [], volumes: [], selfTest: { log: [] } };
      });
      state.error = null;
      recordHistory(state.drives);
      checkAlerts(state.drives);
    }
    state.lastScan = Date.now();
  } catch (e) {
    state.error = String((e && e.message) || e);
  } finally {
    state.scanning = false;
    push();
    updateTray();
  }
  return state;
}

function recordHistory(drives) {
  const now = Date.now();
  for (const d of drives) {
    if (d.asleep || !d.serial) continue;
    const arr = (history.data[d.serial] = history.data[d.serial] || []);
    const last = arr[arr.length - 1];
    if (last && now - last.t < 60000) continue;
    arr.push({ t: now, temp: d.temp, score: d.health && d.health.score, realloc: d.realloc, pending: d.pending });
    // Keep 30 days (the longest chart range), capped so the file stays small.
    const keepFrom = now - 30 * 86400000;
    while (arr.length && arr[0].t < keepFrom) arr.shift();
    if (arr.length > 10000) arr.splice(0, arr.length - 10000);
  }
  history.save();
}

function checkAlerts(drives) {
  const now = Date.now();
  const live = drives.filter((d) => d.serial);
  const serials = new Set(live.map((d) => d.serial));
  const muted = new Set(settings.data.muted || []);
  const say = (serial, title, body) => { if (!muted.has(serial)) notify(title, body); };
  if (prevSerials) {
    for (const d of live) if (!prevSerials.has(d.serial) && d.isUsb) say(d.serial, 'Drive connected', `${d.model} (${fmtCap(d.capacity)}) — health ${d.health.score ?? '?'}%`);
    for (const s of prevSerials) if (!serials.has(s)) say(s, 'Drive removed', `${(memo[s] && memo[s].model) || 'A drive'} was disconnected`);
  }
  prevSerials = serials;

  for (const d of live) {
    if (d.asleep) continue;
    const m = memo[d.serial] || (memo[d.serial] = { first: true });
    if (!m.first) {
      if (d.health.level === 'bad' && m.level !== 'bad') say(d.serial, 'Drive at risk', `${d.model}: ${d.health.issues[0] || 'health dropped'}. Back up your data.`);
      if (d.realloc > (m.realloc || 0)) say(d.serial, 'Reallocated sectors increased', `${d.model}: ${m.realloc || 0} → ${d.realloc}`);
      if (d.pending > (m.pending || 0)) say(d.serial, 'Pending sectors detected', `${d.model}: ${d.pending} unstable sectors`);
    }
    if (d.temp != null && d.temp >= settings.data.tempWarn && now - (m.tempAt || 0) > 30 * 60000) {
      m.tempAt = now;
      say(d.serial, 'Drive temperature high', `${d.model} is at ${d.temp}°C (limit ${settings.data.tempWarn}°C). Improve airflow around the dock.`);
    }
    Object.assign(m, { first: false, level: d.health.level, realloc: d.realloc, pending: d.pending, model: d.model });
  }
}

function fmtCap(b) {
  if (!b) return '?';
  return b >= 1e12 ? `${(b / 1e12).toFixed(b >= 1e13 ? 0 : 1)} TB` : `${Math.round(b / 1e9)} GB`;
}

function schedule() {
  clearInterval(pollTimer);
  pollTimer = setInterval(() => refresh(false), Math.max(1, Number(settings.data.pollMinutes) || 5) * 60000);
  clearInterval(hotplugTimer);
  hotplugTimer = setInterval(async () => {
    if (state.scanning) return;
    try {
      const sig = await smart.quickScanSignature();
      if (lastSig !== null && sig !== lastSig) setTimeout(() => refresh(false), 2500); // let Windows mount the volume first
      lastSig = sig;
    } catch { /* ignore */ }
  }, 8000);
}

const findDrive = (id) => state.drives.find((d) => d.id === id);

// ---------------- IPC ----------------
function wireIpc() {
  ipcMain.handle('state:get', () => state);
  ipcMain.handle('scan:now', () => refresh(true));
  ipcMain.handle('drive:selftest', (_e, id, kind) => smart.startSelfTest(id, kind));
  ipcMain.handle('drive:teststatus', (_e, id) => smart.selfTestStatus(id));
  ipcMain.handle('drive:aborttest', (_e, id) => smart.abortSelfTest(id));
  ipcMain.handle('drive:standby', async (_e, id) => {
    const r = await smart.standby(id);
    const d = findDrive(id);
    if (r.ok && d) { d.asleep = true; push(); }
    return r;
  });
  ipcMain.handle('drive:eject', async (_e, id) => {
    const d = findDrive(id);
    const r = await smart.eject(d ? (d.volumes || []).map((v) => v.letter) : []);
    setTimeout(() => refresh(false), 2500);
    return r;
  });
  ipcMain.handle('drive:open', async (_e, letter) => {
    if (!/^[A-Z]$/.test(letter)) return { ok: false };
    const err = await shell.openPath(`${letter}:\\`);
    return { ok: !err, message: err };
  });
  ipcMain.handle('drive:bench', async (_e, id) => {
    const d = findDrive(id);
    if (!d) return { ok: false, message: 'Drive not found' };
    if (d.asleep) return { ok: false, message: 'Wake the drive first' };
    const vol = (d.volumes || []).filter((v) => v.letter).sort((a, b) => (b.free || 0) - (a.free || 0))[0];
    if (!vol) return { ok: false, message: 'The speed test needs a volume with a drive letter' };
    if (benching) return { ok: false, message: 'A speed test is already running' };
    benching = true;
    try {
      const r = await smart.benchmark(vol.letter, vol.free, d.kind);
      if (r.ok && d.serial) { state.bench[d.serial] = r; bench.data[d.serial] = r; bench.save(); push(); }
      return r;
    } finally { benching = false; }
  });
  ipcMain.handle('app:saveFile', (_e, name, content) => {
    const safe = String(name).replace(/[^A-Za-z0-9_. -]/g, '_').slice(0, 120);
    if (!/.csv$/i.test(safe) || safe.startsWith('.')) return { ok: false, message: 'Only CSV exports are allowed' };
    const file = path.join(app.getPath('downloads'), safe);
    try { fs.writeFileSync(file, String(content)); } catch (e) { return { ok: false, message: `Could not save: ${e.message}` }; }
    shell.showItemInFolder(file);
    return { ok: true, message: `Saved to Downloads\\${safe}` };
  });
  ipcMain.handle('history:get', (_e, serial) => history.data[serial] || []);
  ipcMain.handle('settings:get', () => settings.data);
  ipcMain.handle('settings:set', (_e, patch) => {
    const allowed = Object.keys(DEFAULTS);
    for (const k of Object.keys(patch || {})) if (allowed.includes(k)) settings.data[k] = patch[k];
    settings.save();
    if ('launchAtLogin' in patch && app.isPackaged) app.setLoginItemSettings({ openAtLogin: !!settings.data.launchAtLogin, args: ['--hidden'] });
    if ('pollMinutes' in patch) schedule();
    if ('theme' in patch) applyTheme();
    return settings.data;
  });
  ipcMain.handle('app:recheck', async () => { await smart.environment(true); return refresh(true); });
  ipcMain.handle('app:openUrl', (_e, url) => { if (/^https:\/\//.test(url)) shell.openExternal(url); });
  ipcMain.handle('app:installSmartctl', () => {
    if (process.platform !== 'win32') return { ok: false, message: 'Install smartmontools with your package manager' };
    const ps = "Start-Process cmd.exe -ArgumentList '/k','winget install -e --id smartmontools.smartmontools --accept-source-agreements --accept-package-agreements & echo. & echo Done. Return to DockWatch and press Check again.'";
    smart.run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], 15000);
    return { ok: true };
  });
  ipcMain.handle('app:relaunchAdmin', async () => {
    if (process.platform !== 'win32') return { ok: false, message: 'Run with sudo on this platform' };
    const q = (s) => `'${String(s).replace(/'/g, "''")}'`;
    const args = process.argv.slice(1).map((a) => (a && !a.startsWith('-') && fs.existsSync(a) ? path.resolve(a) : a));
    const argList = args.length ? ` -ArgumentList ${args.map((a) => q(`"${a}"`)).join(',')}` : '';
    const ps = `Start-Process -FilePath ${q(process.execPath)}${argList} -WorkingDirectory ${q(process.cwd())} -Verb RunAs`;
    app.releaseSingleInstanceLock();
    const r = await smart.run('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], 120000);
    if (r.code === 0) { quitting = true; app.quit(); return { ok: true }; }
    app.requestSingleInstanceLock();
    return { ok: false, message: 'Administrator access was not granted' };
  });
}

// ---------------- lifecycle ----------------
app.on('second-instance', showWin);
app.on('before-quit', () => { quitting = true; });
app.on('window-all-closed', () => { if (process.platform !== 'darwin') app.quit(); });

app.whenReady().then(async () => {
  const dir = app.getPath('userData');
  settings = new JsonStore(path.join(dir, 'settings.json'), DEFAULTS);
  history = new JsonStore(path.join(dir, smart.DEMO ? 'history-demo.json' : 'history.json'), {});
  bench = new JsonStore(path.join(dir, smart.DEMO ? 'bench-demo.json' : 'bench.json'), {});
  state.bench = { ...bench.data };
  Menu.setApplicationMenu(null);
  nativeTheme.themeSource = ['dark', 'light'].includes(settings.data.theme) ? settings.data.theme : 'system';
  nativeTheme.on('updated', applyTheme);
  wireIpc();
  createWindow();
  createTray();
  schedule();
  refresh(true);
});
