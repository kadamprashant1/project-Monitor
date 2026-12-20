//! HTTPS + WebSocket signaling, the glassmorphism host dashboard API, and
//! starter session orchestration.
//!
//! Implemented:
//! - serves the browser viewer and the host dashboard over HTTPS
//! - PIN gate over WSS (`hello`)
//! - host-dashboard API protected by a per-run host key
//! - host approval for input forwarding (off by default) and session disconnect
//! - QR SVG generated locally
//! - caps + mode_request handling (fixed 1280x720@30 response)
//! - one `webrtc-rs` peer per WebSocket, with H.264 video + `ptr`/`ctl`
//! - non-trickle SDP offer/answer, 1 Hz host stats over WSS
//!
//! NOT IMPLEMENTED: session tokens, one-time QR tokens, PIN rate limiting,
//! single-client admission, layout, reconnect, mode switching, TLS fallback.

use crate::input::InputInjector;
use crate::media::{EncodedFrame, MediaPipeline, MediaStats};
use crate::protocol::{
    Caps, Incoming, STARTER_BITRATE_KBPS, STARTER_FPS, STARTER_HEIGHT, STARTER_WIDTH, error,
    hello_ack, mode_applied,
};
use crate::webrtc_session::PeerSession;
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::{SinkExt, StreamExt};
use qrcode::QrCode;
use qrcode::render::svg;
use rtc::peer_connection::sdp::RTCSessionDescription;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INDEX_HTML: &str = include_str!("../client/index.html");
const CLIENT_JS: &str = include_str!("../client/client.js");
const CLIENT_CSS: &str = include_str!("../client/style.css");
const HOST_HTML: &str = include_str!("../client/host.html");
const HOST_JS: &str = include_str!("../client/host.js");
const HOST_CSS: &str = include_str!("../client/host.css");

/// Shared state for the singleton host dashboard. A second browser client may
/// still connect in this starter; the dashboard tracks the most recent session.
#[derive(Default)]
pub struct HostRuntimeState {
    pub session_id: Option<String>,
    pub client_id: Option<String>,
    pub state: String,
    pub connected_at: Option<Instant>,
    pub stats: Option<Arc<MediaStats>>,
    pub input: Option<Arc<Mutex<InputInjector>>>,
    pub input_enabled: bool,
    pub shutdown: Option<tokio::sync::watch::Sender<bool>>,
    pub out_tx: Option<tokio::sync::mpsc::Sender<Value>>,
}

#[derive(Clone)]
pub struct AppState {
    pub pin: String,
    pub lan_ip: IpAddr,
    pub port: u16,
    pub test_pattern: bool,
    pub host_key: String,
    pub runtime: Arc<Mutex<HostRuntimeState>>,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/client.js", get(client_js))
        .route("/style.css", get(client_css))
        .route("/ui", get(host_ui))
        .route("/host.js", get(host_js))
        .route("/host.css", get(host_css))
        .route("/healthz", get(|| async { "ok" }))
        .route("/ws", get(ws_handler))
        .route("/api/host/status", get(host_status))
        .route("/api/host/qr.svg", get(host_qr))
        .route("/api/host/input", post(host_input))
        .route("/api/host/disconnect", post(host_disconnect))
        .with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn host_ui() -> Html<&'static str> {
    Html(HOST_HTML)
}

fn static_asset(body: &'static str, content_type: &'static str) -> Response {
    (
        [(header::CONTENT_TYPE, HeaderValue::from_static(content_type))],
        body,
    )
        .into_response()
}

async fn client_js() -> Response {
    static_asset(CLIENT_JS, "application/javascript; charset=utf-8")
}

async fn client_css() -> Response {
    static_asset(CLIENT_CSS, "text/css; charset=utf-8")
}

async fn host_js() -> Response {
    static_asset(HOST_JS, "application/javascript; charset=utf-8")
}

async fn host_css() -> Response {
    static_asset(HOST_CSS, "text/css; charset=utf-8")
}

// ── Host dashboard API (protected by X-Host-Key) ────────────────────────────

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn host_authorized(state: &AppState, headers: &HeaderMap) -> bool {
    headers
        .get("x-host-key")
        .and_then(|value| value.to_str().ok())
        .map(|key| constant_time_eq(key.as_bytes(), state.host_key.as_bytes()))
        .unwrap_or(false)
}

fn unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "ok": false,
            "error": "unauthorized",
            "message": "Missing or invalid host key. Open the Host UI URL printed by the console."
        })),
    )
        .into_response()
}

fn host_status_json(state: &AppState) -> Value {
    let (session_id, client_id, phase, connected_s, media, input_enabled) = {
        let rt = state.runtime.lock().unwrap();
        (
            rt.session_id.clone(),
            rt.client_id.clone(),
            rt.state.clone(),
            rt.connected_at.map(|t| t.elapsed().as_secs_f64()),
            rt.stats.as_ref().map(|stats| stats.snapshot()),
            rt.input_enabled,
        )
    };
    let session = session_id.as_ref().map(|id| {
        json!({
            "id": id,
            "client_id": client_id,
            "state": if phase.is_empty() { "negotiating" } else { phase.as_str() },
            "connected_s": connected_s,
            "input_enabled": input_enabled,
            "media": media,
        })
    });
    json!({
        "ok": true,
        "version": env!("CARGO_PKG_VERSION"),
        "lan_ip": state.lan_ip.to_string(),
        "port": state.port,
        "secure_url": format!("https://{}:{}/", state.lan_ip, state.port),
        "pin": state.pin,
        "test_pattern": state.test_pattern,
        "input_enabled": input_enabled,
        "session": session,
    })
}

async fn host_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !host_authorized(&state, &headers) {
        return unauthorized();
    }
    Json(host_status_json(&state)).into_response()
}

async fn host_qr(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !host_authorized(&state, &headers) {
        return unauthorized();
    }
    let url = format!("https://{}:{}/", state.lan_ip, state.port);
    match QrCode::new(url.as_bytes()) {
        Ok(code) => {
            let svg = code
                .render::<svg::Color>()
                .min_dimensions(280, 280)
                .quiet_zone(true)
                .dark_color(svg::Color("#0b1020"))
                .light_color(svg::Color("#ffffff"))
                .build();
            (
                [
                    (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-store"),
                ],
                svg,
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "ok": false, "error": "qr_failed", "message": e.to_string() })),
        )
            .into_response(),
    }
}

async fn host_input(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if !host_authorized(&state, &headers) {
        return unauthorized();
    }
    let Some(enabled) = body.get("enabled").and_then(Value::as_bool) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "ok": false, "error": "bad_request", "message": "body.enabled must be boolean" })),
        )
            .into_response();
    };

    let (injector, out_tx) = {
        let rt = state.runtime.lock().unwrap();
        (rt.input.clone(), rt.out_tx.clone())
    };
    let (Some(injector), Some(out_tx)) = (injector, out_tx) else {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "ok": false, "error": "no_streaming_session", "message": "No connected viewer is streaming yet." })),
        )
            .into_response();
    };

    match injector.lock() {
        Ok(mut injector) => injector.set_enabled(enabled),
        Err(_) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "ok": false, "error": "input_lock_poisoned" })),
            )
                .into_response();
        }
    }
    let _ = out_tx
        .send(json!({
            "v": 1,
            "type": "input_mode",
            "body": { "enabled": enabled }
        }))
        .await;
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.input_enabled = enabled;
    }
    Json(host_status_json(&state)).into_response()
}

async fn host_disconnect(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if !host_authorized(&state, &headers) {
        return unauthorized();
    }
    let shutdown = {
        let mut rt = state.runtime.lock().unwrap();
        rt.shutdown.take()
    };
    let Some(shutdown) = shutdown else {
        return (
            StatusCode::CONFLICT,
            Json(json!({ "ok": false, "error": "no_session", "message": "There is no active viewer session." })),
        )
            .into_response();
    };
    let _ = shutdown.send(true);
    Json(json!({ "ok": true })).into_response()
}

// ── Viewer WebSocket + WebRTC session ───────────────────────────────────────

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| run_session(socket, state))
}

async fn send_json(socket: &mut WebSocket, value: Value) -> anyhow::Result<()> {
    socket
        .send(Message::Text(value.to_string().into()))
        .await
        .map_err(|e| anyhow::anyhow!("ws send: {e}"))
}

async fn recv_incoming(socket: &mut WebSocket) -> Option<Incoming> {
    loop {
        match socket.recv().await {
            Some(Ok(Message::Text(text))) => {
                match serde_json::from_str::<Incoming>(text.as_str()) {
                    Ok(msg) => return Some(msg),
                    Err(e) => tracing::debug!("ignoring malformed WS message: {e}"),
                }
            }
            Some(Ok(Message::Ping(_))) | Some(Ok(Message::Pong(_))) => continue,
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return None,
            _ => continue,
        }
    }
}

fn log_caps(caps: &Caps, client_id: &str) {
    tracing::info!(
        "caps client={client_id} screen={}x{} viewport={:.0}x{:.0} dpr={:.2} target={}x{} orient={} fps={} refresh={:?}",
        caps.screen.width,
        caps.screen.height,
        caps.viewport.css_width,
        caps.viewport.css_height,
        caps.viewport.dpr,
        caps.target.width,
        caps.target.height,
        caps.orientation,
        caps.requested_fps,
        caps.refresh_hz
    );
}

/// Clears the dashboard's session view when this session ends for any reason.
struct SessionRegistration {
    runtime: Arc<Mutex<HostRuntimeState>>,
    session_id: String,
}

impl Drop for SessionRegistration {
    fn drop(&mut self) {
        if let Ok(mut rt) = self.runtime.lock() {
            if rt.session_id.as_deref() == Some(self.session_id.as_str()) {
                *rt = HostRuntimeState::default();
            }
        }
    }
}

async fn run_session(mut socket: WebSocket, state: Arc<AppState>) {
    // ── 1. Authenticate with PIN ────────────────────────────────────────────
    let Some(hello) = recv_incoming(&mut socket).await else {
        return;
    };
    if hello.kind != "hello" {
        let _ = send_json(
            &mut socket,
            error("bad_hello", "first message must be hello"),
        )
        .await;
        return;
    }
    if hello.pin.as_deref() != Some(state.pin.as_str()) {
        tracing::warn!("rejected WebSocket client: invalid PIN (starter has no rate limiting)");
        let _ = send_json(&mut socket, error("auth_failed", "invalid PIN")).await;
        let _ = socket.send(Message::Close(None)).await;
        return;
    }

    let client_id = hello.client_id.unwrap_or_else(|| "unknown".to_string());
    let caps = hello.caps;
    let session_id = format!("s_{:08x}", rand::random::<u32>());
    tracing::info!("session {session_id} hello from client {client_id}");
    if let Some(caps) = &caps {
        log_caps(caps, &client_id);
    }

    // Input stays locked until the host dashboard toggles approval.
    let injector = Arc::new(Mutex::new(InputInjector::new()));
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
    {
        let mut rt = state.runtime.lock().unwrap();
        rt.session_id = Some(session_id.clone());
        rt.client_id = Some(client_id.clone());
        rt.state = "negotiating".to_string();
        rt.connected_at = None;
        rt.stats = None;
        rt.input = Some(Arc::clone(&injector));
        rt.input_enabled = false;
        rt.shutdown = Some(shutdown_tx);
        rt.out_tx = None;
    }
    let _registration = SessionRegistration {
        runtime: Arc::clone(&state.runtime),
        session_id: session_id.clone(),
    };

    let _ = send_json(&mut socket, hello_ack(&session_id)).await;
    let _ = send_json(
        &mut socket,
        mode_applied(caps.as_ref().map(|c| &c.target), caps.as_ref(), "initial"),
    )
    .await;

    // ── 2. Build WebRTC peer + offer ────────────────────────────────────────
    let mut peer = match PeerSession::new(state.lan_ip, Arc::clone(&injector)).await {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("PeerSession::new failed: {e:#}");
            let _ = send_json(&mut socket, error("webrtc_init_failed", &format!("{e:#}"))).await;
            return;
        }
    };

    let offer = match peer.create_offer().await {
        Ok(o) => o,
        Err(e) => {
            tracing::error!("create_offer failed: {e:#}");
            let _ = send_json(&mut socket, error("offer_failed", &format!("{e:#}"))).await;
            peer.close().await;
            return;
        }
    };
    tracing::info!("sending offer ({} bytes SDP)", offer.sdp.len());
    if send_json(
        &mut socket,
        json!({ "v": 1, "type": "offer", "sdp": offer }),
    )
    .await
    .is_err()
    {
        peer.close().await;
        return;
    }

    // ── 3. Wait for answer; tolerate mode_request while negotiating ─────────
    let answer_value = loop {
        let next = tokio::time::timeout(Duration::from_secs(20), recv_incoming(&mut socket)).await;
        match next {
            Ok(Some(msg)) if msg.kind == "answer" => break msg.sdp,
            Ok(Some(msg)) if msg.kind == "mode_request" => {
                let _ = send_json(
                    &mut socket,
                    mode_applied(
                        msg.target.as_ref(),
                        caps.as_ref(),
                        "mode_request_pre_answer",
                    ),
                )
                .await;
            }
            Ok(Some(_)) => continue,
            _ => {
                tracing::warn!("no answer received; closing session {session_id}");
                peer.close().await;
                return;
            }
        }
    };
    let Some(answer_value) = answer_value else {
        let _ = send_json(&mut socket, error("bad_answer", "answer missing sdp")).await;
        peer.close().await;
        return;
    };
    let answer: RTCSessionDescription = match serde_json::from_value(answer_value) {
        Ok(a) => a,
        Err(e) => {
            tracing::error!("answer parse failed: {e}");
            let _ = send_json(&mut socket, error("bad_answer", &format!("{e}"))).await;
            peer.close().await;
            return;
        }
    };
    if let Err(e) = peer.accept_answer(answer).await {
        tracing::error!("set_remote_description failed: {e:#}");
        let _ = send_json(&mut socket, error("answer_failed", &format!("{e:#}"))).await;
        peer.close().await;
        return;
    }

    if let Err(e) = peer.wait_connected().await {
        tracing::error!("connection failed: {e:#}");
        let _ = send_json(&mut socket, error("connect_failed", &format!("{e:#}"))).await;
        peer.close().await;
        return;
    }
    tracing::info!("session {session_id}: WebRTC connected");

    // ── 4. Start media thread + sample writer ───────────────────────────────
    let (frame_tx, frame_rx) = tokio::sync::mpsc::channel::<EncodedFrame>(2);
    let mut pipeline = match MediaPipeline::spawn(
        frame_tx,
        state.test_pattern,
        STARTER_WIDTH,
        STARTER_HEIGHT,
        STARTER_FPS,
        STARTER_BITRATE_KBPS,
    ) {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("media pipeline spawn failed: {e:#}");
            let _ = send_json(&mut socket, error("media_init_failed", &format!("{e:#}"))).await;
            peer.close().await;
            return;
        }
    };
    if let Err(e) = peer.start_sender(frame_rx).await {
        tracing::error!("start_sender failed: {e:#}");
        let _ = send_json(&mut socket, error("sender_failed", &format!("{e:#}"))).await;
        pipeline.stop();
        peer.close().await;
        return;
    }

    // ── 5. Split socket: outbound writer task + inbound control loop ────────
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (out_tx, mut out_rx) = tokio::sync::mpsc::channel::<Value>(64);

    let writer = tokio::spawn(async move {
        while let Some(value) = out_rx.recv().await {
            if ws_tx
                .send(Message::Text(value.to_string().into()))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    // Queue the locked state before exposing the session as streaming.
    let _ = out_tx
        .send(json!({
            "v": 1,
            "type": "input_mode",
            "body": { "enabled": false, "reason": "awaiting_host_approval" }
        }))
        .await;
    {
        let mut rt = state.runtime.lock().unwrap();
        if rt.session_id.as_deref() == Some(session_id.as_str()) {
            rt.state = "streaming".to_string();
            rt.connected_at = Some(Instant::now());
            rt.stats = Some(Arc::clone(&pipeline.stats));
            rt.out_tx = Some(out_tx.clone());
            rt.input_enabled = false;
        }
    }

    let stats_task = {
        let out_tx = out_tx.clone();
        let stats = Arc::clone(&pipeline.stats);
        let session_id = session_id.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.tick().await; // first immediate tick
            loop {
                interval.tick().await;
                let msg = json!({
                    "v": 1,
                    "type": "stats",
                    "body": {
                        "source": "host",
                        "session_id": session_id,
                        "state": "streaming",
                        "media": stats.snapshot(),
                        "not_implemented": ["webrtc rtcp stats", "rtt/jitter", "adaptive bitrate"]
                    }
                });
                if out_tx.send(msg).await.is_err() {
                    break;
                }
            }
        })
    };

    let mut last_log = Instant::now();
    loop {
        let incoming = tokio::select! {
            res = shutdown_rx.changed() => {
                if res.is_err() || *shutdown_rx.borrow() {
                    tracing::info!("session {session_id}: disconnected from host dashboard");
                    break;
                }
                continue;
            }
            next = ws_rx.next() => match next {
                Some(item) => item,
                None => break,
            },
        };
        match incoming {
            Ok(Message::Text(text)) => {
                match serde_json::from_str::<Incoming>(text.as_str()) {
                    Ok(msg) => match msg.kind.as_str() {
                        "mode_request" => {
                            // Starter cannot change display/encode size; always
                            // answer with the real fixed mode and clamped=true.
                            let _ = out_tx
                                .send(mode_applied(
                                    msg.target.as_ref(),
                                    caps.as_ref(),
                                    "starter_fixed_mode",
                                ))
                                .await;
                        }
                        "stats" => {
                            // Client stats are accepted but not aggregated in Stage 4.
                            tracing::debug!("client stats: {}", text.as_str());
                        }
                        "release_all" => {
                            if let Ok(mut inj) = injector.lock() {
                                inj.release_all();
                            }
                        }
                        _ => {}
                    },
                    Err(e) => tracing::debug!("unparsed WS text: {e}"),
                }
            }
            Ok(Message::Close(_)) | Err(_) => break,
            _ => {}
        }
        if last_log.elapsed() > Duration::from_secs(2) {
            let snap = pipeline.stats.snapshot();
            tracing::info!(
                "session {session_id}: frames={} keyframes={} kbps~{}",
                snap["frames_encoded"],
                snap["keyframes"],
                (snap["bytes_encoded"].as_u64().unwrap_or(0) * 8 / 2000)
            );
            last_log = Instant::now();
        }
    }

    tracing::info!("session {session_id}: closing");
    // Drop every sender clone before awaiting the writer task, otherwise its
    // outbound queue never closes and shutdown hangs.
    {
        let mut rt = state.runtime.lock().unwrap();
        if rt.session_id.as_deref() == Some(session_id.as_str()) {
            rt.out_tx = None;
            rt.shutdown = None;
        }
    }
    drop(out_tx);
    stats_task.abort();
    let _ = stats_task.await;
    let _ = writer.await;
    if let Ok(mut inj) = injector.lock() {
        inj.release_all();
    }
    pipeline.stop();
    peer.close().await;
}
