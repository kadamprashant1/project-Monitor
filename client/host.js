/* Project Monitor — glassmorphism host dashboard (dependency-free).
 *
 * The dashboard talks only to same-origin /api/host/* endpoints and sends the
 * per-run host key from the URL fragment (or sessionStorage) in X-Host-Key.
 * Polling is 1 Hz. Computed FPS/bitrate are derived from cumulative host
 * counters, so they are approximate and exist for at-a-glance monitoring.
 */
(() => {
  'use strict';

  const $ = (id) => document.getElementById(id);

  const els = {
    lockLayer: $('lockLayer'), lockForm: $('lockForm'), keyInput: $('keyInput'),
    lockMsg: $('lockMsg'),
    statusPill: $('statusPill'), statusText: $('statusText'), openViewer: $('openViewer'),
    secureUrl: $('secureUrl'), pinValue: $('pinValue'), portText: $('portText'),
    copyUrl: $('copyUrl'), copyPin: $('copyPin'),
    qrImg: $('qrImg'), qrSkeleton: $('qrSkeleton'),
    statClient: $('statClient'), statClientSub: $('statClientSub'),
    statFps: $('statFps'), statFpsSub: $('statFpsSub'),
    statBitrate: $('statBitrate'), statBitrateSub: $('statBitrateSub'),
    statEncode: $('statEncode'), statEncodeSub: $('statEncodeSub'),
    fpsChart: $('fpsChart'), chartEmpty: $('chartEmpty'), uptimeText: $('uptimeText'),
    footTime: $('footTime'), footFrames: $('footFrames'), footKeyframes: $('footKeyframes'),
    footBytes: $('footBytes'),
    inputToggle: $('inputToggle'), inputBadge: $('inputBadge'), inputHint: $('inputHint'),
    sessionHint: $('sessionHint'), disconnectBtn: $('disconnectBtn'),
    metaSource: $('metaSource'), metaEncoder: $('metaEncoder'), metaMode: $('metaMode'),
    metaCapture: $('metaCapture'), metaVersion: $('metaVersion'),
    toast: $('toast'),
  };

  const state = {
    key: '',
    pollTimer: 0,
    polling: false,
    qrObjectUrl: '',
    last: null,
    prev: null,          // { t, frames, bytes, sessionId }
    fpsSmooth: 0,
    kbpsSmooth: 0,
    history: [],         // smoothed fps samples for the chart
    failures: 0,
    toastTimer: 0,
    historySession: '',
  };

  // ── Key handling / API ──────────────────────────────────────────────────

  function readKeyFromLocation() {
    const hash = new URLSearchParams(location.hash.slice(1));
    const fromHash = hash.get('key');
    if (fromHash) {
      try { sessionStorage.setItem('pm_host_key', fromHash); } catch (_) {}
      // Keep the key out of the address bar/history after consuming it.
      history.replaceState(null, '', location.pathname + location.search);
      return fromHash;
    }
    try { return sessionStorage.getItem('pm_host_key') || ''; } catch (_) { return ''; }
  }

  async function api(path, options = {}) {
    const headers = new Headers(options.headers || {});
    headers.set('X-Host-Key', state.key);
    if (options.body && !headers.has('Content-Type')) {
      headers.set('Content-Type', 'application/json');
    }
    const response = await fetch(path, {
      ...options, headers, cache: 'no-store', credentials: 'same-origin',
    });
    if (response.status === 401) {
      const err = new Error('unauthorized');
      err.unauthorized = true;
      throw err;
    }
    if (!response.ok) {
      let message = `Request failed (${response.status})`;
      try {
        const data = await response.json();
        message = data.message || data.error || message;
      } catch (_) {}
      throw new Error(message);
    }
    return response;
  }

  // ── Toast / lock layer ──────────────────────────────────────────────────

  function toast(message) {
    els.toast.textContent = message;
    els.toast.classList.add('show');
    clearTimeout(state.toastTimer);
    state.toastTimer = setTimeout(() => els.toast.classList.remove('show'), 2400);
  }

  function stopPolling() {
    if (state.pollTimer) {
      clearInterval(state.pollTimer);
      state.pollTimer = 0;
    }
  }

  function showLock(message) {
    stopPolling();
    els.lockLayer.hidden = false;
    els.lockMsg.textContent = message || '';
    setTimeout(() => { try { els.keyInput.focus(); } catch (_) {} }, 40);
  }

  function hideLock() {
    els.lockLayer.hidden = true;
    els.lockMsg.textContent = '';
    els.keyInput.value = '';
  }

  async function unlockWith(key, quiet) {
    const candidate = String(key || '').trim();
    if (!candidate) {
      if (!quiet) els.lockMsg.textContent = 'Paste the host key printed in the terminal.';
      return false;
    }
    const previous = state.key;
    state.key = candidate;
    try {
      const response = await api('/api/host/status');
      const data = await response.json();
      try { sessionStorage.setItem('pm_host_key', candidate); } catch (_) {}
      hideLock();
      state.last = data;
      state.failures = 0;
      render(data);
      loadQr();
      startPolling();
      return true;
    } catch (err) {
      state.key = previous;
      console.error('Host Console unlock failed:', err);
      if (err && err.unauthorized) {
        if (!quiet) els.lockMsg.textContent = 'That host key was not accepted.';
        return false;
      }
      if (!quiet) els.lockMsg.textContent = 'Host is not reachable yet. Is the project still running?';
      return false;
    }
  }

  els.lockForm.addEventListener('submit', (event) => {
    event.preventDefault();
    const key = els.keyInput.value.trim();
    if (key) unlockWith(key, false);
  });

  // ── Polling ─────────────────────────────────────────────────────────────

  function startPolling() {
    stopPolling();
    refresh();
    state.pollTimer = setInterval(refresh, 1000);
  }

  async function refresh() {
    if (state.polling) return;
    state.polling = true;
    try {
      const response = await api('/api/host/status');
      const data = await response.json();
      state.failures = 0;
      state.last = data;
      render(data);
    } catch (err) {
      if (err && err.unauthorized) {
        state.polling = false;
        showLock('The host key is missing or has changed. Reopen the Host UI link from the terminal.');
        return;
      }
      state.failures += 1;
      if (state.failures >= 2) setStatus('error', 'Host unreachable');
    } finally {
      state.polling = false;
    }
  }

  async function loadQr() {
    try {
      const response = await api('/api/host/qr.svg');
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      if (state.qrObjectUrl) URL.revokeObjectURL(state.qrObjectUrl);
      state.qrObjectUrl = url;
      els.qrImg.src = url;
      els.qrImg.hidden = false;
      els.qrSkeleton.style.display = 'none';
    } catch (err) {
      if (err && err.unauthorized) showLock('The host key is missing or has changed.');
    }
  }

  // ── Rendering ───────────────────────────────────────────────────────────

  function setStatus(kind, text) {
    els.statusPill.classList.remove('waiting', 'live', 'error');
    els.statusPill.classList.add(kind);
    els.statusText.textContent = text;
  }

  function shortId(id) {
    const text = String(id || '');
    if (text.length <= 18) return text;
    return text.slice(0, 16) + '…';
  }

  function fmtDuration(totalSeconds) {
    const s = Math.max(0, Math.floor(Number(totalSeconds) || 0));
    if (s < 60) return `${s}s`;
    const m = Math.floor(s / 60);
    if (m < 60) return `${m}m ${s % 60}s`;
    const h = Math.floor(m / 60);
    return `${h}h ${m % 60}m`;
  }

  function fmtBytes(bytes) {
    const n = Number(bytes) || 0;
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
    if (n < 1024 * 1024 * 1024) return `${(n / (1024 * 1024)).toFixed(1)} MB`;
    return `${(n / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  function fmtClock(unixMs) {
    const ms = Number(unixMs) || 0;
    if (ms <= 0) return '—';
    try {
      return new Date(ms).toLocaleTimeString([], {
        hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false,
      });
    } catch (_) { return '—'; }
  }

  function prettySource(source) {
    const text = String(source || '');
    if (!text) return '—';
    if (/test[- ]pattern/i.test(text)) return 'Test pattern (not capture)';
    if (/dxgi|desktop[- ]duplication/i.test(text)) return 'DXGI Desktop Duplication';
    return text;
  }

  function prettyEncoder(encoder) {
    const text = String(encoder || '');
    if (!text) return 'OpenH264 · software';
    if (/openh264/i.test(text)) return 'OpenH264 · software';
    return text;
  }

  function resetTelemetry(emptyMessage) {
    state.prev = null;
    state.fpsSmooth = 0;
    state.kbpsSmooth = 0;
    state.history = [];
    state.historySession = '';
    els.statFps.textContent = '—';
    els.statFpsSub.textContent = emptyMessage || 'No frames yet';
    els.statBitrate.textContent = '—';
    els.statBitrateSub.textContent = 'Software H.264';
    els.statEncode.textContent = '—';
    els.statEncodeSub.textContent = 'Last frame';
    els.footTime.textContent = '—';
    els.footFrames.textContent = '0';
    els.footKeyframes.textContent = '0';
    els.footBytes.textContent = '0 B';
    els.uptimeText.textContent = 'Session —';
    els.chartEmpty.classList.remove('hidden');
    drawChart();
  }

  function render(data) {
    // Header / access details
    els.secureUrl.textContent = data.secure_url;
    els.openViewer.href = data.secure_url;
    els.pinValue.textContent = data.pin || '••••';
    els.portText.textContent = String(data.port || '');
    els.metaVersion.textContent = 'v' + (data.version || '—');
    els.metaCapture.textContent = data.test_pattern ? 'Synthetic test pattern' : 'Primary display · DXGI';
    if (!data.session) {
      els.metaSource.textContent = '—';
      els.metaEncoder.textContent = 'OpenH264 · software';
      els.metaMode.textContent = '1280 × 720 · 30 fps';
    }

    const session = data.session || null;
    const streaming = !!(session && session.state === 'streaming');
    const media = streaming && session.media ? session.media : null;

    els.inputToggle.disabled = !streaming;
    els.disconnectBtn.disabled = !streaming;

    if (!session) {
      setStatus('waiting', 'Waiting for viewer');
      els.statClient.textContent = 'No viewer';
      els.statClientSub.textContent = 'Waiting for pairing';
      els.sessionHint.textContent = 'No viewer connected yet.';
      els.inputToggle.setAttribute('aria-checked', 'false');
      els.inputBadge.textContent = 'Locked';
      els.inputBadge.classList.remove('on');
      els.inputBadge.classList.add('off');
      els.inputHint.textContent = 'Input is locked until a viewer is streaming and you approve it.';
      resetTelemetry('No frames yet');
      return;
    }

    // A session exists, but media has not started yet.
    els.statClient.textContent = shortId(session.client_id);
    els.statClient.title = session.client_id || '';
    if (!streaming || !media) {
      setStatus('waiting', 'Viewer negotiating');
      els.statClientSub.textContent = 'Establishing secure stream…';
      els.sessionHint.textContent = `Session ${session.id} is negotiating WebRTC.`;
      els.inputToggle.setAttribute('aria-checked', 'false');
      els.inputBadge.textContent = 'Locked';
      els.inputBadge.classList.remove('on');
      els.inputBadge.classList.add('off');
      els.inputHint.textContent = 'Input becomes available once the stream is live.';
      resetTelemetry('Waiting for first frame');
      return;
    }

    // Streaming state
    setStatus('live', 'Streaming live');
    const connected = fmtDuration(session.connected_s);
    els.statClientSub.textContent = `Connected ${connected}`;
    els.sessionHint.textContent = `Streaming ${session.id} · ${shortId(session.client_id)}`;
    els.uptimeText.textContent = `Session ${connected}`;

    const frames = Number(media.frames_encoded) || 0;
    const bytes = Number(media.bytes_encoded) || 0;
    const now = performance.now();

    if (state.historySession !== session.id) {
      state.historySession = session.id;
      state.prev = null;
      state.history = [];
      state.fpsSmooth = 0;
      state.kbpsSmooth = 0;
    }

    if (state.prev) {
      const dt = (now - state.prev.t) / 1000;
      if (dt >= 0.2) {
        const rawFps = Math.max(0, (frames - state.prev.frames) / dt);
        // bytes/sec * 8 / 1000 = kilobits/sec
        const rawKbps = Math.max(0, ((bytes - state.prev.bytes) * 8) / 1000 / dt);
        state.fpsSmooth = state.fpsSmooth > 0
          ? state.fpsSmooth * 0.62 + rawFps * 0.38
          : rawFps;
        state.kbpsSmooth = state.kbpsSmooth > 0
          ? state.kbpsSmooth * 0.58 + rawKbps * 0.42
          : rawKbps;
        state.history.push(state.fpsSmooth);
        if (state.history.length > 54) state.history.shift();
        state.prev = { t: now, frames, bytes, sessionId: session.id };
      }
    } else {
      state.prev = { t: now, frames, bytes, sessionId: session.id };
    }

    els.statFps.textContent = state.fpsSmooth > 0 ? state.fpsSmooth.toFixed(1) : '0.0';
    els.statFpsSub.textContent = `${frames.toLocaleString()} frames · ${Number(media.keyframes) || 0} keyframes`;
    els.statBitrate.textContent = state.kbpsSmooth > 0 ? Math.round(state.kbpsSmooth).toLocaleString() : '0';
    els.statBitrateSub.textContent = prettyEncoder(media.encoder);
    els.statEncode.textContent = media.encode_ms_last ? Number(media.encode_ms_last).toFixed(1) : '—';
    els.statEncodeSub.textContent = 'Last encoded frame';

    els.metaSource.textContent = prettySource(media.source);
    els.metaEncoder.textContent = prettyEncoder(media.encoder);
    els.metaMode.textContent = media.mode
      ? String(media.mode).replace(' (fixed starter mode)', '')
      : '1280 × 720 · 30 fps';
    els.metaCapture.textContent = /test[- ]pattern/i.test(String(media.source || ''))
      ? 'Synthetic test pattern'
      : 'Primary display · DXGI';

    els.footTime.textContent = fmtClock(media.last_encode_unix_ms);
    els.footFrames.textContent = frames.toLocaleString();
    els.footKeyframes.textContent = (Number(media.keyframes) || 0).toLocaleString();
    els.footBytes.textContent = fmtBytes(bytes);

    if (state.history.length >= 2) {
      els.chartEmpty.classList.add('hidden');
    } else {
      els.chartEmpty.classList.remove('hidden');
    }
    drawChart();

    const allowed = !!session.input_enabled;
    els.inputToggle.setAttribute('aria-checked', allowed ? 'true' : 'false');
    els.inputBadge.textContent = allowed ? 'Approved' : 'Locked';
    els.inputBadge.classList.toggle('on', allowed);
    els.inputBadge.classList.toggle('off', !allowed);
    els.inputHint.textContent = allowed
      ? 'Input injection is live for this session.'
      : 'Input is locked. Toggle approval on to control this PC from the viewer.';
  }

  // ── Chart ───────────────────────────────────────────────────────────────

  function drawChart() {
    const canvas = els.fpsChart;
    const wrap = canvas.parentElement;
    if (!wrap) return;
    const w = Math.max(1, wrap.clientWidth);
    const h = Math.max(1, wrap.clientHeight);
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const pixelW = Math.round(w * dpr);
    const pixelH = Math.round(h * dpr);
    if (canvas.width !== pixelW || canvas.height !== pixelH) {
      canvas.width = pixelW;
      canvas.height = pixelH;
    }
    const ctx = canvas.getContext('2d');
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, w, h);

    const padL = 4;
    const padR = 4;
    const padT = 12;
    const padB = 6;
    const plotH = h - padT - padB;

    // horizontal reference lines
    ctx.lineWidth = 1;
    for (let i = 0; i <= 3; i += 1) {
      const y = Math.round(padT + (plotH * i) / 3) + 0.5;
      ctx.strokeStyle = i === 3 ? 'rgba(255,255,255,.10)' : 'rgba(255,255,255,.055)';
      ctx.beginPath();
      ctx.moveTo(0, y);
      ctx.lineTo(w, y);
      ctx.stroke();
    }

    const values = state.history;
    if (values.length < 2) return;
    const peak = Math.max(30, ...values) * 1.16;
    const stepX = (w - padL - padR) / (values.length - 1);
    const points = values.map((value, index) => ({
      x: padL + stepX * index,
      y: padT + plotH * (1 - Math.min(value, peak) / peak),
    }));

    // soft area under the curve
    const area = ctx.createLinearGradient(0, padT, 0, h);
    area.addColorStop(0, 'rgba(126, 232, 255, 0.30)');
    area.addColorStop(0.55, 'rgba(154, 160, 255, 0.10)');
    area.addColorStop(1, 'rgba(126, 232, 255, 0)');
    ctx.beginPath();
    ctx.moveTo(points[0].x, h - padB);
    ctx.lineTo(points[0].x, points[0].y);
    for (let i = 1; i < points.length; i += 1) {
      const prev = points[i - 1];
      const cur = points[i];
      const cx = (prev.x + cur.x) / 2;
      ctx.bezierCurveTo(cx, prev.y, cx, cur.y, cur.x, cur.y);
    }
    ctx.lineTo(points[points.length - 1].x, h - padB);
    ctx.closePath();
    ctx.fillStyle = area;
    ctx.fill();

    // line
    const stroke = ctx.createLinearGradient(0, 0, w, 0);
    stroke.addColorStop(0, '#7ee8ff');
    stroke.addColorStop(0.55, '#a8c2ff');
    stroke.addColorStop(1, '#c9b2ff');
    ctx.beginPath();
    ctx.moveTo(points[0].x, points[0].y);
    for (let i = 1; i < points.length; i += 1) {
      const prev = points[i - 1];
      const cur = points[i];
      const cx = (prev.x + cur.x) / 2;
      ctx.bezierCurveTo(cx, prev.y, cx, cur.y, cur.x, cur.y);
    }
    ctx.lineWidth = 2.1;
    ctx.lineJoin = 'round';
    ctx.lineCap = 'round';
    ctx.strokeStyle = stroke;
    ctx.shadowColor = 'rgba(126, 232, 255, 0.55)';
    ctx.shadowBlur = 12;
    ctx.stroke();
    ctx.shadowBlur = 0;

    // live head dot
    const head = points[points.length - 1];
    ctx.beginPath();
    ctx.arc(head.x, head.y, 3.4, 0, Math.PI * 2);
    ctx.fillStyle = '#f0fdff';
    ctx.shadowColor = '#7ee8ff';
    ctx.shadowBlur = 16;
    ctx.fill();
    ctx.shadowBlur = 0;
  }

  // ── Actions ─────────────────────────────────────────────────────────────

  async function toggleInput() {
    const currently = els.inputToggle.getAttribute('aria-checked') === 'true';
    const desired = !currently;
    els.inputToggle.disabled = true;
    try {
      const response = await api('/api/host/input', {
        method: 'POST',
        body: JSON.stringify({ enabled: desired }),
      });
      const data = await response.json();
      state.last = data;
      render(data);
      toast(desired ? 'Input approved for this viewer' : 'Input locked');
    } catch (err) {
      toast(err && err.unauthorized ? 'Host key rejected' : (err.message || 'Could not change input'));
    } finally {
      const streaming = !!(state.last && state.last.session && state.last.session.state === 'streaming');
      els.inputToggle.disabled = !streaming;
    }
  }

  async function disconnectViewer() {
    els.disconnectBtn.disabled = true;
    try {
      await api('/api/host/disconnect', { method: 'POST' });
      toast('Viewer disconnected');
      setTimeout(refresh, 350);
    } catch (err) {
      toast(err && err.unauthorized ? 'Host key rejected' : (err.message || 'No active viewer'));
      refresh();
    }
  }

  async function copyText(text, okMessage) {
    const value = String(text || '');
    if (!value) return;
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(value);
      } else {
        const area = document.createElement('textarea');
        area.value = value;
        area.setAttribute('readonly', '');
        area.style.position = 'fixed';
        area.style.opacity = '0';
        document.body.appendChild(area);
        area.select();
        document.execCommand('copy');
        area.remove();
      }
      toast(okMessage || 'Copied');
    } catch (_) {
      toast('Copy failed — select the text manually');
    }
  }

  els.copyUrl.addEventListener('click', () => {
    const url = state.last && state.last.secure_url ? state.last.secure_url : els.secureUrl.textContent;
    copyText(url, 'Viewer link copied');
  });
  els.copyPin.addEventListener('click', () => {
    const pin = state.last && state.last.pin ? state.last.pin : els.pinValue.textContent;
    copyText(pin, 'PIN copied');
  });
  els.pinValue.addEventListener('click', () => {
    const pin = state.last && state.last.pin ? state.last.pin : els.pinValue.textContent;
    copyText(pin, 'PIN copied');
  });
  els.inputToggle.addEventListener('click', toggleInput);
  els.disconnectBtn.addEventListener('click', disconnectViewer);

  window.addEventListener('resize', drawChart);
  if (window.ResizeObserver) {
    new ResizeObserver(drawChart).observe(els.fpsChart.parentElement);
  }
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden && state.key && els.lockLayer.hidden) refresh();
  });

  // ── Boot ────────────────────────────────────────────────────────────────

  async function boot() {
    state.key = readKeyFromLocation();
    if (!state.key) {
      showLock('Open the full Host UI link from the terminal, or paste the host key below.');
      return;
    }
    await unlockWith(state.key, true);
    if (!els.lockLayer.hidden) {
      // Don't leave a stale key in state after a failed auto-unlock.
      state.key = '';
      showLock('Open the full Host UI link from the terminal, or paste the host key below.');
    }
  }

  boot();
})();
