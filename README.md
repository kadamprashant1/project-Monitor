# Project Monitor

A lightweight Windows LAN wireless extended-monitor host written in Rust, with a **glassmorphism desktop app** for the Host Console and an embedded glassmorphism browser **Viewer** for the device you use as the second screen.

> **Development starter — not for production or untrusted networks.**
> Project Monitor serves HTTPS/WSS with a per-run self-signed certificate, accepts a 4-digit PIN with **no rate limiting**, and streams your **primary monitor** using a CPU software H.264 encoder. Remote input forwarding is **locked by default** until you approve it in the Host Console. The desktop host is an Electron window around the local console (not a native Win32/Tauri UI); there is no virtual display driver, installer, code signing, or one-time QR pairing yet.

---

## Quick Start

### Desktop app (recommended on Windows)

A packaged desktop build lives at:

```text
desktop\release\Project Monitor-win32-x64\Project Monitor.exe
```

Launch it from PowerShell:

```powershell
& ".\desktop\release\Project Monitor-win32-x64\Project Monitor.exe"
```

The frameless glass window launches the bundled Rust host with a random PIN, accepts the local self-signed certificate only for that host origin, and opens the Host Console inside the app. Closing the window stops the host. The Viewer is still a browser page for the phone/tablet/second device.

Run the desktop shell from source (needs Node.js and a built `dist\` folder):

```powershell
cd desktop
npm install
npm start
```

Repackage the desktop app after rebuilding the Rust host:

```powershell
cd desktop
npm run package
```

`desktop\release\` and `desktop\node_modules\` are local build outputs and are git-ignored.

### Browser host UIs (no desktop shell)

Both web UIs are embedded directly inside the Rust binary — there is **no separate frontend dev server or `npm` build step** for the Rust host.

### Option A — Run the packaged binary (fastest)

If a locally built `dist/` folder exists (containing `project-monitor.exe` and its runtime DLLs):

```powershell
.\dist\project-monitor.exe --pin 1234
```

### Option B — Build and run from source

`Cargo.toml` defines two binaries (`project-monitor` and `layout-demo`) with no `default-run`, so pass `--bin project-monitor` to `cargo run`:

```powershell
# Using default MSVC toolchain (Visual Studio Build Tools installed)
cargo run --release --bin project-monitor -- --pin 1234

# Or using the GNU toolchain (MSYS2 GCC, no Visual Studio required)
rustup default stable-x86_64-pc-windows-gnu
cargo run --release --bin project-monitor -- --pin 1234
```

*(Add `--test-pattern` to preview with a synthetic moving color pattern instead of capturing your screen.)*

### Open the UIs

Startup prints something like this:

```text
Project Monitor — Stage 4 starter (NOT PRODUCTION)
  Viewer URL : https://192.168.1.16:7443/
  Host UI    : https://192.168.1.16:7443/ui#key=0123456789abcdef0123456789abcdef
  PIN        : 1234
  Media source: DXGI primary-monitor capture (falls back to test pattern if unavailable)
  Encoder: OpenH264 software, fixed 1280x720@30 (no GPU/hardware path)
  Input forwarding is locked until approved in the Host UI.
  Browser: accept the self-signed certificate warning once.
  Stop with Ctrl-C.
```

1. **Host Console** — Copy the full `Host UI` URL (including `#key=...`) into a browser on your PC.
2. **Viewer** — Open the `Viewer URL` (or scan the QR code in the Host Console) on the phone, tablet, or second device you want to use as a display.
3. **Certificate warning** — Proceed past the browser's self-signed TLS warning once per run.
4. **Connect** — Enter the 4-digit PIN in the Viewer and click **Connect**.
5. **Input (optional)** — Input starts locked (`LOCKED (approve in Host UI)`). Toggle **Input approval** on in the Host Console to allow remote mouse, wheel, touch-as-mouse, and keyboard input.
6. **Stop** — Press `Ctrl+C` in the terminal.

> Keep the `Host UI` URL private — `#key=<host_key>` changes on every run and unlocks the Host Console APIs. The fragment is moved into `sessionStorage` and stripped from the address bar on load. If you visit `/ui` without `#key=`, paste the 32-character key into the Unlock prompt.

---

## UI Surfaces

| Surface | URL | Description |
|---|---|---|
| **Desktop Host Console** | `desktop\release\Project Monitor-win32-x64\Project Monitor.exe` | Frameless Electron window that starts the Rust host and embeds the Host Console with injected glass window controls (minimize / maximize / close), custom title-bar dragging, and app icon. Also runs in dev with `npm start` in `desktop\`. |
| **Viewer** | `https://<lan-ip>:7443/` | Glassmorphism connect screen, full-bleed `<video>` stage, fullscreen toggle, floating HUD (FPS, decode ms, RTT, mode, input status), mouse/touch/wheel/keyboard forwarding (only when approved). |
| **Host Console** | `https://<lan-ip>:7443/ui#key=<host_key>` | Glassmorphism dashboard with live connection state, viewer link, PIN, locally generated QR SVG, live encoded-FPS sparkline, session stats, **Input approval** toggle, and **Disconnect** button. |

- The QR code encodes the **Viewer URL only** (no PIN and no host key).
- If you edit files in `client/`, rebuild the Rust binary so `include_str!` picks up the changes.

---

## CLI Options

| Option | Default | Description |
|---|---|---|
| `--bind <IPv4>` | Auto-selected | Bind HTTPS/WSS and WebRTC UDP to a specific LAN IPv4 address. |
| `--port <u16>` | `7443` | HTTPS/WSS port. |
| `--pin <4 digits>` | Random | Set a specific 4-digit viewer PIN (printed at startup). |
| `--test-pattern` | Off | Stream a moving synthetic gradient instead of capturing the primary monitor. |
| `--probe-capture` | Off | Probe DXGI primary-monitor capture for up to 2 seconds, print results, and exit. |
| `--help`, `-h` | — | Print CLI usage and exit. |

### Display Layout Demo Binary

```powershell
# Safe: lists connected displays and coordinates without changing anything
cargo run --release --bin layout-demo

# WARNING: modifies your real display layout and does NOT auto-restore.
# Note the original (x, y) first so you can move it back.
cargo run --release --bin layout-demo -- --set "Virtual" --x -1080 --y 0
```

---

## Requirements

- **OS:** Windows 10/11 x64
- **Rust:** Stable (verified with `rustc 1.100.1`; `edition = "2024"`, MSRV `1.85`)
- **C/C++ Toolchain** (required because `openh264` builds C/C++ source) — choose **one**:
  - **MSVC (default):** `x86_64-pc-windows-msvc` with **Visual Studio Build Tools** and the **Desktop development with C++** workload (`link.exe`, `cl.exe`, Windows SDK).
  - **GNU (no Visual Studio required):** `x86_64-pc-windows-gnu` with **MSYS2** (`C:\msys64\ucrt64\bin` on `PATH` providing `gcc.exe` / `x86_64-w64-mingw32-gcc.exe` and `ar.exe`).
- **Optional:** Node.js 22+ for syntax checks and `scripts/signaling-smoke.mjs`.
- No admin rights, driver installs, or cloud accounts are required for this starter.

---

## What Works vs. What Is Not Implemented

### Implemented

- Automatic physical private LAN IPv4 selection with loopback/virtual adapter filtering (`src/lan.rs`; `--bind` overrides).
- Per-run self-signed ECDSA P-256 certificate with SANs for the LAN IP and localhost (`src/tls.rs`).
- HTTPS + WSS server (`axum` + `axum-server` + `rustls`), `/healthz`, PIN-gated `hello` over WSS, and capability/`mode_request` handshake (currently replies with fixed `1280x720@30`, `clamped: true`).
- Primary-monitor capture via **DXGI Desktop Duplication** (`src/capture_win.rs`) behind the `CaptureSource` trait, with CPU BGRA→I420 conversion and automatic fallback to a moving test pattern (`--test-pattern` forces it).
- Software H.264 encoding via **OpenH264** (`1280x720@30`, 2.5 Mbps, baseline profile/level 3.1, 2 s intra period).
- **WebRTC (`webrtc-rs` 0.21.4)** host peer: single H.264 send track, `ptr` (unreliable/unordered) and `ctl` (reliable/ordered) data channels, non-trickle SDP offer/answer, LAN host candidates only (`iceServers: []`).
- Host Console APIs protected by `X-Host-Key` (per-run key): live status, locally generated QR SVG (`qrcode`), input approval toggle (off by default per session), and disconnect.
- Windows `SendInput` injection (`src/input.rs`) over the virtual desktop (including negative origins), wheel, limited US-layout key mapping, and `release_all` tracking on blur/lock/disconnect.
- 1 Hz host stats over WSS + 2-second log lines; Viewer `RTCPeerConnection.getStats()` HUD (FPS, RTT, jitter, loss, decode ms).
- `layout-demo` utility for enumerating displays and testing two-step `ChangeDisplaySettingsExW` positioning.
- Unit tests for adapter filtering, I420 conversion, key mapping, and absolute-coordinate clamping.

### Not Implemented Yet

| Area | Current State |
|---|---|
| Virtual Display Driver (VDD) | Not implemented; captures the primary monitor only. |
| Dynamic resolution / aspect solver | Fixed `1280x720@30` (`clamped: true`); non-16:9 viewports letterbox. |
| GPU conversion & hardware encoder | CPU readback + OpenH264 software encoding only. |
| Dirty rects, cursor overlay, PLI/FIR | Whole frames only; pointer-only frames skipped; no RTCP feedback handling. |
| Adaptive bitrate / frame rate | Fixed bitrate and 30 fps. |
| Native Rust/Tauri first-party UI, system tray, arrangement canvas | Host Console is HTML/CSS embedded in an Electron desktop shell (`desktop/`) and can still be opened at `/ui`; no system tray or arrangement canvas. |
| Hardened pairing & session security | No PIN rate limiting/lockout, one-time QR token, cert pinning, session token, single-client admission, or Origin/CSRF check on `/ws`. |
| Reconnect / sleep-wake / DXGI rebuild | Manual reload/reconnect after `Win+L`, UAC, or disconnect. |
| Native touch/pen, Unicode/IME, layouts | Touch events map to mouse buttons; US-layout `KeyboardEvent.code` only; UIPI applies. |
| macOS/Linux backends & installer | Windows only; logs go to stderr. |

---

## Architecture & API

```text
Primary Desktop (DXGI) / Test Pattern
        │  BGRA frames (CPU readback)
        ▼
  BGRA → I420 + OpenH264 (1280×720@30, CPU)
        │  H.264 encoded samples (bounded channel)
        ▼
  WebRTC Peer (webrtc-rs 0.21.4, LAN UDP, DTLS)
    ├── H.264 video track  ───────────────────► Viewer (<video>)
    └── DataChannels: ptr / ctl ◄────────────── Input events (when approved)

HTTPS + WSS Server (axum + rustls, per-run self-signed cert)
    ├── /          Viewer UI (embedded)
    ├── /ui        Host Console UI (embedded, #key=<host_key>)
    ├── /ws        JSON signaling (hello → hello_ack → mode_applied → offer/answer → stats)
    ├── /healthz   Health check ("ok")
    └── /api/host/* Host Console API (requires X-Host-Key header)
```

### Signaling Flow (`/ws`)

`hello` (client → host with `pin`, `client_id`, `device`, `caps`) → `hello_ack` → `mode_applied` → `offer` (host → client) → `answer` (client → host) → `input_mode` (`enabled: false` by default). Host sends 1 Hz `stats`; client may send `stats` and `mode_request`. Errors use `{ "v": 1, "type": "error", "body": { "code", "message" } }`. Input messages use `input_event` bodies (`pointer_move`, `button`, `wheel`, `key`, `release_all`).

### Host Console API

All `/api/host/*` routes require the `X-Host-Key: <host_key>` header:

| Route | Purpose |
|---|---|
| `GET /api/host/status` | Host metadata, viewer URL, PIN, tracked session state, uptime, input state, and media snapshot. |
| `GET /api/host/qr.svg` | Locally generated QR SVG encoding the viewer URL. |
| `POST /api/host/input` | Body `{ "enabled": bool }` — approve or lock input forwarding (releases pressed keys/buttons when locking). |
| `POST /api/host/disconnect` | Close and clean up the active session. |

---

## Development & Verification

```powershell
# Syntax checks (mirrors CI)
node --check client/client.js
node --check scripts/signaling-smoke.mjs

# Format, type-check, test, build
cargo fmt --all -- --check
cargo check --all-targets --locked
cargo test --locked
cargo build --bins --locked
```

### Optional Signaling Smoke Test (Node 22+)

With the host running on `127.0.0.1` (`--bind 127.0.0.1 --pin 1234 --test-pattern`):

```powershell
node scripts/signaling-smoke.mjs https://127.0.0.1:7443 1234 0000
```

This verifies `/healthz`, wrong-PIN rejection, `hello_ack`, `mode_applied`, and receipt of an SDP `offer` (no WebRTC answer).

### Quick Manual Checklist

1. Run with `--test-pattern --pin 1234` and open the printed **Host UI** URL — verify "Waiting for viewer", PIN, and QR.
2. Open the **Viewer URL** in another tab/device, accept the TLS warning, and enter `1234` — verify moving pattern, FPS/RTT HUD, and `LOCKED (approve in Host UI)`.
3. Test wrong PIN (`0000`) — expect `auth_failed: invalid PIN`.
4. Toggle **Input approval** on in the Host Console, interact, then toggle off or blur the tab — verify input works while approved and no keys/buttons stay stuck.
5. Run without `--test-pattern` (try `--probe-capture` first) to test real primary-screen capture.
6. Press **Disconnect** in the Host Console — verify the viewer returns to the connect screen.
7. Confirm `GET /api/host/status` without `X-Host-Key` returns HTTP `401`.

---

## Troubleshooting

- **`error: linker 'link.exe' not found`** — Your active Rust toolchain is `stable-x86_64-pc-windows-msvc` without Visual Studio Build Tools. Either install **Build Tools for Visual Studio** (*Desktop development with C++*) or switch to your installed GNU toolchain:
  ```powershell
  rustup default stable-x86_64-pc-windows-gnu
  ```
- **`error: 'cargo run' could not determine which binary to run`** — Pass `--bin project-monitor` (or `--bin layout-demo`).
- **Missing `x86_64-w64-mingw32-ar` (MSYS2/GNU)** — If a local `.cargo/config.toml` specifies `ar = "x86_64-w64-mingw32-ar"` and MSYS2 only provides `ar.exe`, change that line to `ar = "ar"` (or `ar = "x86_64-w64-mingw32-gcc-ar"`).
- **`os error 225` ("virus or potentially unwanted software")** — Common Windows Defender false positive on freshly compiled Rust build scripts (especially GNU/MinGW, e.g., `quinn-udp`). Check **Windows Security → Virus & threat protection → Protection history**, add a folder exclusion for your `target` directory (or move it out of OneDrive with `$env:CARGO_TARGET_DIR = "C:\dev\pm-target"` and exclude that), then run `cargo clean -p quinn-udp` and rebuild. MSVC builds generally hit fewer false positives.
- **Cannot connect from phone/tablet** — Allow `project-monitor.exe` through Windows Defender Firewall on **Private networks** only, verify both devices are on the same LAN, and pass `--bind <correct-lan-ip>` if the wrong adapter was chosen.
- **Self-signed certificate warning repeats** — Expected; a new certificate is generated every launch.
- **Pointer lands on the wrong monitor (multi-monitor hosts)** — Primary-capture input is mapped across the full virtual desktop (known starter limitation).
- **Stream freezes after `Win+L` or UAC** — DXGI duplication stops on secure-desktop transitions; reload/reconnect after unlocking.

---

## Project Structure

```text
.
├── .github/workflows/ci.yml      # Windows CI: node --check, rustfmt, check, test, build
├── Cargo.toml / Cargo.lock       # Crate manifest (binaries: project-monitor, layout-demo)
├── client/
│   ├── index.html                # Embedded Viewer page
│   ├── style.css                 # Viewer glassmorphism styles
│   ├── client.js                 # Viewer WebRTC/signaling/input logic (no deps)
│   ├── host.html                 # Embedded Host Console page
│   ├── host.css                  # Host Console glassmorphism styles
│   └── host.js                   # Host Console dashboard, chart, host-key gate
├── scripts/
│   └── signaling-smoke.mjs       # Optional Node 22+ signaling smoke test
└── src/
    ├── main.rs                   # CLI, TLS startup, host-key gen, --probe-capture
    ├── lan.rs                    # LAN IPv4 selection & adapter filtering
    ├── tls.rs                    # Runtime self-signed ECDSA P-256 certificate
    ├── protocol.rs               # Starter JSON message structs & fixed mode constants
    ├── signaling.rs              # Axum routes, PIN gate, Host Console API, session wiring
    ├── webrtc_session.rs         # webrtc-rs peer, H.264 track, ptr/ctl data channels
    ├── media.rs                  # CaptureSource trait, test pattern, BGRA→I420, OpenH264
    ├── capture_win.rs            # DXGI Desktop Duplication capture (CPU readback)
    ├── input.rs                  # SendInput injection + approval gate + release-all
    └── bin/layout_demo.rs        # Display enumeration & ChangeDisplaySettingsExW demo
```

---

## Key Dependencies

| Crate | Purpose |
|---|---|
| `axum` (`ws`), `axum-server` (`tls-rustls-ring`), `tokio` | HTTPS/WSS server, async runtime, routing |
| `webrtc`, `rtc`, `async-trait` | WebRTC peer, H.264 track, data channels |
| `openh264` | Software H.264 encoder (compiled from C/C++ source) |
| `windows` (0.58) | DXGI Desktop Duplication, `SendInput`, display APIs, COM |
| `rcgen`, `rand`, `qrcode` | Self-signed TLS cert, PIN/host key/IDs, local QR SVG |
| `serde`, `serde_json`, `if-addrs`, `anyhow`, `tracing` | Serialization, LAN interface discovery, errors, logging |

---

## Security Notes

- Every run generates a fresh self-signed certificate; there is no certificate pinning or fingerprint verification UI.
- The 4-digit PIN has no rate limiting, lockout, or rotation, and `/ws` has no Origin/CSRF check or single-client admission limit.
- All `/api/host/*` routes require the per-run `X-Host-Key` printed in the terminal (`#key=...`). Do not share the Host UI URL.
- WebRTC media and data channels are DTLS-encrypted over UDP bound to the selected LAN IP.
- Remote input is **off by default** on every session and must be approved in the Host Console; UAC/secure desktops cannot be controlled (UIPI applies). Stop the host when not testing.

---

## License

MIT — see [LICENSE](LICENSE).
