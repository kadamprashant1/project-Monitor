//! HTTPS + WebSocket signaling and starter session orchestration.
//!
//! Implemented:
//! - serves the single-page browser client over HTTPS
//! - PIN gate over WSS (`hello`)
//! - caps + mode_request handling (fixed 1280x720@30 response)
//! - one `webrtc-rs` peer per WebSocket, with H.264 video + `ptr`/`ctl`
//! - non-trickle SDP offer/answer
//! - 1 Hz host stats over WSS
//!
//! NOT IMPLEMENTED: session tokens, QR one-time tokens, rate limiting/lockout,
//! single-client admission, layout, reconnect, mode switching, TLS fallback.

use crate::input::InputInjector;
use crate::media::{EncodedFrame, MediaPipeline};
use crate::protocol::{
    Caps, Incoming, STARTER_BITRATE_KBPS, STARTER_FPS, STARTER_HEIGHT, STARTER_WIDTH, error,
    hello_ack, mode_applied,
};
use crate::webrtc_session::PeerSession;
use axum::Router;
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderValue, header};
use axum::response::{Html, IntoResponse};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use rtc::peer_connection::sdp::RTCSessionDescription;
use serde_json::{Value, json};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const INDEX_HTML: &str = include_str!("../client/index.html");
const CLIENT_JS: &str = include_str!("../client/client.js");
const CLIENT_CSS: &str = include_str!("../client/style.css");

#[derive(Clone)]
pub struct AppState {
    pub pin: String,
    pub lan_ip: IpAddr,
    pub test_pattern: bool,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/client.js", get(client_js))
        .route("/style.css", get(client_css))
        .route("/healthz", get(|| async { "ok" }))
        .route("/ws", get(ws_handler))
        .with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn client_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/javascript; charset=utf-8"),
        )],
        CLIENT_JS,
    )
}

async fn client_css() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/css; charset=utf-8"),
        )],
        CLIENT_CSS,
    )
}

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
    let _ = send_json(&mut socket, hello_ack(&session_id)).await;
    let _ = send_json(
        &mut socket,
        mode_applied(caps.as_ref().map(|c| &c.target), caps.as_ref(), "initial"),
    )
    .await;

    // ── 2. Build WebRTC peer + offer ────────────────────────────────────────
    let injector = Arc::new(Mutex::new(InputInjector::new()));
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
    // Starter shortcut: auto-enable input. The design requires host approval.
    let _ = send_json(
        &mut socket,
        json!({
            "v": 1,
            "type": "input_mode",
            "body": { "enabled": true, "starter_auto_approve": true }
        }),
    )
    .await;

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

    let mut last_log = std::time::Instant::now();
    while let Some(incoming) = ws_rx.next().await {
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
            last_log = std::time::Instant::now();
        }
    }

    tracing::info!("session {session_id}: closing");
    drop(out_tx);
    stats_task.abort();
    let _ = writer.await;
    if let Ok(mut inj) = injector.lock() {
        inj.release_all();
    }
    pipeline.stop();
    peer.close().await;
}
