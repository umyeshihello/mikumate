// MikuMate — a free, open Desktop-Mate-style mascot for any VRM model.
const { app, BrowserWindow, ipcMain, screen, Menu, Tray, dialog, nativeImage, shell } = require('electron');
const path = require('path');
const fs = require('fs');

if (process.platform === 'linux') {
  app.commandLine.appendSwitch('enable-transparent-visuals');
}

const TEST_DIR = process.env.MIKU_TEST || null;
const cfgPath = () => path.join(app.getPath('userData'), 'config.json');
const DEFAULTS = { modelPath: null, size: 380, muted: false, bubbles: true, walk: true, voiceDir: null };
let cfg = { ...DEFAULTS };
let win = null;
let tray = null;
let ignoring = null;

function loadCfg() {
  try { cfg = { ...DEFAULTS, ...JSON.parse(fs.readFileSync(cfgPath(), 'utf8')) }; } catch { cfg = { ...DEFAULTS }; }
  if (process.env.MIKU_MODEL) cfg.modelPath = process.env.MIKU_MODEL;
  if (!cfg.voiceDir) cfg.voiceDir = path.join(app.getPath('userData'), 'voices');
  // Auto-pick a model sitting next to the app (models/*.vrm) if none chosen yet.
  if (!cfg.modelPath || !fs.existsSync(cfg.modelPath)) {
    const exeDir = path.dirname(app.getPath('exe'));
    const dirs = [
      path.join(exeDir, 'models'),
      // macOS: models/ folder next to MikuMate.app (exe is MikuMate.app/Contents/MacOS/MikuMate)
      path.resolve(exeDir, '..', '..', '..', 'models'),
      path.join(app.getPath('userData'), 'models'),
      path.join(__dirname, 'models'),
    ];
    for (const d of dirs) {
      try {
        const f = fs.readdirSync(d).find((n) => n.toLowerCase().endsWith('.vrm'));
        if (f) { cfg.modelPath = path.join(d, f); break; }
      } catch {}
    }
  }
}
function saveCfg() {
  if (TEST_DIR) return;
  try { fs.mkdirSync(path.dirname(cfgPath()), { recursive: true }); fs.writeFileSync(cfgPath(), JSON.stringify(cfg, null, 2)); } catch {}
}

function setIgnore(v) {
  if (!win || ignoring === v) return;
  ignoring = v;
  win.setIgnoreMouseEvents(v, { forward: true });
}

function createWindow() {
  const d = screen.getPrimaryDisplay();
  const b = d.bounds, wa = d.workArea;
  win = new BrowserWindow({
    x: b.x, y: b.y, width: b.width, height: b.height,
    transparent: true, frame: false, resizable: false, movable: false,
    hasShadow: false, skipTaskbar: true, alwaysOnTop: true, fullscreenable: false,
    enableLargerThanScreen: true, // macOS: allow covering the menu bar / Dock area
    backgroundColor: '#00000000',
    webPreferences: { preload: path.join(__dirname, 'preload.js'), backgroundThrottling: false },
  });
  win.setAlwaysOnTop(true, 'screen-saver');
  win.setVisibleOnAllWorkspaces?.(true, { visibleOnFullScreen: true });
  if (process.platform === 'darwin') win.setHiddenInMissionControl?.(true);
  setIgnore(true);
  win.loadFile(path.join(__dirname, 'src', 'index.html'));

  if (TEST_DIR) {
    win.webContents.on('console-message', (e) => console.log('[console]', e.message ?? e));
    win.webContents.on('render-process-gone', (_e, d) => console.log('[gone]', JSON.stringify(d)));
    win.webContents.on('did-fail-load', (_e, c, d) => console.log('[fail]', c, d));
  }
  // Ground = top of the taskbar, measured from the bottom of the window.
  const ground = (b.y + b.height) - (wa.y + wa.height);
  win.webContents.on('did-finish-load', () => {
    win.webContents.send('init', { cfg, ground, width: b.width, height: b.height, test: !!TEST_DIR });
  });

  // Poll the global cursor so the renderer can hit-test and look at it, even while click-through.
  const timer = setInterval(() => {
    if (!win || win.isDestroyed()) return clearInterval(timer);
    const p = screen.getCursorScreenPoint();
    const wb = win.getBounds();
    win.webContents.send('cursor', { x: p.x - wb.x, y: p.y - wb.y });
  }, 33);
}

function popupMenu() {
  const m = Menu.buildFromTemplate([
    { label: 'Wave', click: () => win.webContents.send('cmd', 'wave') },
    { label: 'Dance', click: () => win.webContents.send('cmd', 'dance') },
    { label: 'Sit down', click: () => win.webContents.send('cmd', 'sit') },
    { label: 'Bow', click: () => win.webContents.send('cmd', 'bow') },
    { label: 'Backflip', click: () => win.webContents.send('cmd', 'flip') },
    { type: 'separator' },
    { label: 'Walk around', type: 'checkbox', checked: cfg.walk, click: (i) => { cfg.walk = i.checked; saveCfg(); win.webContents.send('cfg', cfg); } },
    { label: 'Speech bubbles', type: 'checkbox', checked: cfg.bubbles, click: (i) => { cfg.bubbles = i.checked; saveCfg(); win.webContents.send('cfg', cfg); } },
    { label: 'Mute voice', type: 'checkbox', checked: cfg.muted, click: (i) => { cfg.muted = i.checked; saveCfg(); win.webContents.send('cfg', cfg); } },
    { label: 'Size', submenu: [
      ['Small', 260], ['Medium', 380], ['Large', 520], ['Huge', 720],
    ].map(([l, s]) => ({ label: l, type: 'radio', checked: cfg.size === s, click: () => { cfg.size = s; saveCfg(); win.webContents.send('cfg', cfg); } })) },
    { type: 'separator' },
    { label: 'Load VRM model…', click: chooseModel },
    { label: 'Open voice folder', click: () => { fs.mkdirSync(cfg.voiceDir, { recursive: true }); shell.openPath(cfg.voiceDir); } },
    { label: 'Reload voices', click: () => win.webContents.send('voices', listVoices()) },
    { type: 'separator' },
    { label: 'Quit MikuMate', click: () => app.quit() },
  ]);
  return m;
}

async function chooseModel() {
  setIgnore(false);
  const r = await dialog.showOpenDialog(win, { title: 'Choose a VRM model', filters: [{ name: 'VRM', extensions: ['vrm'] }], properties: ['openFile'] });
  if (!r.canceled && r.filePaths[0]) {
    cfg.modelPath = r.filePaths[0];
    saveCfg();
    win.webContents.send('cfg', cfg);
    win.webContents.send('load-model', cfg.modelPath);
  }
}

function listVoices() {
  // voices/<category>_<anything>.(ogg|mp3|wav)  categories: click, drag, drop, greet, idle, dance
  try {
    return fs.readdirSync(cfg.voiceDir)
      .filter((f) => /\.(ogg|mp3|wav|m4a)$/i.test(f))
      .map((f) => ({ cat: f.split(/[_\-. ]/)[0].toLowerCase(), path: path.join(cfg.voiceDir, f) }));
  } catch { return []; }
}

ipcMain.on('hit', (_e, over) => setIgnore(!over));
ipcMain.on('menu', () => popupMenu().popup({ window: win }));
ipcMain.on('choose-model', chooseModel);
ipcMain.handle('voices', () => listVoices());
ipcMain.handle('read-file', (_e, which) => {
  // Only serve the selected model, bundled animations, and voice files.
  let p;
  if (which === 'model') p = cfg.modelPath;
  else if (/^anim:[A-Za-z0-9_]+$/.test(which)) p = path.join(__dirname, 'anims', which.slice(5) + '.vrma');
  else if (which.startsWith('voice:')) {
    p = which.slice(6);
    if (path.dirname(p) !== cfg.voiceDir) throw new Error('denied');
  } else throw new Error('denied');
  const buf = fs.readFileSync(p);
  return buf.buffer.slice(buf.byteOffset, buf.byteOffset + buf.byteLength);
});

// Test harness: renderer asks for screenshots at scripted moments.
ipcMain.handle('snap', async (_e, name) => {
  if (!TEST_DIR) return;
  const img = await win.webContents.capturePage();
  fs.mkdirSync(TEST_DIR, { recursive: true });
  fs.writeFileSync(path.join(TEST_DIR, name + '.png'), img.toPNG());
});
ipcMain.on('test-done', () => app.quit());
ipcMain.on('log', (_e, m) => console.log('[renderer]', m));

app.whenReady().then(() => {
  if (process.platform === 'darwin') app.dock?.hide(); // live in the menu bar like a mascot, not the Dock
  loadCfg();
  setTimeout(createWindow, process.platform === 'linux' ? 300 : 0);
  try {
    let icon = nativeImage.createFromPath(path.join(__dirname, 'src', 'icon.png'));
    if (process.platform === 'darwin') icon = icon.resize({ width: 18, height: 18 });
    tray = new Tray(icon);
    tray.setToolTip('MikuMate');
    tray.setContextMenu(popupMenu());
    tray.on('click', () => tray.setContextMenu(popupMenu()));
  } catch {}
});
app.on('window-all-closed', () => app.quit());
