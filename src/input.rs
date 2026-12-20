//! Starter input injection for Windows.
//!
//! Implemented: absolute mouse move (virtual-desktop coordinates), mouse
//! buttons, wheel, and a limited US-layout `KeyboardEvent.code` -> virtual-key
//! map through `SendInput`.
//!
//! NOT IMPLEMENTED: native touch/pen injection, Unicode/IME text,
//! client-selected keyboard layouts, elevated-window helper (UIPI applies),
//! per-event acks, rate limiting, and host input-approval UI. Stage 4
//! auto-enables input once WebRTC is connected; do not expose this build on an
//! untrusted network.

use anyhow::Result;
use serde_json::Value;
use std::collections::HashSet;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput,
    VIRTUAL_KEY,
};

#[derive(Default)]
pub struct InputInjector {
    enabled: bool,
    keys_down: HashSet<String>,
    buttons_down: HashSet<String>,
}

impl InputInjector {
    /// Input is locked until the host UI explicitly approves the session.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled && !enabled {
            self.release_all();
        }
        self.enabled = enabled;
    }

    /// Handle one `{"type":"input_event","body":{...}}` DataChannel message.
    /// Returns `true` if it was recognized as an input event.
    pub fn handle_message(&mut self, text: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let Ok(value) = serde_json::from_str::<Value>(text) else {
            return false;
        };
        if value.get("type").and_then(Value::as_str) != Some("input_event") {
            return false;
        }
        let Some(body) = value.get("body") else {
            return false;
        };
        let kind = body.get("kind").and_then(Value::as_str).unwrap_or("");
        match kind {
            "pointer_move" => {
                let (u, v) = uv(body);
                if let Err(e) = mouse_move(u, v) {
                    tracing::debug!("pointer_move failed: {e:#}");
                }
            }
            "button" => {
                let action = body.get("action").and_then(Value::as_str).unwrap_or("");
                let button = body.get("button").and_then(Value::as_str).unwrap_or("left");
                let (u, v) = uv(body);
                if let Err(e) = mouse_button(button, action == "down", u, v) {
                    tracing::debug!("button failed: {e:#}");
                }
                if action == "down" {
                    self.buttons_down.insert(button.to_string());
                } else {
                    self.buttons_down.remove(button);
                }
            }
            "wheel" => {
                let dy = body.get("dy").and_then(Value::as_f64).unwrap_or(0.0);
                let notches = (dy / 100.0).round() as i32;
                if notches != 0 {
                    if let Err(e) = mouse_wheel(notches) {
                        tracing::debug!("wheel failed: {e:#}");
                    }
                }
            }
            "key" => {
                let action = body.get("action").and_then(Value::as_str).unwrap_or("");
                let code = body.get("code").and_then(Value::as_str).unwrap_or("");
                if action == "down" {
                    self.keys_down.insert(code.to_string());
                } else {
                    self.keys_down.remove(code);
                }
                if let Err(e) = key_event(code, action == "down") {
                    tracing::debug!("key {code} failed: {e:#}");
                }
            }
            "release_all" => self.release_all(),
            _ => return false,
        }
        true
    }

    /// Safety valve: release everything this session may have left down.
    pub fn release_all(&mut self) {
        let keys: Vec<String> = self.keys_down.drain().collect();
        for code in keys {
            let _ = key_event(&code, false);
        }
        let buttons: Vec<String> = self.buttons_down.drain().collect();
        for button in buttons {
            let _ = mouse_button(&button, false, 0.0, 0.0);
        }
    }
}

impl Drop for InputInjector {
    fn drop(&mut self) {
        self.release_all();
    }
}

fn uv(body: &Value) -> (f32, f32) {
    let u = body.get("u").and_then(Value::as_f64).unwrap_or(0.5) as f32;
    let v = body.get("v").and_then(Value::as_f64).unwrap_or(0.5) as f32;
    (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
}

/// Convert normalized stream coordinates to the 0..65535 absolute mouse space
/// over the Windows virtual desktop. This is the mapping required for displays
/// with negative origins (left of / above the primary).
pub fn absolute_mouse_coords(u: f32, v: f32) -> (i32, i32) {
    // With MOUSEEVENTF_VIRTUALDESK, 0..65535 is normalized over the full
    // virtual desktop, including displays left of / above the primary.
    let nx = (u.clamp(0.0, 1.0) * 65535.0).round() as i32;
    let ny = (v.clamp(0.0, 1.0) * 65535.0).round() as i32;
    (nx, ny)
}

fn send(input: INPUT) -> Result<()> {
    let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
    anyhow::ensure!(
        sent == 1,
        "SendInput injected {sent} events (UIPI or invalid desktop?)"
    );
    Ok(())
}

fn mouse_input(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn mouse_move(u: f32, v: f32) -> Result<()> {
    let (dx, dy) = absolute_mouse_coords(u, v);
    send(mouse_input(
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
        dx,
        dy,
        0,
    ))
}

fn mouse_button(button: &str, down: bool, u: f32, v: f32) -> Result<()> {
    // Move first so the button applies at the event's reported position.
    // (u,v) == (0,0) is used by release_all as "do not move".
    if (u, v) != (0.0, 0.0) {
        let (dx, dy) = absolute_mouse_coords(u, v);
        let _ = send(mouse_input(
            MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            dx,
            dy,
            0,
        ));
    }
    let flag = match (button, down) {
        ("right", true) => MOUSEEVENTF_RIGHTDOWN,
        ("right", false) => MOUSEEVENTF_RIGHTUP,
        ("middle", true) => MOUSEEVENTF_MIDDLEDOWN,
        ("middle", false) => MOUSEEVENTF_MIDDLEUP,
        (_, true) => MOUSEEVENTF_LEFTDOWN,
        (_, false) => MOUSEEVENTF_LEFTUP,
    };
    send(mouse_input(flag, 0, 0, 0))
}

fn mouse_wheel(notches: i32) -> Result<()> {
    send(mouse_input(MOUSEEVENTF_WHEEL, 0, 0, (notches * 120) as u32))
}

fn key_input(vk: u16, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn key_event(code: &str, down: bool) -> Result<()> {
    let Some(vk) = vk_for_code(code) else {
        anyhow::bail!("unmapped key code {code}");
    };
    send(key_input(vk, !down))
}

/// Limited US-layout mapping from DOM `KeyboardEvent.code` to a Windows
/// virtual-key code. TODO: send scan codes + extended flags for layout-correct
/// input; this map is intentionally small and explicit for the starter.
pub fn vk_for_code(code: &str) -> Option<u16> {
    let vk = match code {
        "KeyA" => 0x41,
        "KeyB" => 0x42,
        "KeyC" => 0x43,
        "KeyD" => 0x44,
        "KeyE" => 0x45,
        "KeyF" => 0x46,
        "KeyG" => 0x47,
        "KeyH" => 0x48,
        "KeyI" => 0x49,
        "KeyJ" => 0x4A,
        "KeyK" => 0x4B,
        "KeyL" => 0x4C,
        "KeyM" => 0x4D,
        "KeyN" => 0x4E,
        "KeyO" => 0x4F,
        "KeyP" => 0x50,
        "KeyQ" => 0x51,
        "KeyR" => 0x52,
        "KeyS" => 0x53,
        "KeyT" => 0x54,
        "KeyU" => 0x55,
        "KeyV" => 0x56,
        "KeyW" => 0x57,
        "KeyX" => 0x58,
        "KeyY" => 0x59,
        "KeyZ" => 0x5A,
        "Digit0" => 0x30,
        "Digit1" => 0x31,
        "Digit2" => 0x32,
        "Digit3" => 0x33,
        "Digit4" => 0x34,
        "Digit5" => 0x35,
        "Digit6" => 0x36,
        "Digit7" => 0x37,
        "Digit8" => 0x38,
        "Digit9" => 0x39,
        "Enter" => 0x0D,
        "Escape" => 0x1B,
        "Backspace" => 0x08,
        "Tab" => 0x09,
        "Space" => 0x20,
        "Minus" => 0xBD,
        "Equal" => 0xBB,
        "BracketLeft" => 0xDB,
        "BracketRight" => 0xDD,
        "Backslash" => 0xDC,
        "Semicolon" => 0xBA,
        "Quote" => 0xDE,
        "Backquote" => 0xC0,
        "Comma" => 0xBC,
        "Period" => 0xBE,
        "Slash" => 0xBF,
        "ArrowLeft" => 0x25,
        "ArrowUp" => 0x26,
        "ArrowRight" => 0x27,
        "ArrowDown" => 0x28,
        "Delete" => 0x2E,
        "Home" => 0x24,
        "End" => 0x23,
        "PageUp" => 0x21,
        "PageDown" => 0x22,
        "ShiftLeft" | "ShiftRight" => 0x10,
        "ControlLeft" | "ControlRight" => 0x11,
        "AltLeft" | "AltRight" => 0x12,
        "MetaLeft" | "MetaRight" => 0x5B,
        "CapsLock" => 0x14,
        _ => return None,
    };
    Some(vk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_common_codes() {
        assert_eq!(vk_for_code("KeyA"), Some(0x41));
        assert_eq!(vk_for_code("Digit7"), Some(0x37));
        assert_eq!(vk_for_code("Nope"), None);
    }

    #[test]
    fn absolute_coords_are_clamped() {
        let (x, y) = absolute_mouse_coords(-1.0, 2.0);
        assert_eq!((x, y), (0, 65535));
    }
}
