'use strict';

/*
 * Project Monitor — desktop host.
 *
 * A frameless Electron window that launches the local Rust host
 * (`project-monitor.exe`), waits for it to print the Host UI URL + per-run key,
 * and loads that UI inside the app. No browser tab, no cloud, LAN only.
 *
 * The embedded UI is still HTML/CSS (the same approach Tauri/WebView2 uses),
 * which is what lets the glassmorphism console stay pixel-identical to the
 * browser viewer's host page.
 */

const { app, BrowserWindow, Menu, dialog, ipcMain, shell } = require('electron');
const { spawn } = require('node:child_process');
const path = require('node:path');
const fs = require('node:fs');

const TEST_PATTERN =
  process.argv.includes('--test-pattern') || process.env.PM_TEST_PATTERN === '1';
const HOST_START_TIMEOUT_MS = 20_000;

let mainWindow = null;
let hostProcess = null;
let hostUiUrl = null;
let allowedHost = '';
let allowedPort = '';
let quitting = false;
let uiLoaded = false;
let loadRetries = 0;
let lineBuffer = '';
const hostLog = [];

function logHostLine(line) {
  const trimmed = line.trim();
  if (!trimmed) return;
  hostLog.push(trimmed);
  if (hostLog.length > 120) hostLog.shift();
  console.log(`[host] ${trimmed}`);
}

function hostLogTail() {
  return hostLog.slice(-18).join('\n');
}

function hostBinaryCandidates() {
  if (app.isPackaged) {
    return [
      path.join(process.resourcesPath, 'dist', 'project-monitor.exe'),
      path.join(process.resourcesPath, 'host-runtime', 'project-monitor.exe'),
      path.join(process.resourcesPath, 'project-monitor.exe'),
    ];
  }
  return [path.join(__dirname, '..', 'dist', 'project-monitor.exe')];
}

function findHostBinary() {
  return hostBinaryCandidates().find((candidate) => fs.existsSync(candidate)) || null;
}

function splashUrl() {
  const html = `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="color-scheme" content="dark">
<style>
  :root { color-scheme: dark; }
  * { box-sizing: border-box; }
  html, body { margin: 0; height: 100%; overflow: hidden; }
  body {
    font-family: "Segoe UI Variable Display", "Segoe UI", system-ui, sans-serif;
    color: #eef5ff; background: #050814; display: grid; place-items: center;
    -webkit-app-region: drag; user-select: none;
  }
  .bg { position: fixed; inset: 0; overflow: hidden;
    background:
      radial-gradient(60% 55% at 18% 16%, rgba(86, 196, 255, .34), transparent 62%),
      radial-gradient(50% 50% at 84% 26%, rgba(160, 120, 255, .32), transparent 62%),
      radial-gradient(55% 55% at 60% 92%, rgba(60, 236, 205, .20), transparent 64%),
      linear-gradient(145deg, #060a18 0%, #0a1230 48%, #070a1c 100%);
  }
  .orb { position: absolute; border-radius: 999px; filter: blur(72px); opacity: .55; animation: drift 14s ease-in-out infinite alternate; }
  .orb.a { width: 360px; height: 360px; left: -90px; top: -80px; background: #4ecbff; }
  .orb.b { width: 420px; height: 420px; right: -120px; top: 18%; background: #9d7bff; animation-delay: -5s; }
  .orb.c { width: 320px; height: 320px; left: 36%; bottom: -150px; background: #41e8c8; animation-delay: -9s; }
  @keyframes drift { from { transform: translate3d(0, 0, 0) scale(1); } to { transform: translate3d(24px, -20px, 0) scale(1.08); } }
  .card {
    position: relative; width: min(470px, calc(100vw - 56px)); padding: 34px 36px 30px;
    border-radius: 30px; text-align: center;
    background: linear-gradient(145deg, rgba(255,255,255,.14), rgba(255,255,255,.055));
    border: 1px solid rgba(255,255,255,.20);
    box-shadow: 0 34px 90px rgba(0,0,0,.55), inset 0 1px 0 rgba(255,255,255,.32);
    backdrop-filter: blur(30px) saturate(170%);
  }
  .mark { width: 68px; height: 68px; margin: 0 auto 18px; border-radius: 20px; display: grid; place-items: center;
    background: linear-gradient(135deg, rgba(110,225,255,.32), rgba(170,130,255,.28));
    border: 1px solid rgba(255,255,255,.24); box-shadow: inset 0 1px 0 rgba(255,255,255,.35); color: #c9f3ff; }
  .mark svg { width: 38px; height: 38px; }
  h1 { margin: 0; font-size: 24px; font-weight: 650; letter-spacing: -.02em; }
  p { margin: 9px 0 0; color: rgba(223,235,255,.72); font-size: 13.5px; line-height: 1.55; }
  .status { margin-top: 22px; display: inline-flex; align-items: center; gap: 10px; padding: 9px 15px;
    border-radius: 999px; background: rgba(8,14,32,.5); border: 1px solid rgba(255,255,255,.13);
    color: #cfe7ff; font-size: 12.5px; letter-spacing: .01em; }
  .spinner { width: 14px; height: 14px; border-radius: 50%; border: 2px solid rgba(255,255,255,.2); border-top-color: #7ee8ff; animation: spin .8s linear infinite; }
  @keyframes spin { to { transform: rotate(360deg); } }
  .note { margin-top: 15px; font-size: 11.5px; color: rgba(205,220,245,.45); letter-spacing: .05em; text-transform: uppercase; }
</style></head>
<body>
  <div class="bg"><span class="orb a"></span><span class="orb b"></span><span class="orb c"></span></div>
  <div class="card">
    <div class="mark" aria-hidden="true">
      <svg viewBox="0 0 32 32" fill="none"><rect x="2.5" y="5.5" width="27" height="17" rx="4.5" stroke="currentColor" stroke-width="1.8"/><path d="M10 27h12M16 22.5V27" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M9 13.5c2.2-2.4 4.4-2.4 6.5 0s4.3 2.4 6.5 0" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>
    </div>
    <h1>Project Monitor</h1>
    <p>Starting the local display host on your network…</p>
    <div class="status"><span class="spinner"></span><span>Launching secure LAN session</span></div>
    <div class="note">Local network only · no cloud</div>
  </div>
</body></html>`;
  return `data:text/html;charset=utf-8,${encodeURIComponent(html)}`;
}

function isNavigationAbort(error) {
  if (!error) return false;
  return error.code === 'ERR_ABORTED' || String(error.message || error).includes('(-3)');
}

function createWindow() {
  const iconPath = path.join(__dirname, 'assets', 'icon.png');
  mainWindow = new BrowserWindow({
    width: 1360,
    height: 880,
    minWidth: 980,
    minHeight: 660,
    show: false,
    frame: false,
    backgroundColor: '#070b18',
    title: 'Project Monitor',
    icon: fs.existsSync(iconPath) ? iconPath : undefined,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      spellcheck: false,
      backgroundThrottling: false,
    },
  });

  Menu.setApplicationMenu(null);

  mainWindow.once('ready-to-show', () => {
    if (mainWindow && !quitting) mainWindow.show();
  });

  mainWindow.on('page-title-updated', (event) => {
    event.preventDefault();
    if (mainWindow) mainWindow.setTitle('Project Monitor');
  });

  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    if (/^https?:\/\//i.test(url)) shell.openExternal(url);
    return { action: 'deny' };
  });

  mainWindow.webContents.on('will-navigate', (event, targetUrl) => {
    if (!hostUiUrl) return;
    try {
      if (new URL(targetUrl).origin === new URL(hostUiUrl).origin) return;
    } catch (_) {
      /* fall through */
    }
    if (/^https?:\/\//i.test(targetUrl)) {
      event.preventDefault();
      shell.openExternal(targetUrl);
    }
  });

  mainWindow.webContents.on(
    'did-fail-load',
    (_event, errorCode, errorDescription, validatedURL, isMainFrame) => {
      if (!isMainFrame || errorCode === -3) return; // -3 = aborted (normal navigation)
      console.error(`[desktop] failed to load ${validatedURL}: ${errorCode} ${errorDescription}`);
      if (uiLoaded && hostUiUrl && !quitting && loadRetries < 6) {
        loadRetries += 1;
        setTimeout(() => {
          if (mainWindow && hostUiUrl) mainWindow.loadURL(hostUiUrl).catch(() => {});
        }, 400 * loadRetries);
      }
    }
  );

  mainWindow.on('closed', () => {
    mainWindow = null;
  });

  mainWindow.loadURL(splashUrl()).catch((error) => {
    // (-3)/ERR_ABORTED is expected when the host starts quickly and replaces the splash.
    if (!isNavigationAbort(error)) console.error('[desktop] splash failed', error);
  });
}

function loadHostUi(url) {
  if (!mainWindow || quitting) return;
  hostUiUrl = url;
  uiLoaded = true;
  loadRetries = 0;
  try {
    const parsed = new URL(url);
    allowedHost = parsed.hostname;
    allowedPort = parsed.port || '443';
  } catch (error) {
    failStartup(`The host printed an invalid Host UI URL: ${url}`);
    return;
  }
  console.log(`[desktop] loading Host UI for ${allowedHost}:${allowedPort}`);
  mainWindow.loadURL(url).catch((error) => {
    if (!isNavigationAbort(error)) console.error('[desktop] loadURL error', error);
  });
}

function handleHostLine(line) {
  logHostLine(line);
  if (hostUiUrl) return;
  const uiMatch = line.match(/Host UI\s*:\s*(https?:\/\/\S+)/i);
  if (uiMatch) {
    loadHostUi(uiMatch[1]);
  }
}

function attachHostOutput(stream, label) {
  stream.setEncoding('utf8');
  stream.on('data', (chunk) => {
    lineBuffer += chunk;
    let newline;
    while ((newline = lineBuffer.indexOf('\n')) !== -1) {
      const line = lineBuffer.slice(0, newline).replace(/\r$/, '');
      lineBuffer = lineBuffer.slice(newline + 1);
      if (label === 'stderr') logHostLine(`[stderr] ${line}`);
      else handleHostLine(line);
    }
    if (lineBuffer.length > 16_000) {
      // No newline in a very long stretch; keep memory bounded.
      lineBuffer = lineBuffer.slice(-4_000);
    }
  });
}

function failStartup(message) {
  if (quitting) return;
  quitting = true;
  const detail = hostLogTail();
  dialog.showErrorBox(
    'Project Monitor could not start',
    `${message}${detail ? `\n\nHost output:\n${detail}` : ''}`
  );
  killHost();
  app.quit();
}

function killHost() {
  const child = hostProcess;
  hostProcess = null;
  if (!child) return;
  try {
    if (!child.killed && child.exitCode === null) child.kill();
  } catch (error) {
    console.error('[desktop] failed to stop host', error);
  }
}

function startHost() {
  const binary = findHostBinary();
  if (!binary) {
    failStartup(
      'The Rust host binary (project-monitor.exe) was not found next to the desktop app.\n' +
        'Run "cargo build --bins" or place the built dist/ folder in the app resources.'
    );
    return;
  }

  const pin = String(Math.floor(1000 + Math.random() * 9000));
  const args = ['--pin', pin];
  if (TEST_PATTERN) args.push('--test-pattern');

  console.log(`[desktop] spawning ${binary} ${args.join(' ')}`);
  try {
    hostProcess = spawn(binary, args, {
      cwd: path.dirname(binary),
      windowsHide: true,
      stdio: ['ignore', 'pipe', 'pipe'],
      env: { ...process.env },
    });
  } catch (error) {
    failStartup(`Could not launch the host process: ${error.message}`);
    return;
  }

  attachHostOutput(hostProcess.stdout, 'stdout');
  attachHostOutput(hostProcess.stderr, 'stderr');

  hostProcess.on('error', (error) => {
    failStartup(`Host process error: ${error.message}`);
  });

  hostProcess.on('exit', (code, signal) => {
    console.log(`[desktop] host exited code=${code} signal=${signal}`);
    hostProcess = null;
    if (quitting) return;
    if (!hostUiUrl) {
      failStartup('The local host stopped before it was ready (is port 7443 already in use?).');
      return;
    }
    quitting = true;
    dialog.showErrorBox(
      'Project Monitor host stopped',
      `The local streaming host exited unexpectedly (code ${code ?? 'unknown'}).\n\n${hostLogTail()}`
    );
    app.quit();
  });

  setTimeout(() => {
    if (!hostUiUrl && !quitting) {
      failStartup('Timed out waiting for the local host to start.');
    }
  }, HOST_START_TIMEOUT_MS);
}

// Accept the self-signed certificate ONLY for the local host origin we spawned.
app.on('certificate-error', (event, _webContents, url, _error, _certificate, callback) => {
  try {
    const parsed = new URL(url);
    const port = parsed.port || '443';
    if (allowedHost && parsed.hostname === allowedHost && port === allowedPort) {
      event.preventDefault();
      callback(true);
      return;
    }
  } catch (_) {
    /* fall through: reject */
  }
  callback(false);
});

ipcMain.on('pm:window-control', (event, action) => {
  const win = BrowserWindow.fromWebContents(event.sender);
  if (!win) return;
  if (action === 'minimize') win.minimize();
  else if (action === 'toggle-maximize') {
    if (win.isMaximized()) win.unmaximize();
    else win.maximize();
  } else if (action === 'close') win.close();
});

ipcMain.on('pm:open-external', (_event, url) => {
  if (typeof url === 'string' && /^https?:\/\//i.test(url)) {
    shell.openExternal(url).catch(() => {});
  }
});

const gotSingleInstanceLock = app.requestSingleInstanceLock();
if (!gotSingleInstanceLock) {
  app.quit();
} else {
  app.on('second-instance', () => {
    if (!mainWindow) return;
    if (mainWindow.isMinimized()) mainWindow.restore();
    mainWindow.show();
    mainWindow.focus();
  });

  app.whenReady().then(() => {
    app.setAppUserModelId('com.projectmonitor.desktop');
    createWindow();
    startHost();
  });

  app.on('before-quit', () => {
    quitting = true;
    killHost();
  });

  app.on('window-all-closed', () => {
    app.quit();
  });
}
