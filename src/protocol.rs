//! Minimal JSON control messages shared with `client/client.js`.
//!
//! Stage 4 keeps the schema small on purpose. The full v1 schema from Stage 2
//! (layout/signal/mode_pending/input_ack/cursor_shape/...) is not implemented.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub struct Size {
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Viewport {
    #[serde(default)]
    pub css_width: f32,
    #[serde(default)]
    pub css_height: f32,
    #[serde(default)]
    pub dpr: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SafeArea {
    #[serde(default)]
    pub top: f32,
    #[serde(default)]
    pub right: f32,
    #[serde(default)]
    pub bottom: f32,
    #[serde(default)]
    pub left: f32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Caps {
    #[serde(default)]
    pub screen: Size,
    #[serde(default)]
    pub viewport: Viewport,
    #[serde(default)]
    pub target: Size,
    #[serde(default)]
    pub safe_area: SafeArea,
    #[serde(default)]
    pub orientation: String,
    #[serde(default)]
    pub refresh_hz: Option<f32>,
    #[serde(default)]
    pub requested_fps: u32,
    #[serde(default)]
    pub codecs: Vec<Value>,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub features: Value,
}

/// Incoming client -> host WebSocket messages used by the starter.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Incoming {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub pin: Option<String>,
    #[serde(default)]
    pub client_id: Option<String>,
    #[serde(default)]
    pub caps: Option<Caps>,
    #[serde(default)]
    pub target: Option<Size>,
    #[serde(default)]
    pub requested_fps: Option<u32>,
    #[serde(default)]
    pub sdp: Option<Value>,
}

/// Actual starter encoder/display mode. Dynamic aspect matching and the VDD
/// are NOT IMPLEMENTED in Stage 4; every request is clamped to 1280x720@30.
pub const STARTER_WIDTH: u32 = 1280;
pub const STARTER_HEIGHT: u32 = 720;
pub const STARTER_FPS: u32 = 30;
pub const STARTER_BITRATE_KBPS: u32 = 2500;

pub fn hello_ack(session_id: &str) -> Value {
    json!({
        "v": 1,
        "type": "hello_ack",
        "body": {
            "session_id": session_id,
            "state": "negotiating",
            "starter": true,
            "limits": {
                "max_width": STARTER_WIDTH,
                "max_height": STARTER_HEIGHT,
                "max_fps": STARTER_FPS
            },
            "not_implemented": [
                "virtual display (VDD)",
                "dynamic mode matching",
                "hardware encoder",
                "TURN/STUN (LAN host candidates only)"
            ]
        }
    })
}

pub fn error(code: &str, message: &str) -> Value {
    json!({ "v": 1, "type": "error", "body": { "code": code, "message": message } })
}

/// `mode_applied` always reports the real fixed starter mode so the client can
/// see that its requested aspect was clamped.
pub fn mode_applied(requested: Option<&Size>, caps: Option<&Caps>, reason: &str) -> Value {
    let requested = requested
        .cloned()
        .or_else(|| caps.map(|c| c.target))
        .unwrap_or_default();
    json!({
        "v": 1,
        "type": "mode_applied",
        "body": {
            "requested": { "width": requested.width, "height": requested.height },
            "clamped": true,
            "aspect_exact": false,
            "reason": reason,
            "display": {
                "id": "starter-primary",
                "width": STARTER_WIDTH,
                "height": STARTER_HEIGHT,
                "refresh_hz": STARTER_FPS
            },
            "stream": {
                "width": STARTER_WIDTH,
                "height": STARTER_HEIGHT,
                "fps": STARTER_FPS,
                "codec": "h264",
                "profile": "baseline",
                "bitrate_kbps": STARTER_BITRATE_KBPS,
                "encoder": "openh264-software",
                "idr_queued": true
            },
            "source": "starter-fixed-mode",
            "changed": true
        }
    })
}
