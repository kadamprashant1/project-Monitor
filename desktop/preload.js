'use strict';

/*
 * Preload for the Project Monitor desktop window.
 *
 * It runs for both the splash page and the Host Console. On the console it
 * injects frameless window controls and makes the glass top bar draggable,
 * without modifying what the LAN browser sees.
 */

const { ipcRenderer } = require('electron');

const DESKTOP_CSS = `
html.pm-desktop,
html.pm-desktop body { overscroll-behavior: none; }

html.pm-desktop .topbar {
  position: relative;
  -webkit-app-region: drag;
  padding-right: 154px !important;
}
html.pm-desktop .topbar a,
html.pm-desktop .topbar button,
html.pm-desktop .topbar input,
html.pm-desktop .topbar .status-pill {
  -webkit-app-region: no-drag;
}

#pm-win-controls {
  position: absolute;
  top: 50%;
  right: 18px;
  transform: translateY(-50%);
  z-index: 2147483000;
  display: flex;
  align-items: center;
  gap: 5px;
  padding: 4px;
  border-radius: 14px;
  background: rgba(10, 16, 34, 0.38);
  border: 1px solid rgba(255, 255, 255, 0.14);
  box-shadow: 0 10px 28px rgba(0, 0, 0, 0.28), inset 0 1px 0 rgba(255, 255, 255, 0.18);
  -webkit-backdrop-filter: blur(18px) saturate(150%);
  backdrop-filter: blur(18px) saturate(150%);
  -webkit-app-region: no-drag;
  font-family: "Segoe UI Variable", "Segoe UI", system-ui, sans-serif;
}
#pm-win-controls button {
  width: 32px;
  height: 30px;
  display: grid;
  place-items: center;
  padding: 0;
  border: 0;
  border-radius: 9px;
  background: transparent;
  color: rgba(232, 242, 255, 0.82);
  cursor: default;
  transition: background 120ms ease, color 120ms ease, transform 120ms ease;
}
#pm-win-controls button:hover {
  background: rgba(255, 255, 255, 0.13);
  color: #ffffff;
}
#pm-win-controls button:active { transform: scale(0.94); }
#pm-win-controls button[data-action="close"]:hover {
  background: rgba(255, 86, 110, 0.78);
  color: #ffffff;
}
#pm-win-controls svg {
  width: 13px;
  height: 13px;
  display: block;
  pointer-events: none;
}
html.pm-desktop ::-webkit-scrollbar { width: 10px; }
html.pm-desktop ::-webkit-scrollbar-track { background: transparent; }
html.pm-desktop ::-webkit-scrollbar-thumb {
  background: rgba(255, 255, 255, 0.16);
  border-radius: 999px;
  border: 2px solid transparent;
  background-clip: padding-box;
}
html.pm-desktop ::-webkit-scrollbar-thumb:hover { background-color: rgba(255, 255, 255, 0.26); }

@media (max-width: 1100px) {
  html.pm-desktop .topbar { padding-right: 140px !important; }
}
`;

function injectDesktopChrome() {
  // Splash page: no console top bar, so nothing to inject.
  if (!document.querySelector('.topbar')) return;
  if (document.getElementById('pm-win-controls')) return;

  document.documentElement.classList.add('pm-desktop');

  const style = document.createElement('style');
  style.id = 'pm-desktop-style';
  style.textContent = DESKTOP_CSS;
  document.head.appendChild(style);

  const controls = document.createElement('div');
  controls.id = 'pm-win-controls';
  controls.setAttribute('role', 'group');
  controls.setAttribute('aria-label', 'Window controls');
  controls.innerHTML = `
    <button type="button" data-action="minimize" aria-label="Minimize" title="Minimize">
      <svg viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="M2 6.5h8" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/></svg>
    </button>
    <button type="button" data-action="toggle-maximize" aria-label="Maximize or restore" title="Maximize">
      <svg viewBox="0 0 12 12" fill="none" aria-hidden="true"><rect x="2.2" y="2.2" width="7.6" height="7.6" rx="1.6" stroke="currentColor" stroke-width="1.3"/></svg>
    </button>
    <button type="button" data-action="close" aria-label="Close" title="Close">
      <svg viewBox="0 0 12 12" fill="none" aria-hidden="true"><path d="m2.6 2.6 6.8 6.8M9.4 2.6 2.6 9.4" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/></svg>
    </button>
  `;
  controls.addEventListener('click', (event) => {
    const button = event.target.closest('button[data-action]');
    if (!button) return;
    ipcRenderer.send('pm:window-control', button.dataset.action);
  });

  // Double-clicking empty top-bar space toggles maximize like a native title bar.
  const topbar = document.querySelector('.topbar');
  if (topbar) {
    topbar.addEventListener('dblclick', (event) => {
      if (event.target.closest('a, button, input, .status-pill')) return;
      ipcRenderer.send('pm:window-control', 'toggle-maximize');
    });
  }

  // Keep the controls inside the glass top bar so they stay aligned on resize.
  const host = topbar || document.body;
  host.appendChild(controls);
}

window.addEventListener('DOMContentLoaded', () => {
  injectDesktopChrome();
  // The Host Console is static, but guard against delayed re-renderers anyway.
  if (!document.querySelector('.topbar')) {
    const observer = new MutationObserver(() => {
      if (document.querySelector('.topbar')) {
        injectDesktopChrome();
        observer.disconnect();
      }
    });
    observer.observe(document.documentElement, { childList: true, subtree: true });
    setTimeout(() => observer.disconnect(), 4000);
  }
});
