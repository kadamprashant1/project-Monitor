//! Media pipeline for the Stage 4 starter: capture -> CPU BGRA/I420 -> OpenH264.
//!
//! NOT IMPLEMENTED here (by design, see README):
//! - D3D11 video processor BGRA -> NV12 on the GPU
//! - Media Foundation hardware H.264 MFT (NVENC/QSV/AMF fast paths)
//! - zero raw-frame CPU readback
//! - dirty-rectangle partial updates / damage regions
//! - cursor shape capture
//! - RTCP PLI/FIR handling and adaptive bitrate
//!
//! These are intentionally replaced by a software, whole-frame path so the
//! starter is small and debuggable. A dedicated OS thread keeps blocking
//! capture/encode off the Tokio runtime, matching the target architecture.

use openh264::OpenH264API;
use openh264::encoder::{
    BitRate, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod, Level, Profile,
    RateControlMode, UsageType, VuiConfig,
};
use openh264::formats::YUVBuffer;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tokio_mpsc;

/// Raw BGRA frame copied from a capture source.
#[derive(Debug)]
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    /// Tightly packed BGRA8 rows, length = width * height * 4.
    pub bgra: Vec<u8>,
}

/// Seam for replacing the primary capture with VDD-output capture later.
pub trait CaptureSource: Send {
    fn name(&self) -> &'static str;
    /// Return `None` on timeout/no new desktop frame.
    fn next_frame(&mut self, timeout_ms: u32) -> anyhow::Result<Option<CapturedFrame>>;
}

/// Moving color-gradient source. Used when `--test-pattern` is passed or when
/// DXGI duplication cannot start (headless session, driver failure).
pub struct TestPatternCapture {
    frame: u64,
}

impl TestPatternCapture {
    pub fn new() -> Self {
        Self { frame: 0 }
    }
}

impl CaptureSource for TestPatternCapture {
    fn name(&self) -> &'static str {
        "test-pattern (NOT screen capture)"
    }

    fn next_frame(&mut self, _timeout_ms: u32) -> anyhow::Result<Option<CapturedFrame>> {
        const W: u32 = 1280;
        const H: u32 = 720;
        self.frame = self.frame.wrapping_add(1);
        let t = self.frame;
        let mut bgra = vec![0u8; (W * H * 4) as usize];
        for y in 0..H {
            for x in 0..W {
                let i = ((y * W + x) * 4) as usize;
                // BGRA. Moving diagonal bands + a few fixed reference bars.
                let band = ((x + (t as u32) * 6) / 24 + y / 24) % 16;
                let (mut r, mut g, mut b) = match band {
                    0 => (24, 24, 24),
                    1 => (240, 40, 40),
                    2 => (40, 240, 40),
                    3 => (40, 40, 240),
                    _ => (
                        ((x * 255) / W) as u8,
                        ((y * 255) / H) as u8,
                        (t * 9 % 256) as u8,
                    ),
                };
                // A bright square that moves left->right, top->bottom.
                let sx = ((t * 12) % (W as u64)) as u32;
                let sy = ((t * 5) % (H as u64)) as u32;
                if x.abs_diff(sx) < 40 && y.abs_diff(sy) < 40 {
                    r = 255;
                    g = 255;
                    b = 255;
                }
                bgra[i] = b;
                bgra[i + 1] = g;
                bgra[i + 2] = r;
                bgra[i + 3] = 255;
            }
        }
        Ok(Some(CapturedFrame {
            width: W,
            height: H,
            bgra,
        }))
    }
}

/// Convert tightly packed BGRA to I420, scaling (nearest neighbor) to dst size.
/// `dst_w` and `dst_h` must be even. Uses full-range BT.709 coefficients,
/// matching the encoder's `VuiConfig::bt709_full()`.
///
/// Starter-only: this is a CPU readback + CPU convert. Production replaces it
/// with a D3D11 video-processor NV12 surface feeding a hardware MFT.
pub fn bgra_to_i420_scaled(
    bgra: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        dst_w % 2 == 0 && dst_h % 2 == 0,
        "I420 needs even dimensions"
    );
    anyhow::ensure!(src_w > 0 && src_h > 0, "invalid source size");
    anyhow::ensure!(bgra.len() >= src_w * src_h * 4, "BGRA buffer too small");

    let y_size = dst_w * dst_h;
    let uv_w = dst_w / 2;
    let uv_h = dst_h / 2;
    let uv_size = uv_w * uv_h;
    let mut out = vec![0u8; y_size + 2 * uv_size];
    let (y_plane, uv_plane) = out.split_at_mut(y_size);
    let (u_plane, v_plane) = uv_plane.split_at_mut(uv_size);

    for dy in 0..dst_h {
        let sy = (dy * src_h) / dst_h;
        for dx in 0..dst_w {
            let sx = (dx * src_w) / dst_w;
            let i = (sy * src_w + sx) * 4;
            let b = bgra[i] as i32;
            let g = bgra[i + 1] as i32;
            let r = bgra[i + 2] as i32;

            let y = ((54 * r + 183 * g + 19 * b + 128) >> 8).clamp(0, 255);
            y_plane[dy * dst_w + dx] = y as u8;

            if dx % 2 == 0 && dy % 2 == 0 {
                let cb = ((-29 * r - 98 * g + 128 * b + 128 * 256) >> 8).clamp(0, 255);
                let cr = ((128 * r - 116 * g - 12 * b + 128 * 256) >> 8).clamp(0, 255);
                let uv_i = (dy / 2) * uv_w + (dx / 2);
                u_plane[uv_i] = cb as u8;
                v_plane[uv_i] = cr as u8;
            }
        }
    }
    Ok(out)
}

/// Software H.264 encoder wrapping Cisco OpenH264 (BSD-2-Clause crate).
/// Not WebRTC's realtime encoder; latency is higher than a hardware MFT.
struct SoftwareEncoder {
    encoder: Encoder,
    width: usize,
    height: usize,
}

impl SoftwareEncoder {
    fn new(width: u32, height: u32, fps: u32, bitrate_kbps: u32) -> anyhow::Result<Self> {
        let config = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bitrate_kbps.saturating_mul(1000)))
            .max_frame_rate(FrameRate::from_hz(fps as f32))
            .rate_control_mode(RateControlMode::Bitrate)
            .usage_type(UsageType::ScreenContentRealTime)
            .intra_frame_period(IntraFramePeriod::from_num_frames(fps.saturating_mul(2)))
            .skip_frames(false)
            .profile(Profile::Baseline)
            .level(Level::Level_3_1)
            .vui(VuiConfig::bt709_full());
        let api = OpenH264API::from_source();
        let encoder = Encoder::with_api_config(api, config)
            .map_err(|e| anyhow::anyhow!("OpenH264 init failed: {e}"))?;
        Ok(Self {
            encoder,
            width: width as usize,
            height: height as usize,
        })
    }

    fn request_keyframe(&mut self) {
        self.encoder.force_intra_frame();
    }

    fn encode(&mut self, i420: Vec<u8>) -> anyhow::Result<(Vec<u8>, bool)> {
        let yuv = YUVBuffer::from_vec(i420, self.width, self.height);
        let bitstream = self
            .encoder
            .encode(&yuv)
            .map_err(|e| anyhow::anyhow!("OpenH264 encode failed: {e}"))?;
        let keyframe = bitstream.frame_type() == FrameType::IDR;
        let bytes = bitstream.to_vec();
        Ok((bytes, keyframe))
    }
}

/// One encoded H.264 access unit (Annex-B byte stream from OpenH264).
#[derive(Debug, Clone)]
pub struct EncodedFrame {
    pub data: Vec<u8>,
    pub keyframe: bool,
}

#[derive(Default)]
pub struct MediaStats {
    pub frames: AtomicU64,
    pub keyframes: AtomicU64,
    pub bytes: AtomicU64,
    pub encode_ms_x100: AtomicU64,
    pub last_encode_unix_ms: AtomicU64,
    source: std::sync::Mutex<String>,
}

impl MediaStats {
    pub fn set_source(&self, name: &str) {
        if let Ok(mut guard) = self.source.lock() {
            *guard = name.to_string();
        }
    }

    pub fn snapshot(&self) -> serde_json::Value {
        let frames = self.frames.load(Ordering::Relaxed);
        let bytes = self.bytes.load(Ordering::Relaxed);
        let source = self
            .source
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_default();
        serde_json::json!({
            "frames_encoded": frames,
            "keyframes": self.keyframes.load(Ordering::Relaxed),
            "bytes_encoded": bytes,
            "encode_ms_last": self.encode_ms_x100.load(Ordering::Relaxed) as f64 / 100.0,
            "last_encode_unix_ms": self.last_encode_unix_ms.load(Ordering::Relaxed),
            "source": source,
            "encoder": "openh264-software",
            "mode": "1280x720@30 (fixed starter mode)",
            "not_implemented": ["GPU convert", "hardware encoder", "adaptive bitrate", "PLI/FIR"]
        })
    }
}

/// Handle to the blocking media thread.
pub struct MediaPipeline {
    stop_tx: Option<SyncSender<()>>,
    join: Option<JoinHandle<()>>,
    pub stats: Arc<MediaStats>,
}

impl MediaPipeline {
    /// Spawn the media thread. On the first frame, DXGI primary capture is
    /// attempted unless `force_test_pattern` is set; a DXGI failure falls back
    /// to the test pattern with a warning (never silently claimed as capture).
    pub fn spawn(
        frame_tx: tokio_mpsc::Sender<EncodedFrame>,
        force_test_pattern: bool,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
    ) -> anyhow::Result<Self> {
        let stats = Arc::new(MediaStats::default());
        let stats_thread = Arc::clone(&stats);
        let (stop_tx, stop_rx) = mpsc::sync_channel::<()>(1);

        let join = thread::Builder::new()
            .name("media-pipeline".into())
            .spawn(move || {
                if let Err(e) = media_thread_main(
                    frame_tx,
                    force_test_pattern,
                    width,
                    height,
                    fps,
                    bitrate_kbps,
                    stop_rx,
                    stats_thread,
                ) {
                    tracing::error!("media pipeline stopped: {e:#}");
                }
            })
            .map_err(|e| anyhow::anyhow!("spawn media thread: {e}"))?;

        Ok(Self {
            stop_tx: Some(stop_tx),
            join: Some(join),
            stats,
        })
    }

    /// Signal the media thread to stop and wait briefly for it to exit.
    pub fn stop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.try_send(());
        }
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for MediaPipeline {
    fn drop(&mut self) {
        if let Some(tx) = self.stop_tx.take() {
            let _ = tx.try_send(());
        }
        // Do not join in Drop: an async task may be dropping this at shutdown.
    }
}

fn media_thread_main(
    frame_tx: tokio_mpsc::Sender<EncodedFrame>,
    force_test_pattern: bool,
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
    stop_rx: mpsc::Receiver<()>,
    stats: Arc<MediaStats>,
) -> anyhow::Result<()> {
    let mut source: Box<dyn CaptureSource> = if force_test_pattern {
        Box::new(TestPatternCapture::new())
    } else {
        match crate::capture_win::PrimaryMonitorCapture::new() {
            Ok(cap) => {
                let (w, h) = cap.size();
                tracing::info!("primary capture ready: {w}x{h} via {}", cap.name());
                Box::new(cap)
            }
            Err(e) => {
                tracing::warn!("primary screen capture unavailable ({e:#}); using TEST PATTERN");
                Box::new(TestPatternCapture::new())
            }
        }
    };
    tracing::info!("media source: {}", source.name());
    stats.set_source(source.name());

    let mut encoder = SoftwareEncoder::new(width, height, fps, bitrate_kbps)?;
    let period = Duration::from_millis(1000 / fps.max(1) as u64);
    let mut last_keyframe = Instant::now() - Duration::from_secs(10);

    loop {
        match stop_rx.try_recv() {
            Ok(()) | Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {}
        }

        let cycle = Instant::now();
        let timeout_ms = period.as_millis().max(1) as u32;
        let frame = match source.next_frame(timeout_ms) {
            Ok(Some(f)) => f,
            Ok(None) => {
                // Static desktop or no new frame. Keep the loop responsive.
                let elapsed = cycle.elapsed();
                if elapsed < period {
                    thread::sleep(period - elapsed);
                }
                continue;
            }
            Err(e) => {
                tracing::error!("capture error from '{}': {e:#}", source.name());
                return Err(e);
            }
        };

        if last_keyframe.elapsed() >= Duration::from_secs(2) {
            encoder.request_keyframe();
        }

        let i420 = bgra_to_i420_scaled(
            &frame.bgra,
            frame.width as usize,
            frame.height as usize,
            width as usize,
            height as usize,
        )?;

        let t0 = Instant::now();
        let (bytes, keyframe) = encoder.encode(i420)?;
        let encode_ms = t0.elapsed().as_secs_f64() * 1000.0;
        if keyframe {
            last_keyframe = Instant::now();
        }
        if bytes.is_empty() {
            continue;
        }

        stats.frames.fetch_add(1, Ordering::Relaxed);
        if keyframe {
            stats.keyframes.fetch_add(1, Ordering::Relaxed);
        }
        stats.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        stats
            .encode_ms_x100
            .store((encode_ms * 100.0) as u64, Ordering::Relaxed);
        stats.last_encode_unix_ms.store(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            Ordering::Relaxed,
        );

        if frame_tx
            .blocking_send(EncodedFrame {
                data: bytes,
                keyframe,
            })
            .is_err()
        {
            tracing::info!("WebRTC sample receiver closed; stopping media thread");
            break;
        }

        let elapsed = cycle.elapsed();
        if elapsed < period {
            thread::sleep(period - elapsed);
        }
    }
    tracing::info!("media thread exiting");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i420_layout_and_primary_color() {
        // 2x2 pure green BGRA -> 1 Y, 1 U/V block.
        let bgra = vec![0, 255, 0, 255].repeat(4);
        let yuv = bgra_to_i420_scaled(&bgra, 2, 2, 2, 2).unwrap();
        assert_eq!(yuv.len(), 6);
        assert!(yuv[0] > 160, "green luma should be high, got {}", yuv[0]);
        assert!(yuv[4] < 128, "green Cb should be below 128, got {}", yuv[4]);
    }

    #[test]
    fn test_pattern_is_valid_bgra() {
        let mut src = TestPatternCapture::new();
        let f = src.next_frame(1).unwrap().unwrap();
        assert_eq!(f.width, 1280);
        assert_eq!(f.height, 720);
        assert_eq!(f.bgra.len(), 1280 * 720 * 4);
    }
}
