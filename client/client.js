/* Project Monitor — Stage 4 starter browser client.
 *
 * Implemented: connect form (Host/IP + PIN), caps/mode_request, WebRTC receive,
 * fullscreen, mouse/touch/keyboard/wheel forwarding over two DataChannels,
 * latency/FPS overlay.
 *
 * NOT IMPLEMENTED: QR pairing, dynamic stream resizing, host cursor
 * shape/position overlay, native touch/pen injection, IME/text commit,
 * reconnect, Keyboard Lock.
 *
 * Host approval for input forwarding IS implemented: the host dashboard
 * toggles input_mode, and this page only forwards input while it is enabled.
 *
 * This file is intentionally dependency-free and served by the Rust host.
 */
(() => {
  'use strict';

  const STREAM_DEFAULT_ASPECT = 16 / 9;

  const el = (id) => document.getElementById(id);
  const connectPanel = el('connect');
  const stage = el('stage');
  const video = el('video');
  const hostInput = el('host');
  const pinInput = el('pin');
  const connectBtn = el('connectBtn');
  const connectMsg = el('connectMsg');
  const servedBy = el('servedBy');
  const banner = el('banner');

  const hud = {
    session: el('hudSession'), conn: el('hudConn'), fps: el('hudFps'),
    rtt: el('hudRtt'), jitter: el('hudJitter'), loss: el('hudLoss'),
    decode: el('hudDecode'), mode: el('hudMode'), input: el('hudInput'),
    host: el('hudHost'),
  };

  let ws = null;
  let pc = null;
  let ptrCh = null;
  let ctlCh = null;
  let inputEnabled = false;
  let sessionId = null;
  let manualClose = false;
  let streamAspect = STREAM_DEFAULT_ASPECT;
  let streamModeText = '—';

  let seqPtr = 0;
  let seqCtl = 0;
  let pendingPointer = null;
  let pointerRaf = 0;
  let modeTimer = 0;
  let statsTimer = 0;
  let dragging = false;

  // Host stats delta tracking.
  let lastHostBytes = null;
  let lastHostT = 0;

  // Browser WebRTC stats delta tracking.
  let prevDecode = null; // { t, frames, totalDecodeTime }

  const clamp01 = (v) => Math.max(0, Math.min(1, v));
  const round4 = (v) => Math.round(v * 10000) / 10000;
  const setText = (node, text) => { if (node) node.textContent = text; };
  const fmt = (n, digits = 0) => (Number.isFinite(n) ? n.toFixed(digits) : '—');

  function setConnectMessage(text) { connectMsg.textContent = text || ''; }
  function setBanner(text) {
    if (!text) { banner.hidden = true; banner.textContent = ''; return; }
    banner.hidden = false;
    banner.textContent = text;
  }

  function getClientId() {
    try {
      let id = localStorage.getItem('pm_client_id');
      if (!id) {
        id = (crypto && crypto.randomUUID)
          ? 'c_' + crypto.randomUUID().replaceAll('-', '')
          : 'c_' + Math.random().toString(16).slice(2) + Date.now().toString(16);
        localStorage.setItem('pm_client_id', id);
      }
      return id;
    } catch (_) {
      return 'c_ephemeral_' + Math.random().toString(16).slice(2);
    }
  }

  function measureSafeArea() {
    const cs = getComputedStyle(el('safe-probe'));
    return {
      top: parseFloat(cs.paddingTop) || 0,
      right: parseFloat(cs.paddingRight) || 0,
      bottom: parseFloat(cs.paddingBottom) || 0,
      left: parseFloat(cs.paddingLeft) || 0,
    };
  }

  function collectCaps() {
    const dpr = window.devicePixelRatio || 1;
    const vv = window.visualViewport;
    const cssW = vv ? vv.width : window.innerWidth;
    const cssH = vv ? vv.height : window.innerHeight;
    const targetW = Math.max(2, Math.round(cssW * dpr));
    const targetH = Math.max(2, Math.round(cssH * dpr));

    let codecs = [];
    try {
      const caps = RTCRtpReceiver.getCapabilities ? RTCRtpReceiver.getCapabilities('video') : null;
      codecs = (caps && caps.codecs ? caps.codecs : [])
        .map((c) => c.mimeType)
        .filter((m) => /H264|AV1|VP8|VP9/i.test(m))
        .filter((m, i, a) => a.indexOf(m) === i)
        .map((mime) => ({ mime, profiles: [] }));
    } catch (_) { /* leave empty */ }

    return {
      screen: {
        width: Math.max(2, Math.round((screen.width || cssW) * dpr)),
        height: Math.max(2, Math.round((screen.height || cssH) * dpr)),
      },
      viewport: { css_width: cssW, css_height: cssH, dpr },
      target: { width: targetW, height: targetH },
      safe_area: measureSafeArea(),
      orientation: (screen.orientation && screen.orientation.type)
        || (window.innerHeight >= window.innerWidth ? 'portrait-primary' : 'landscape-primary'),
      // Standard browsers do not expose a reliable physical refresh rate.
      refresh_hz: null,
      requested_fps: 30,
      codecs,
      input: { pointer: true, touch: 'ontouchstart' in window, pen: false, keyboard: true },
      features: {
        fullscreen: !!document.documentElement.requestFullscreen,
        keyboard_lock: !!(navigator.keyboard && navigator.keyboard.lock),
      },
    };
  }

  // ── Video fitting and coordinate mapping ─────────────────────────────────

  function updateVideoFit() {
    if (stage.hidden) return;
    const rect = stage.getBoundingClientRect();
    if (!rect.width || !rect.height) return;
    const viewAspect = rect.width / rect.height;
    const aspect = streamAspect || STREAM_DEFAULT_ASPECT;
    const diff = Math.abs(aspect - viewAspect) / viewAspect;
    // exact: matching aspect (even-pixel clamp is invisible); cover: tiny
    // mismatch only; contain: never stretch a materially different aspect.
    stage.classList.toggle('exact', diff <= 0.002);
    stage.classList.toggle('cover', diff > 0.002 && diff <= 0.02);
    if (diff > 0.02 && !stage.hidden) {
      setBanner('Starter uses a fixed 1280×720@30 stream. Dynamic mode matching / virtual display are NOT implemented, so this viewport is letterboxed.');
    } else {
      setBanner('');
    }
  }

  /** Visible video content rectangle in client coordinates. */
  function videoContentRect() {
    const r = video.getBoundingClientRect();
    if (!r.width || !r.height) return null;
    const va = (video.videoWidth && video.videoHeight)
      ? video.videoWidth / video.videoHeight
      : streamAspect;
    const stageRect = stage.getBoundingClientRect();

    if (stage.classList.contains('exact')) {
      return { left: r.left, top: r.top, width: r.width, height: r.height };
    }
    if (stage.classList.contains('cover')) {
      const ra = stageRect.width / stageRect.height;
      if (va > ra) {
        const w = stageRect.height * va;
        return { left: stageRect.left + (stageRect.width - w) / 2, top: stageRect.top, width: w, height: stageRect.height };
      }
      const h = stageRect.width / va;
      return { left: stageRect.left, top: stageRect.top + (stageRect.height - h) / 2, width: stageRect.width, height: h };
    }
    // contain
    const ra = stageRect.width / stageRect.height;
    if (va > ra) {
      const h = stageRect.width / va;
      return { left: stageRect.left, top: stageRect.top + (stageRect.height - h) / 2, width: stageRect.width, height: h };
    }
    const w = stageRect.height * va;
    return { left: stageRect.left + (stageRect.width - w) / 2, top: stageRect.top, width: w, height: stageRect.height };
  }

  function pointerUV(ev) {
    const rect = videoContentRect();
    if (!rect) return null;
    const u = (ev.clientX - rect.left) / rect.width;
    const v = (ev.clientY - rect.top) / rect.height;
    if (u < 0 || u > 1 || v < 0 || v > 1) return null;
    return { u: clamp01(u), v: clamp01(v) };
  }

  // ── Connection and signaling ──────────────────────────────────────────────

  function connect() {
    const host = hostInput.value.trim();
    const pin = pinInput.value.trim();
    if (!host) { setConnectMessage('Enter the host IP or hostname.'); return; }
    if (!/^\d{4}$/.test(pin)) { setConnectMessage('PIN must be 4 digits.'); return; }

    // If the user typed a different host, navigate there and carry the PIN in
    // the URL fragment (not sent in HTTP requests), then auto-connect once.
    if (host !== location.hostname) {
      const port = location.port || '7443';
      location.href = `https://${host}:${port}/#pin=${encodeURIComponent(pin)}&auto=1`;
      return;
    }

    setConnectMessage('Opening secure WebSocket…');
    connectBtn.disabled = true;
    manualClose = false;

    const socket = new WebSocket(`wss://${location.host}/ws`);
    ws = socket;

    socket.onopen = () => {
      socket.send(JSON.stringify({
        v: 1, type: 'hello', pin, client_id: getClientId(),
        device: navigator.userAgent, caps: collectCaps(),
      }));
    };

    socket.onmessage = (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch (_) { return; }
      handleServerMessage(msg).catch((err) => {
        console.error('message handling failed', err);
        setConnectMessage('Protocol error: ' + err.message);
      });
    };

    socket.onerror = () => {
      setConnectMessage('WebSocket error. Is the host still running?');
    };

    socket.onclose = () => {
      if (manualClose) return;
      connectBtn.disabled = false;
      if (!stage.hidden) {
        showConnect('Disconnected from host.');
      } else {
        setConnectMessage('Connection closed. Check the PIN and that the host is running.');
      }
    };
  }

  async function handleServerMessage(msg) {
    switch (msg.type) {
      case 'hello_ack': {
        sessionId = msg.body && msg.body.session_id ? msg.body.session_id : '—';
        setText(hud.session, sessionId);
        setConnectMessage('Authenticated. Negotiating WebRTC…');
        break;
      }
      case 'mode_applied': {
        applyMode(msg.body || {});
        break;
      }
      case 'offer': {
        await handleOffer(msg.sdp);
        break;
      }
      case 'input_mode': {
        setInputEnabled(!!(msg.body && msg.body.enabled));
        break;
      }
      case 'stats': {
        if (msg.body && msg.body.source === 'host') updateHostStats(msg.body);
        break;
      }
      case 'error': {
        const text = msg.body ? `${msg.body.code}: ${msg.body.message}` : 'error';
        setConnectMessage(text);
        if (connectPanel.hidden) setBanner(text);
        break;
      }
      default:
        console.debug('unhandled server message', msg.type);
    }
  }

  function applyMode(body) {
    const stream = body.stream || {};
    const display = body.display || {};
    const req = body.requested || {};
    if (stream.width && stream.height) {
      streamAspect = stream.width / stream.height;
    }
    streamModeText = `${stream.width || '?'}×${stream.height || '?'}@${stream.fps || '?'} `
      + `(req ${req.width || '?'}×${req.height || '?'}${body.clamped ? ', clamped' : ''})`;
    setText(hud.mode, streamModeText);
    setText(hud.conn, body.source ? `mode: ${body.source}` : hud.conn.textContent);
    updateVideoFit();
  }

  async function waitIceGathering(peer, timeoutMs) {
    if (peer.iceGatheringState === 'complete') return;
    await new Promise((resolve) => {
      let done = false;
      const finish = () => {
        if (done) return;
        done = true;
        peer.removeEventListener('icegatheringstatechange', onChange);
        clearTimeout(timer);
        resolve();
      };
      const onChange = () => { if (peer.iceGatheringState === 'complete') finish(); };
      const timer = setTimeout(finish, timeoutMs);
      peer.addEventListener('icegatheringstatechange', onChange);
    });
  }

  async function handleOffer(sdp) {
    cleanupPeer();
    setText(hud.conn, 'connecting');
    const peer = new RTCPeerConnection({ iceServers: [] });
    pc = peer;

    peer.onconnectionstatechange = () => {
      setText(hud.conn, peer.connectionState);
      if (peer.connectionState === 'failed' || peer.connectionState === 'closed') {
        setBanner('WebRTC connection ' + peer.connectionState + '. Reload or reconnect.');
      }
    };
    peer.oniceconnectionstatechange = () => {
      console.debug('ICE', peer.iceConnectionState);
    };
    peer.ontrack = (ev) => {
      const stream = ev.streams && ev.streams[0] ? ev.streams[0] : new MediaStream([ev.track]);
      video.srcObject = stream;
      showStage();
      video.play().catch((err) => setBanner('Autoplay blocked: ' + err.message));
      startFrameCounter();
    };
    peer.ondatachannel = (ev) => {
      const ch = ev.channel;
      if (ch.label === 'ptr') {
        ptrCh = ch;
        ch.onopen = () => console.debug('ptr channel open');
        ch.onclose = () => console.debug('ptr channel closed');
      } else if (ch.label === 'ctl') {
        ctlCh = ch;
        ch.onopen = () => console.debug('ctl channel open');
        ch.onclose = () => console.debug('ctl channel closed');
      }
    };

    await peer.setRemoteDescription(sdp);
    const answer = await peer.createAnswer();
    await peer.setLocalDescription(answer);
    await waitIceGathering(peer, 2500);

    if (ws && ws.readyState === WebSocket.OPEN) {
      const desc = peer.localDescription;
      ws.send(JSON.stringify({
        v: 1, type: 'answer',
        sdp: { type: desc.type, sdp: desc.sdp },
      }));
      setConnectMessage('Answer sent. Waiting for media…');
    }
  }

  function showStage() {
    connectPanel.hidden = true;
    stage.hidden = false;
    connectBtn.disabled = false;
    setConnectMessage('');
    updateVideoFit();
    startStatsLoop();
  }

  function showConnect(message) {
    stopStatsLoop();
    cleanupPeer();
    stage.hidden = true;
    connectPanel.hidden = false;
    connectBtn.disabled = false;
    setConnectMessage(message || '');
    setText(hud.input, 'off');
    inputEnabled = false;
    setBanner('');
  }

  function cleanupPeer() {
    if (ptrCh) { try { ptrCh.close(); } catch (_) {} ptrCh = null; }
    if (ctlCh) { try { ctlCh.close(); } catch (_) {} ctlCh = null; }
    if (pc) { try { pc.close(); } catch (_) {} pc = null; }
    if (video.srcObject) {
      try { video.srcObject.getTracks().forEach((t) => t.stop()); } catch (_) {}
      video.srcObject = null;
    }
    prevDecode = null;
    lastHostBytes = null;
  }

  function disconnect() {
    manualClose = true;
    releaseAll('disconnect');
    cleanupPeer();
    if (ws) {
      try { ws.close(); } catch (_) {}
      ws = null;
    }
    showConnect('Disconnected.');
    manualClose = false;
  }

  // ── Input forwarding ──────────────────────────────────────────────────────

  function setInputEnabled(enabled) {
    const wasEnabled = inputEnabled;
    inputEnabled = enabled;
    setText(hud.input, enabled ? 'ON (approved by host)' : 'LOCKED (approve in Host UI)');
    if (wasEnabled && !enabled) releaseAll('host_disabled');
  }

  function sendChannel(ch, obj) {
    if (!ch || ch.readyState !== 'open') return false;
    try { ch.send(JSON.stringify(obj)); return true; } catch (_) { return false; }
  }

  function sendCtl(body) {
    seqCtl += 1;
    return sendChannel(ctlCh, { v: 1, type: 'input_event', seq: seqCtl, ts: Date.now(), body });
  }

  function flushPointer() {
    pointerRaf = 0;
    if (!pendingPointer || !inputEnabled) { pendingPointer = null; return; }
    const { u, v } = pendingPointer;
    pendingPointer = null;
    seqPtr += 1;
    sendChannel(ptrCh, {
      v: 1, type: 'input_event', seq: seqPtr, ts: Date.now(),
      body: { kind: 'pointer_move', u: round4(u), v: round4(v) },
    });
  }

  function queuePointer(ev) {
    if (!inputEnabled) return;
    const uv = pointerUV(ev);
    if (!uv) return;
    pendingPointer = uv;
    if (!pointerRaf) pointerRaf = requestAnimationFrame(flushPointer);
  }

  function mouseButtonName(button) {
    if (button === 2) return 'right';
    if (button === 1) return 'middle';
    return 'left';
  }

  function releaseAll(reason) {
    if (inputEnabled) sendCtl({ kind: 'release_all', reason: reason || 'client' });
    pendingPointer = null;
    dragging = false;
  }

  // ── Stage event wiring ────────────────────────────────────────────────────

  function isToolbarTarget(ev) {
    return !!(ev.target && ev.target.closest && ev.target.closest('#toolbar'));
  }

  stage.addEventListener('pointermove', (ev) => {
    if (stage.hidden || isToolbarTarget(ev) || ev.pointerType === 'touch' && !dragging) return;
    queuePointer(ev);
  }, { passive: true });

  stage.addEventListener('pointerdown', (ev) => {
    if (stage.hidden || isToolbarTarget(ev) || !inputEnabled) return;
    const uv = pointerUV(ev);
    if (!uv) return;
    ev.preventDefault();
    dragging = true;
    try { stage.setPointerCapture(ev.pointerId); } catch (_) {}
    queuePointer(ev);
    sendCtl({
      kind: 'button', action: 'down', button: mouseButtonName(ev.button),
      u: round4(uv.u), v: round4(uv.v),
    });
  });

  function endPointer(ev) {
    if (!dragging) return;
    dragging = false;
    if (isToolbarTarget(ev)) return;
    const uv = pointerUV(ev) || { u: 0.5, v: 0.5 };
    sendCtl({
      kind: 'button', action: 'up', button: mouseButtonName(ev.button),
      u: round4(uv.u), v: round4(uv.v),
    });
    try { stage.releasePointerCapture(ev.pointerId); } catch (_) {}
  }
  stage.addEventListener('pointerup', endPointer);
  stage.addEventListener('pointercancel', endPointer);
  stage.addEventListener('contextmenu', (ev) => { if (!isToolbarTarget(ev)) ev.preventDefault(); });

  stage.addEventListener('wheel', (ev) => {
    if (stage.hidden || isToolbarTarget(ev) || !inputEnabled) return;
    ev.preventDefault();
    const uv = pointerUV(ev);
    if (!uv) return;
    sendCtl({ kind: 'wheel', dx: ev.deltaX, dy: ev.deltaY, u: round4(uv.u), v: round4(uv.v) });
  }, { passive: false });

  window.addEventListener('keydown', (ev) => {
    if (stage.hidden || !inputEnabled) return;
    const t = ev.target;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return;
    // Do not trap normal browser function keys.
    if (ev.key === 'F5' || ev.key === 'F11' || ev.key === 'F12') return;
    // Let browser handle Escape (exits fullscreen); still forward to host.
    if (ev.key !== 'Escape') ev.preventDefault();
    sendCtl({
      kind: 'key', action: 'down', code: ev.code, key: ev.key,
      repeat: ev.repeat, mods: modifierList(ev),
    });
  }, { capture: true });

  window.addEventListener('keyup', (ev) => {
    if (stage.hidden || !inputEnabled) return;
    const t = ev.target;
    if (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)) return;
    sendCtl({
      kind: 'key', action: 'up', code: ev.code, key: ev.key,
      repeat: false, mods: modifierList(ev),
    });
  }, { capture: true });

  function modifierList(ev) {
    const mods = [];
    if (ev.shiftKey) mods.push('shift');
    if (ev.ctrlKey) mods.push('ctrl');
    if (ev.altKey) mods.push('alt');
    if (ev.metaKey) mods.push('meta');
    return mods;
  }

  window.addEventListener('blur', () => releaseAll('window_blur'));
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) releaseAll('visibility_hidden');
  });
  window.addEventListener('pagehide', () => releaseAll('pagehide'));

  window.addEventListener('resize', () => {
    updateVideoFit();
    scheduleModeRequest();
  });
  window.addEventListener('orientationchange', () => {
    setTimeout(() => { updateVideoFit(); scheduleModeRequest(); }, 250);
  });
  if (window.visualViewport) {
    window.visualViewport.addEventListener('resize', () => {
      updateVideoFit();
      scheduleModeRequest();
    });
  }
  if (window.ResizeObserver) {
    new ResizeObserver(() => updateVideoFit()).observe(stage);
  }

  function scheduleModeRequest() {
    if (!ws || ws.readyState !== WebSocket.OPEN) return;
    clearTimeout(modeTimer);
    modeTimer = setTimeout(() => {
      const caps = collectCaps();
      ws.send(JSON.stringify({
        v: 1, type: 'mode_request', target: caps.target,
        orientation: caps.orientation, requested_fps: 30,
      }));
    }, 300);
  }

  el('fsBtn').addEventListener('click', async (ev) => {
    ev.stopPropagation();
    try {
      if (!document.fullscreenElement) {
        await stage.requestFullscreen();
      } else {
        await document.exitFullscreen();
      }
    } catch (err) {
      setBanner('Fullscreen unavailable: ' + err.message);
    }
  });
  document.addEventListener('fullscreenchange', () => {
    setText(el('fsBtn'), document.fullscreenElement ? 'Exit fullscreen' : 'Fullscreen');
    setTimeout(() => { updateVideoFit(); scheduleModeRequest(); }, 50);
  });

  el('disconnectBtn').addEventListener('click', (ev) => {
    ev.stopPropagation();
    disconnect();
  });

  connectBtn.addEventListener('click', connect);
  pinInput.addEventListener('keydown', (ev) => { if (ev.key === 'Enter') connect(); });
  hostInput.addEventListener('keydown', (ev) => { if (ev.key === 'Enter') connect(); });

  // ── Stats / HUD ───────────────────────────────────────────────────────────

  function startFrameCounter() {
    if (!('requestVideoFrameCallback' in video)) return;
    let frames = 0;
    let t0 = performance.now();
    const onFrame = (now) => {
      frames += 1;
      const dt = now - t0;
      if (dt >= 1000) {
        setText(hud.fps, fmt((frames * 1000) / dt, 1));
        frames = 0;
        t0 = now;
      }
      video.requestVideoFrameCallback(onFrame);
    };
    video.requestVideoFrameCallback(onFrame);
  }

  function startStatsLoop() {
    if (statsTimer) return;
    statsTimer = window.setInterval(pollStats, 1000);
    pollStats();
  }
  function stopStatsLoop() {
    if (statsTimer) { clearInterval(statsTimer); statsTimer = 0; }
  }

  async function pollStats() {
    if (!pc || pc.connectionState === 'closed') return;
    let inbound = null;
    let pair = null;
    let report;
    try { report = await pc.getStats(); } catch (_) { return; }
    report.forEach((r) => {
      if (r.type === 'inbound-rtp' && (r.kind === 'video' || r.mediaType === 'video')) inbound = r;
      if (r.type === 'candidate-pair' && (r.nominated || r.selected) && r.state === 'succeeded') pair = r;
    });

    let rttMs = null;
    if (pair && Number.isFinite(pair.currentRoundTripTime)) rttMs = pair.currentRoundTripTime * 1000;
    setText(hud.rtt, rttMs === null ? '—' : `${fmt(rttMs, 1)} ms`);

    if (!inbound) return;
    if (Number.isFinite(inbound.framesPerSecond)) setText(hud.fps, fmt(inbound.framesPerSecond, 1));
    samplesJitter(inbound);
    samplesLoss(inbound);
    sampleDecode(inbound);

    if (ws && ws.readyState === WebSocket.OPEN) {
      ws.send(JSON.stringify({
        v: 1, type: 'stats',
        body: {
          source: 'client', session_id: sessionId,
          recv: {
            fps: inbound.framesPerSecond || null,
            jitter_buffer_ms: Number.isFinite(inbound.jitterBufferDelay)
              ? inbound.jitterBufferDelay * 1000 : null,
            frames_dropped: inbound.framesDropped || 0,
            packets_lost: inbound.packetsLost || 0,
            bytes_received: inbound.bytesReceived || 0,
          },
          transport: { rtt_ms: rttMs },
        },
      }));
    }
  }

  function samplesJitter(inbound) {
    if (Number.isFinite(inbound.jitter)) setText(hud.jitter, `${fmt(inbound.jitter * 1000, 1)} ms`);
  }
  function samplesLoss(inbound) {
    const lost = inbound.packetsLost;
    const recv = inbound.packetsReceived;
    if (Number.isFinite(lost) && Number.isFinite(recv) && lost + recv > 0) {
      setText(hud.loss, `${fmt((lost / (lost + recv)) * 100, 2)}%`);
    } else if (Number.isFinite(lost)) {
      setText(hud.loss, `${lost} pkts`);
    }
  }
  function sampleDecode(inbound) {
    const frames = inbound.framesDecoded;
    const total = inbound.totalDecodeTime;
    if (!Number.isFinite(frames) || !Number.isFinite(total)) return;
    const now = performance.now();
    if (prevDecode && now - prevDecode.t >= 300) {
      const df = frames - prevDecode.frames;
      const dt = total - prevDecode.totalDecodeTime;
      if (df > 0) setText(hud.decode, `${fmt((dt / df) * 1000, 1)} ms`);
    }
    prevDecode = { t: now, frames, totalDecodeTime: total };
  }

  function updateHostStats(body) {
    const media = body.media || {};
    const frames = media.frames_encoded || 0;
    const bytes = media.bytes_encoded || 0;
    const now = performance.now();
    let kbps = null;
    if (lastHostBytes !== null && now > lastHostT) {
      kbps = ((bytes - lastHostBytes) * 8) / (now - lastHostT); // bits per ms = kbps
    }
    lastHostBytes = bytes;
    lastHostT = now;
    setText(hud.host, `${frames} frames${kbps === null ? '' : `, ${fmt(kbps, 0)} kbps`}`);
  }

  // ── Boot ──────────────────────────────────────────────────────────────────

  function boot() {
    servedBy.textContent = location.host;
    hostInput.value = location.hostname;

    const hash = new URLSearchParams(location.hash.slice(1));
    const pinFromHash = hash.get('pin');
    const auto = hash.get('auto');
    if (pinFromHash) {
      pinInput.value = pinFromHash.slice(0, 4);
      // Keep the PIN out of the address bar/history once consumed.
      history.replaceState(null, '', location.pathname + location.search);
      if (auto === '1' && /^\d{4}$/.test(pinInput.value)) {
        setTimeout(connect, 50);
      }
    }
  }

  boot();
})();
