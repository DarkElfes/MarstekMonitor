'use strict';
const { app, BrowserWindow, ipcMain, shell } = require('electron');
const fs = require('fs');
const path = require('path');
const { Monitor } = require('./monitor');
const { discover, broadcastAddresses } = require('./marstek');
const { Simulator } = require('./simulator');

const DEFAULTS = {
  host: '',
  port: 30000,
  pollSec: 15,
  timeoutSec: 4,
  reserveSoc: 10,
  localPort: 'auto',
  lang: 'uk',
  demo: false,
};

let win = null;
let settings = { ...DEFAULTS };
let simulator = null;
const logLines = [];
const monitor = new Monitor(log);

const settingsFile = () => path.join(app.getPath('userData'), 'settings.json');
const logFile = () => path.join(app.getPath('userData'), 'marstek-monitor.log');

function log(level, message) {
  const line = { t: Date.now(), level, message };
  logLines.push(line);
  if (logLines.length > 300) logLines.shift();
  try {
    const f = logFile();
    if (fs.existsSync(f) && fs.statSync(f).size > 1024 * 1024) fs.renameSync(f, f + '.1');
    fs.appendFileSync(f, `${new Date(line.t).toISOString()} [${level}] ${message}\n`);
  } catch {}
  if (win && !win.isDestroyed()) win.webContents.send('log', line);
}

function loadSettings() {
  try {
    settings = { ...DEFAULTS, ...JSON.parse(fs.readFileSync(settingsFile(), 'utf8')) };
  } catch {
    settings = { ...DEFAULTS };
  }
  if (process.argv.includes('--demo')) settings.demo = true;
}

function saveSettings() {
  fs.mkdirSync(path.dirname(settingsFile()), { recursive: true });
  fs.writeFileSync(settingsFile(), JSON.stringify(settings, null, 2));
}

function sanitize(input) {
  const s = { ...settings, ...input };
  s.host = String(s.host || '').trim();
  s.port = clampInt(s.port, 1, 65535, DEFAULTS.port);
  s.pollSec = clampInt(s.pollSec, 3, 3600, DEFAULTS.pollSec);
  s.timeoutSec = Math.min(30, Math.max(0.5, Number(s.timeoutSec) || DEFAULTS.timeoutSec));
  s.localPort = s.localPort === 'auto' || s.localPort === '' ? 'auto' : clampInt(s.localPort, 0, 65535, 0);
  s.lang = s.lang === 'en' ? 'en' : 'uk';
  s.demo = !!s.demo;
  s.reserveSoc = clampInt(s.reserveSoc, 0, 90, DEFAULTS.reserveSoc);
  return s;
}

function clampInt(v, min, max, def) {
  const n = parseInt(v, 10);
  return Number.isFinite(n) ? Math.min(max, Math.max(min, n)) : def;
}

// Demo mode runs the simulator inside the app on a free loopback port.
async function ensureSimulator(on) {
  if (on && !simulator) {
    simulator = await new Simulator({ host: '127.0.0.1', port: 0, model: 'VenusD', firmware: 155, gapMs: 800 }).start();
    log('info', `Demo simulator started on 127.0.0.1:${simulator.port}`);
  } else if (!on && simulator) {
    simulator.stop();
    simulator = null;
    log('info', 'Demo simulator stopped');
  }
}

async function applySettings() {
  await ensureSimulator(settings.demo);
  const target = settings.demo
    ? { host: '127.0.0.1', port: simulator.port, localPort: 0 }
    : { host: settings.host, port: settings.port, localPort: settings.localPort };
  monitor.configure({ ...target, pollSec: settings.demo ? Math.min(settings.pollSec, 5) : settings.pollSec, timeoutSec: settings.timeoutSec, reserveSoc: settings.reserveSoc });
}

function createWindow() {
  win = new BrowserWindow({
    width: 1120,
    height: 780,
    minWidth: 380,
    minHeight: 500,
    backgroundColor: '#0f1318',
    title: 'Marstek Monitor',
    autoHideMenuBar: true,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
    },
  });
  win.loadFile(path.join(__dirname, 'renderer', 'index.html'));
  win.webContents.setWindowOpenHandler(({ url }) => {
    if (/^https:\/\//.test(url)) shell.openExternal(url);
    return { action: 'deny' };
  });
}

monitor.on('state', (state) => {
  if (win && !win.isDestroyed()) win.webContents.send('state', { ...state, demo: settings.demo });
});

ipcMain.handle('init', () => ({
  settings,
  state: { ...monitor.state, demo: settings.demo },
  log: logLines,
  logFile: logFile(),
  version: app.getVersion(),
}));

ipcMain.handle('save-settings', async (_e, input) => {
  settings = sanitize(input);
  saveSettings();
  log('info', settings.demo ? 'Settings saved (demo mode)' : `Settings saved: ${settings.host || '—'}:${settings.port}, poll ${settings.pollSec}s, timeout ${settings.timeoutSec}s`);
  await applySettings();
  return settings;
});

ipcMain.handle('set-lang', (_e, lang) => {
  settings.lang = lang === 'en' ? 'en' : 'uk';
  saveSettings();
  return settings.lang;
});

ipcMain.handle('retry', () => monitor.pollNow());

ipcMain.handle('discover', async () => {
  const port = settings.port || 30000;
  log('info', `Discovery: broadcasting Marstek.GetDevice to ${broadcastAddresses().join(', ')} :${port}`);
  const extraTargets = simulator ? [{ host: '127.0.0.1', port: simulator.port }] : [];
  try {
    const found = await discover({ port, localPort: settings.localPort, timeoutMs: 4000, extraTargets });
    for (const d of found) d.simulated = !!(simulator && d.host === '127.0.0.1' && d.port === simulator.port);
    log('info', `Discovery finished: ${found.length} device(s)${found.length ? ' — ' + found.map((d) => `${d.model}@${d.host}`).join(', ') : ''}`);
    return { ok: true, devices: found };
  } catch (e) {
    log('error', `Discovery failed: ${e.message}`);
    return { ok: false, error: e.message, devices: [] };
  }
});

ipcMain.handle('open-log', () => shell.openPath(logFile()));

// Settings live in %APPDATA%marstek-monitor. Dev/test hooks: MARSTEK_USERDATA isolates settings; MARSTEK_SHOT=file.png[,delayMs] captures the window and quits.
app.setPath('userData', process.env.MARSTEK_USERDATA || path.join(app.getPath('appData'), 'marstek-monitor'));

function scheduleScreenshot() {
  const spec = process.env.MARSTEK_SHOT;
  if (!spec) return;
  const [file, delay] = spec.split(',');
  setTimeout(async () => {
    const img = await win.webContents.capturePage();
    fs.writeFileSync(file, img.toPNG());
    // Text of the live DOM next to the image, to tell a stale capture from a UI that did not update.
    const text = await win.webContents.executeJavaScript(
      `[document.getElementById('statusText').textContent, document.getElementById('updatedText').textContent, document.getElementById('modeValue').textContent, document.getElementById('batEta').textContent].join(' | ')`
    );
    fs.writeFileSync(file.replace(/\.png$/i, '.txt'), text);
    app.quit();
  }, Number(delay) || 4000);
}

app.whenReady().then(async () => {
  loadSettings();
  log('info', `Marstek Monitor ${app.getVersion()} started`);
  createWindow();
  scheduleScreenshot();
  await applySettings();
  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

app.on('window-all-closed', () => {
  monitor.stop();
  if (simulator) simulator.stop();
  if (process.platform !== 'darwin') app.quit();
});
