// Optional Stage 4 signaling smoke test (no WebRTC answer).
// Usage: node scripts/signaling-smoke.mjs [https://127.0.0.1:7443] [correctPin] [wrongPin]
//
// Requires Node 22+ for the global WebSocket. The self-signed certificate is
// accepted for this local test only (NODE_TLS_REJECT_UNAUTHORIZED=0).
import https from 'node:https';

process.env.NODE_TLS_REJECT_UNAUTHORIZED = '0';

const base = (process.argv[2] || 'https://127.0.0.1:7443').replace(/\/$/, '');
const goodPin = process.argv[3] || '1234';
const badPin = process.argv[4] || '0000';
const wsUrl = base.replace(/^https:/, 'wss:') + '/ws';

function get(path) {
  return new Promise((resolve, reject) => {
    https.get(base + path, { rejectUnauthorized: false }, (res) => {
      let data = '';
      res.on('data', (c) => (data += c));
      res.on('end', () => resolve({ status: res.statusCode, data }));
    }).on('error', reject);
  });
}

function wsSession(pin) {
  return new Promise((resolve) => {
    const ws = new WebSocket(wsUrl);
    const seen = [];
    let done = false;
    const finish = (result) => {
      if (done) return;
      done = true;
      try { ws.close(); } catch (_) {}
      resolve(result);
    };
    const timer = setTimeout(() => finish({ seen, timeout: true }), 5000);
    ws.onopen = () => {
      ws.send(JSON.stringify({
        v: 1, type: 'hello', pin, client_id: 'smoke-test',
        caps: { target: { width: 1280, height: 720 }, orientation: 'landscape-primary', requested_fps: 30 },
      }));
    };
    ws.onmessage = (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch (_) { return; }
      seen.push(msg.type);
      if (msg.type === 'error') {
        clearTimeout(timer);
        finish({ seen, error: msg.body });
      }
      if (msg.type === 'offer') {
        clearTimeout(timer);
        // Do not answer: leaving the offer pending is fine for this smoke test.
        finish({ seen, offerBytes: msg.sdp && msg.sdp.sdp ? msg.sdp.sdp.length : 0 });
      }
    };
    ws.onerror = () => { clearTimeout(timer); finish({ seen, wsError: true }); };
    ws.onclose = () => finish({ seen, closed: true });
  });
}

const health = await get('/healthz');
console.log('GET /healthz ->', health.status, JSON.stringify(health.data));
if (health.status !== 200) process.exit(1);

const bad = await wsSession(badPin);
console.log('wrong PIN ->', JSON.stringify(bad));
if (!bad.seen.includes('error')) { console.error('FAIL: wrong PIN was not rejected'); process.exit(1); }

const good = await wsSession(goodPin);
console.log('correct PIN ->', JSON.stringify({ ...good, offerBytes: good.offerBytes }));
if (!good.seen.includes('hello_ack') || !good.seen.includes('mode_applied') || !good.seen.includes('offer')) {
  console.error('FAIL: expected hello_ack, mode_applied and offer');
  process.exit(1);
}
console.log('PASS: health, PIN rejection, hello_ack, mode_applied, offer');
process.exit(0);
