# Project Monitor — Stage 4 starter code

A compilable, deliberately small **starter** for the LAN wireless extended-monitor host from Stage 1–3.

> **This is not a secure or production build.**
> It serves a self-signed HTTPS page on your LAN, accepts a 4-digit PIN with **no rate limiting**, auto-enables input, and streams your **primary screen** through a CPU software encoder. Do not expose it to untrusted networks. There is no virtual display, installer, Tauri shell, QR pairing, approval UI or layout UI yet.

## What actually works

- LAN IPv4 selection with virtual/loopback adapter filtering (`src/lan.rs`; `--bind` overrides).
- Self-signed ECDSA P-256 certificate with SANs for the LAN IP + localhost (`src/tls.rs`).
- HTTPS + WSS server (`axum` + `axum-server` + `rustls`), single-page browser client served from the binary, `POST`-less PIN gate over WSS (`hello`), and a `/healthz` endpoint.
- Resolution/capability handshake: browser reports screen, visual viewport × DPR target, safe-area insets, orientation, requested FPS, codec hints; browser receives `hello_ack`, `mode_applied` (fixed `1280x720@30`, `clamped:true`), and `input_mode`. `mode_request` on resize/orientation is handled by returning the same fixed mode.
- Primary-monitor capture with **DXGI Desktop Duplication** (`src/capture_win.rs`), behind the `CaptureSource` trait (`src/media.rs`). It copies BGRA frames to CPU for the software encoder. DXGI failure falls back to a clearly labelled moving test pattern; `--test-pattern` forces that fixture.
- Software H.264 encoding with Cisco **OpenH264** (`openh264` crate), fixed 1280×720@30, 2.5 Mbps, baseline profile/level 3.1, 2-second intra period.
- WebRTC host peer with **`webrtc-rs` 0.21.4**: one H.264 send track, two data channels (`ptr` unreliable/unordered, `ctl` reliable/ordered), non-trickle SDP offer/answer, LAN host candidates only (`iceServers: []`, UDP bound to the selected LAN IP).
- Browser client (single HTML + JS + CSS, no build step): connect form (Host/IP + PIN), certificate warning -> PIN -> WebRTC receive -> full-window/fullscreen `<video>`, FPS/latency HUD, mouse/touch/keyboard/wheel forwarding, `release_all` on blur/disconnect, mode request on resize/orientation.
- Starter Windows input injection (`src/input.rs`): `SendInput` absolute mouse over the Windows virtual desktop (incl. negative origins), buttons, wheel, limited US-layout `KeyboardEvent.code` -> virtual key mapping; release-all tracking.
- Host stats every second over WSS (`frames_encoded`, `keyframes`, `bytes_encoded`, last encode ms) and a two-second log line; browser uses `RTCPeerConnection.getStats()` for FPS, RTT, jitter, loss and decode time.
- Compiled Windows layout demo binary (`src/bin/layout_demo.rs`): enumerates monitors with current positions/sizes and can move a named display with `ChangeDisplaySettingsExW` (`CDS_UPDATEREGISTRY | CDS_NORESET`, then final apply), then reads the position back.
- Unit tests for adapter filtering, I420 layout/color, key mapping and absolute-coordinate clamping.

## NOT implemented (marked `TODO` / `NOT IMPLEMENTED` in code)

| Area | State in this starter | Planned milestone |
|---|---|---|
| Virtual Display Driver (VDD) install/restart/uninstall | **NOT IMPLEMENTED**; only primary capture | M4 |
| Capture only the virtual output by device path | **NOT IMPLEMENTED** | M4 |
| Dynamic display/encoder mode matching, aspect solver, VDD mode catalog | **NOT IMPLEMENTED**; fixed 1280×720@30, `clamped:true`. Fullscreen on a non-16:9 viewport is letterboxed (or covered for ≤2% mismatch) and a banner explains why | M3/M4 |
| GPU color conversion BGRA→NV12 and hardware MFT encoder | **NOT IMPLEMENTED**; CPU readback + OpenH264 | M2 |
| Zero raw-frame CPU readback | **NOT IMPLEMENTED** | M2 |
| Dirty-rect partial updates, pointer-only frame skipping, cached-frame IDR on PLI/FIR | **NOT IMPLEMENTED**; whole frames only, no RTCP feedback handling | M2 |
| Adaptive bitrate, 60↔30 fps fallback, same-aspect encode downscale | **NOT IMPLEMENTED** | M2/M3 |
| Tauri 2 host UI, QR code, dashboard, arrangement canvas | **NOT IMPLEMENTED**; host is a console binary that prints URL/PIN; browser page is the only UI | M5/M7 |
| Arrangement persistence, snapshot/restore, session journal, cleanup | **NOT IMPLEMENTED** | M5/M7 |
| QR one-time token, PIN rotation, rate limiting/lockout, session tokens, single-client admission, Origin check, input approval | **NOT IMPLEMENTED**; any number of clients can connect and input is auto-enabled after WebRTC connects | M7 (approval UI earlier) |
| Host cursor shape/position channel and client cursor overlay | **NOT IMPLEMENTED**; the streamed desktop may not show the remote cursor | M6 |
| Cursor-only DXGI frame handling / cursor bitmap extraction | **NOT IMPLEMENTED**; pointer-only frames are skipped | M6 |
| Native touch/pen injection, Unicode/IME text, scan-code layout correctness, client-selected layouts, acks, elevated helper | **NOT IMPLEMENTED**; pointer events from touch are sent as mouse button events; UIPI applies | M6 |
| HTTP multi-client server, reconnect, ICE restart, sleep/wake recovery | **NOT IMPLEMENTED**; reload/reconnect manually | M7 |
| macOS/Linux backends | **NOT IMPLEMENTED** | M8 |
| Installer, Authenticode, firewall rule, diagnostics, local-only telemetry | **NOT IMPLEMENTED**; logs go to stderr | M7 |

## Requirements

- Windows 10/11 x64.
- Rust stable (verified with **rustc 1.100.1**). On a normal machine use the default `x86_64-pc-windows-msvc` toolchain with **Visual Studio Build Tools** and the **Desktop development with C++** workload (provides `link.exe`, `cl.exe`, Windows SDK). The `openh264` crate is built from C/C++ source, so a C++ compiler is required.
- Optional: Node.js only for `node --check client/client.js`.
- No admin privileges, driver installation or AWS/cloud resources are needed for this starter.

> Build-environment note: the machine used to prepare this starter had no MSVC linker and Windows Defender quarantined the GNU `libc` build-script executable. Verification was done with the `stable-x86_64-pc-windows-gnu` toolchain, MinGW `gcc/g++`, and a **temporary, non-repo** libc build-script shim. No local crate patches or vendor directory are included in the repo. On a normal MSVC setup, plain `cargo build` is the expected path.

## Build and run

```powershell
# from the repository root (PowerShell)
cargo check
cargo test
cargo build --release

# terminal / host: auto-picks a private physical LAN IPv4; prints URL + PIN
.\target\release\project-monitor.exe --pin 1234

# or use a synthetic moving color pattern instead of screen capture
.\target\release\project-monitor.exe --test-pattern --pin 1234

# force a specific adapter / port
.\target\release\project-monitor.exe --bind 192.168.1.16 --port 7443 --pin 1234

# quick DXGI primary-capture probe (prints actual result, then exits)
.\target\release\project-monitor.exe --probe-capture

# enumerate displays only (safe; no changes)
cargo run --release --bin layout-demo
# move a display whose name contains "Virtual" — WARNING: changes your real layout
# and does NOT auto-restore in this starter. Note positions first.
cargo run --release --bin layout-demo -- --set "Virtual" --x -1080 --y 0
```

Expected host output:

```text
Project Monitor — Stage 4 starter (NOT PRODUCTION)
  URL : https://192.168.1.16:7443/
  PIN : 1234
  Media source: DXGI primary-monitor capture (falls back to test pattern if unavailable)
  Encoder: OpenH264 software, fixed 1280x720@30 (no GPU/hardware path)
  Browser: accept the self-signed certificate warning once, then enter PIN.
```

Open the printed URL on the **same machine or any device on the same LAN**. Accept the browser’s self-signed certificate warning, enter the PIN and press **Connect**. Click **Fullscreen** on the stage if desired. First frame typically appears within a few seconds after the WebRTC connection completes.

- Windows Defender Firewall may prompt for `project-monitor.exe`; allow **private networks** only. If you use the NSIS/Tauri installer later, add a scoped rule.
- The host binds HTTPS/WSS **and** WebRTC UDP to the selected LAN IPv4. If the adapter picker is wrong, pass `--bind`.
- Each run generates a new self-signed certificate, so the browser warning/cert exception repeats until certificate persistence (M7) is implemented.
- The client page is served from the host, so the Host/IP field is normally already correct. If you type another IP, the page redirects to `https://<that-ip>:7443/#pin=...`; the PIN stays in the URL fragment (not sent in HTTP), is consumed on load, then removed from the address bar. You still have to accept that host’s certificate warning.

## Try this first (manual checklist)

1. **Build**: `cargo check`, `cargo test`, `cargo build --release` succeed; `node --check client/client.js` succeeds.
2. **Test pattern**: run `--test-pattern --bind 127.0.0.1 --pin 1234` for a same-machine check. Open `https://127.0.0.1:7443/`, accept the warning, enter `1234`. Moving color pattern appears; HUD shows FPS ≈ 30, decode ms, RTT, mode `1280×720@30 (req …, clamped)`, input `ON (starter auto-approved)`.
   - Optional signaling-only smoke test (no WebRTC answer): with the host still running on `127.0.0.1`, run `node scripts/signaling-smoke.mjs https://127.0.0.1:7443 1234 0000`. It checks `/healthz`, wrong-PIN rejection, `hello_ack`, `mode_applied` and an `offer`.
3. **Wrong PIN**: enter `0000` (or any wrong PIN). The page shows `auth_failed: invalid PIN`; no second WebSocket session is created. (There is no lockout in the starter; reconnect attempt is unlimited.)
4. **Primary capture**: run `--pin 1234` without `--test-pattern`. `--probe-capture` should first confirm DXGI capture; normal run shows your primary desktop. Move a window and confirm video updates.
5. **Static desktop**: leave the desktop unchanged. No new video frames are encoded while there is no desktop present; the last frame stays on screen. Move the mouse only: the starter skips pointer-only frames (cursor channel not implemented), so the remote cursor is not visible in the video.
6. **Input**: click the video once, then move the mouse, click/drag, use the wheel, and type into Notepad. With one monitor this should control that monitor. On a multi-monitor host, primary-capture input is normalized over the **full virtual desktop**, so pointer positions can land outside the captured primary — this is a starter limitation fixed by VDD/virtual-output capture (M4/M6).
7. **Blur/release**: while holding a key, click another window/tab. The client sends `release_all`; no stuck keys/buttons remain after reconnect.
8. **Second device**: open the same URL on Android Chrome (or another LAN device). Accept the certificate warning and join with the PIN. Because starter allows multiple clients, open only one for meaningful FPS numbers.
9. **Resize / rotate**: enter fullscreen or rotate a phone. The browser sends a new `mode_request`; the HUD continues to show the fixed 1280×720 mode (`clamped:true`). The page letterboxes when the aspect is materially different and displays an explanatory banner. Dynamic matching is **NOT IMPLEMENTED**.
10. **Disconnect/reload**: press Disconnect, then Connect and enter the PIN again. Release-all is sent before channels close. Refresh also works.
11. **10-minute run**: watch host log (`frames=… keyframes=… kbps~…`) and browser HUD. There should be no crash; software encoder speed depends on the CPU. Compare `--test-pattern` vs real desktop to separate capture cost.
12. **DXGI edge cases**: lock the workstation (`Win+L`) or trigger UAC while streaming. The starter logs `capture error` and the media thread stops; video freezes. Reload/reconnect after unlock to recover. In-place duplication rebuild is **NOT IMPLEMENTED** (M2/M4).
13. **Layout demo**: `cargo run --release --bin layout-demo` lists displays and positions without changing anything. Only run `--set` on a test machine; note the printed original `(x,y)` so you can restore it with another `--set` call. The demo uses `ChangeDisplaySettingsExW`, not `SetDisplayConfig`/journal restore.
14. **Network hygiene**: with the client idle or streaming, confirm no outbound internet connections (e.g. Resource Monitor/TCPView) other than LAN/WSS and WebRTC UDP between host and client. `iceServers` is empty.

## Protocol used by the starter

The full v1 schema is in Stage 2. This starter implements a subset over WSS JSON:

`hello` (client → host; includes `pin`, `client_id`, `device`, `caps`) → `hello_ack` → `mode_applied` → `offer` (host → client, `sdp`) → `answer` (client → host, `sdp`) → `input_mode`; then 1 Hz `stats` from host, and `stats`/`mode_request` from client. Errors use `{ "v":1, "type":"error", "body":{"code","message"} }`. Input and cursor-less pointer/key messages use the two data channels and the same `input_event` bodies described in Stage 2 (`pointer_move`, `button`, `wheel`, `key`, `release_all`).

## Exact direct dependencies

From `Cargo.toml` (Cargo.lock records exact resolved versions):

| Crate | Requirement | Resolved in this build | Why |
|---|---|---|---|
| `anyhow` | `1.0.105` | 1.0.105 | Error context |
| `async-trait` | `0.1` | 0.1.92 | `webrtc-rs` event handler impl |
| `axum` | `0.8.9` (feature `ws`) | 0.8.9 | HTTPS router + WebSocket signaling |
| `axum-server` | `0.9.2` (feature `tls-rustls-ring`) | 0.9.2 | TLS server |
| `futures-util` | `0.3.34` | 0.3.34 | WebSocket split/sink/stream |
| `if-addrs` | `0.16.0` | 0.16.0 | Enumerate interface addresses |
| `openh264` | `0.9.10` | 0.9.10 | Software H.264 encoder (builds OpenH264 from source) |
| `rand` | `0.9.2` | 0.9.5 | PIN, SSRC, session id |
| `rcgen` | `0.14.12` | 0.14.12 | Self-signed certificate generation |
| `rtc` | `0.21.4` | 0.21.4 | WebRTC protocol types (`RTCDataChannelInit`, SDP, `Sample`) |
| `serde` | `1.0` (derive) | 1.0.230 | JSON structs |
| `serde_json` | `1.0` | 1.0.157 | Control messages |
| `tokio` | `1.54.2` (features `rt-multi-thread`, `macros`, `net`, `sync`, `time`, `signal`, `fs`) | 1.54.2 | Async runtime |
| `tracing` / `tracing-subscriber` | `0.1` / `0.3.24` (env-filter) | 0.1.45 / 0.3.24 | Logging |
| `webrtc` | `0.21.4` | 0.21.4 | WebRTC peer, H.264 static-sample track, data channels |
| `windows` (Windows only) | `0.58` | 0.58.0 | DXGI Desktop Duplication, `SendInput`, display enumeration/position, COM |

`windows` features enabled: `Win32_Foundation`, `Win32_Graphics_Direct3D`, `Win32_Graphics_Direct3D11`, `Win32_Graphics_Dxgi`, `Win32_Graphics_Dxgi_Common`, `Win32_Graphics_Gdi`, `Win32_System_Com`, `Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_WindowsAndMessaging`.

## Source map

| File | Role |
|---|---|
| `src/main.rs` | CLI, TLS startup, prints URL/PIN, `--probe-capture` |
| `src/lan.rs` | LAN adapter filter + selection (unit tested) |
| `src/tls.rs` | Runtime self-signed cert |
| `src/protocol.rs` | Starter JSON structs/builders; fixed mode constants |
| `src/signaling.rs` | Axum routes, PIN gate, session orchestration, WSS stats/control |
| `src/webrtc_session.rs` | `webrtc-rs` peer, H.264 track + payloader writer, data channels |
| `src/media.rs` | `CaptureSource` trait, test pattern, BGRA→I420, OpenH264 pipeline, media thread |
| `src/capture_win.rs` | DXGI Desktop Duplication primary-output capture (CPU readback) |
| `src/input.rs` | `SendInput` injection + key-code map (starter-limited) |
| `src/bin/layout_demo.rs` | Enumerate displays; two-step `ChangeDisplaySettingsExW` positioning with readback |
| `client/index.html`, `style.css`, `client.js` | Dependency-free browser client |

## Why some choices differ from the target architecture

- **CPU BGRA→I420 + OpenH264** instead of D3D11 video processor + Media Foundation MFT. This keeps Stage 4 compilable and debuggable without GPU driver surface/COM interop; M2 replaces it.
- **Fixed 1280×720@30** instead of dynamic aspect matching. Real matching needs the VDD mode catalog and `ChangeDisplaySettingsEx` (M3/M4). The client therefore uses `object-fit: contain` for arbitrary viewports and explains the clamping rather than pretending it matched.
- **No Tauri shell**. The host is a headless binary and the client page is the only interactive UI. Tauri + React canvas are M5/M7 work; Stage 4’s host requirements (LAN IP, HTTPS/WSS, PIN, caps, capture trait, encode, WebRTC track, stats) are met without pulling in the webview toolchain.
- **Synchronous, single media thread** with encoded frames crossing a bounded Tokio channel to a `webrtc-rs` sample writer. This mirrors the target thread boundary; the target adds a bounded admission policy that skips raw frames before encode.

## Security notes (read before testing on shared Wi-Fi)

- The page and PIN are sent over TLS, but the certificate is self-signed and regenerated every run; there is no certificate pinning or fingerprint comparison UI.
- The PIN is visible in the host console. There is no rate limit, lockout, PIN rotation, one-time QR token, session token, or Origin/CSRF check.
- WebRTC media/data are DTLS protected. WebRTC UDP is bound to the selected LAN IP, but WSS/HTTPS is also bound to that IP.
- Input is enabled automatically on connect. Input is injected with `SendInput`; UAC/secure desktop cannot be driven and elevated windows are protected by UIPI. Stop the host when not testing.
