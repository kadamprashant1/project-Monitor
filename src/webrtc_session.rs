//! Minimal `webrtc-rs` 0.21 host peer: one H.264 video track + two data
//! channels (`ptr` unreliable/unordered, `ctl` reliable/ordered).
//!
//! Starter limitations (clearly not production):
//! - no STUN/TURN; host candidates only, bound to the selected LAN IP
//! - no trickle ICE on either side (browser waits for gather complete)
//! - no PLI/FIR handling or adaptive bitrate; OpenH264 fixed 1280x720@30
//! - no multi-client admission control, reconnect/ICE restart, or stats parsing

use crate::input::InputInjector;
use crate::media::EncodedFrame;
use anyhow::{Context, Result, anyhow};
use async_trait::async_trait;
use rtc::data_channel::RTCDataChannelInit;
use rtc::interceptor::Registry;
use rtc::media::Sample;
use rtc::media_stream::MediaStreamTrack;
use rtc::peer_connection::configuration::RTCConfigurationBuilder;
use rtc::peer_connection::configuration::interceptor_registry::register_default_interceptors;
use rtc::peer_connection::configuration::media_engine::{MIME_TYPE_H264, MediaEngine};
use rtc::peer_connection::sdp::RTCSessionDescription;
use rtc::rtp_transceiver::PayloadType;
use rtc::rtp_transceiver::rtp_sender::{
    RTCRtpCodec, RTCRtpCodecParameters, RTCRtpCodingParameters, RTCRtpEncodingParameters,
    RtpCodecKind,
};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc as tokio_mpsc;
use webrtc::data_channel::{DataChannel, DataChannelEvent};
use webrtc::media_stream::Track;
use webrtc::media_stream::track_local::TrackLocal;
use webrtc::media_stream::track_local::static_sample::TrackLocalStaticSample;
use webrtc::peer_connection::{
    PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCIceGatheringState,
    RTCPeerConnectionState,
};
use webrtc::rtp_transceiver::RtpSender;
use webrtc::runtime::{Runtime, Sender, channel, default_runtime};

#[derive(Clone)]
struct PeerHandler {
    gather_tx: Sender<()>,
    state_tx: Sender<RTCPeerConnectionState>,
}

#[async_trait]
impl PeerConnectionEventHandler for PeerHandler {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            let _ = self.gather_tx.try_send(());
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        let _ = self.state_tx.try_send(state);
    }
}

pub struct PeerSession {
    pc: Arc<dyn PeerConnection>,
    track: Arc<TrackLocalStaticSample>,
    sender: Arc<dyn RtpSender>,
    state_rx: webrtc::runtime::Receiver<RTCPeerConnectionState>,
    runtime: Arc<dyn Runtime>,
    pub answer_ready: bool,
}

impl PeerSession {
    /// Create the peer, H.264 send track, and both data channels. The peer is
    /// still local; call [`Self::create_offer`] before sending anything.
    pub async fn new(lan_ip: IpAddr, injector: Arc<Mutex<InputInjector>>) -> Result<Self> {
        let runtime = default_runtime().context("webrtc default runtime")?;
        let (gather_tx, _gather_rx) = channel::<()>(1);
        let (state_tx, state_rx) = channel::<RTCPeerConnectionState>(16);
        let handler = Arc::new(PeerHandler {
            gather_tx,
            state_tx,
        });

        let mut media_engine = MediaEngine::default();
        let video_codec = RTCRtpCodecParameters {
            rtp_codec: RTCRtpCodec {
                mime_type: MIME_TYPE_H264.to_owned(),
                clock_rate: 90_000,
                channels: 0,
                // Baseline level 3.1 for OpenH264 720p30. Production negotiates
                // profile-level-id from capabilities; see Stage 2 protocol.
                sdp_fmtp_line:
                    "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f"
                        .to_owned(),
                rtcp_feedback: vec![],
            },
            payload_type: 102,
            ..Default::default()
        };
        media_engine
            .register_codec(video_codec.clone(), RtpCodecKind::Video)
            .context("register H.264 codec")?;
        let registry = register_default_interceptors(Registry::new(), &mut media_engine)
            .context("register default interceptors")?;

        // LAN only: no STUN/TURN. Bind WebRTC UDP to the selected LAN address.
        let config = RTCConfigurationBuilder::new()
            .with_ice_servers(vec![])
            .build();

        let pc_impl = PeerConnectionBuilder::new()
            .with_configuration(config)
            .with_media_engine(media_engine)
            .with_interceptor_registry(registry)
            .with_handler(handler)
            .with_runtime(runtime.clone())
            .with_udp_addrs(vec![format!("{lan_ip}:0")])
            .build()
            .await
            .context("build PeerConnection")?;
        let pc: Arc<dyn PeerConnection> = Arc::new(pc_impl);

        let ssrc = rand::random::<u32>();
        let track: Arc<TrackLocalStaticSample> = Arc::new(
            TrackLocalStaticSample::new(
                Instant::now(),
                MediaStreamTrack::new(
                    "project-monitor-stream".to_owned(),
                    "project-monitor-video".to_owned(),
                    "screen".to_owned(),
                    RtpCodecKind::Video,
                    vec![RTCRtpEncodingParameters {
                        rtp_coding_parameters: RTCRtpCodingParameters {
                            ssrc: Some(ssrc),
                            ..Default::default()
                        },
                        codec: video_codec.rtp_codec.clone(),
                        ..Default::default()
                    }],
                ),
            )
            .context("create local static-sample track")?,
        );
        let sender = pc
            .add_track(Arc::clone(&track) as Arc<dyn TrackLocal>)
            .await
            .context("add H.264 video track")?;

        // Host is the offerer, so the host creates both data channels.
        let ptr = pc
            .create_data_channel(
                "ptr",
                Some(RTCDataChannelInit {
                    ordered: false,
                    max_retransmits: Some(0),
                    protocol: "pm-input-ptr-v1".to_owned(),
                    ..Default::default()
                }),
            )
            .await
            .context("create ptr data channel")?;
        let ctl = pc
            .create_data_channel(
                "ctl",
                Some(RTCDataChannelInit {
                    ordered: true,
                    protocol: "pm-input-ctl-v1".to_owned(),
                    ..Default::default()
                }),
            )
            .await
            .context("create ctl data channel")?;

        spawn_channel_reader(&runtime, ptr, Arc::clone(&injector));
        spawn_channel_reader(&runtime, ctl, injector);

        Ok(Self {
            pc,
            track,
            sender,
            state_rx,
            runtime,
            answer_ready: false,
        })
    }

    /// Create the local offer, set it, wait (non-trickle) for ICE gathering,
    /// and return the complete description to send to the browser.
    pub async fn create_offer(&mut self) -> Result<RTCSessionDescription> {
        let offer = self.pc.create_offer(None).await.context("create_offer")?;
        self.pc
            .set_local_description(offer)
            .await
            .context("set_local_description(offer)")?;

        // The gather event can race with subscription; poll local_description
        // until it contains candidates or a short deadline expires.
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if let Some(desc) = self.pc.local_description().await {
                if desc.sdp.contains("a=candidate:") || Instant::now() >= deadline {
                    return Ok(desc);
                }
            }
            if Instant::now() >= deadline {
                return self
                    .pc
                    .local_description()
                    .await
                    .ok_or_else(|| anyhow!("no local description after ICE wait"));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn accept_answer(&mut self, answer: RTCSessionDescription) -> Result<()> {
        self.pc
            .set_remote_description(answer)
            .await
            .context("set_remote_description(answer)")?;
        self.answer_ready = true;
        Ok(())
    }

    /// Wait for ICE/DTLS connectivity. Returns an error on Failed/Closed/timeout.
    pub async fn wait_connected(&mut self) -> Result<()> {
        let result = tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                match self.state_rx.recv().await {
                    Some(RTCPeerConnectionState::Connected) => return Ok::<(), String>(()),
                    Some(RTCPeerConnectionState::Failed) => {
                        return Err("peer connection failed".into());
                    }
                    Some(RTCPeerConnectionState::Closed) => {
                        return Err("peer connection closed".into());
                    }
                    Some(_) => {}
                    None => return Err("peer event channel closed".into()),
                }
            }
        })
        .await;
        match result {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(anyhow!(e)),
            Err(_) => Err(anyhow!("timed out waiting for WebRTC connection")),
        }
    }

    /// Spawn the H.264 sample writer reading encoded frames from the media thread.
    pub async fn start_sender(
        &mut self,
        mut frames: tokio_mpsc::Receiver<EncodedFrame>,
    ) -> Result<()> {
        let payload_type = self.negotiated_payload_type().await?;
        let ssrc = *self
            .track
            .ssrcs()
            .await
            .first()
            .ok_or_else(|| anyhow!("track has no SSRC"))?;

        let track = Arc::clone(&self.track);
        let frame_duration = Duration::from_millis(1000 / crate::protocol::STARTER_FPS as u64);
        self.runtime.spawn(Box::pin(async move {
            let mut first = true;
            while let Some(encoded) = frames.recv().await {
                if first {
                    tracing::info!(
                        "sending first H.264 frame: {} bytes, keyframe={}",
                        encoded.data.len(),
                        encoded.keyframe
                    );
                    first = false;
                }
                let sample = Sample {
                    data: encoded.data.into(),
                    duration: frame_duration,
                    ..Sample::new(Instant::now())
                };
                if let Err(e) = track
                    .sample_writer(ssrc, payload_type)
                    .write_sample(&sample)
                    .await
                {
                    tracing::warn!("write_sample failed: {e}");
                    break;
                }
            }
            tracing::info!("WebRTC sample writer exiting");
        }));
        Ok(())
    }

    async fn negotiated_payload_type(&self) -> Result<PayloadType> {
        self.sender
            .get_parameters()
            .await?
            .rtp_parameters
            .codecs
            .first()
            .map(|c| c.payload_type)
            .ok_or_else(|| anyhow!("sender has no negotiated codec"))
    }

    pub async fn close(&self) {
        if let Err(e) = self.pc.close().await {
            tracing::debug!("peer close: {e}");
        }
    }
}

fn spawn_channel_reader(
    runtime: &Arc<dyn Runtime>,
    dc: Arc<dyn DataChannel>,
    injector: Arc<Mutex<InputInjector>>,
) {
    let runtime = Arc::clone(runtime);
    runtime.spawn(Box::pin(async move {
        let label = dc.label().await.unwrap_or_else(|_| "?".into());
        tracing::info!("data channel '{label}' reader started");
        while let Some(event) = dc.poll().await {
            match event {
                DataChannelEvent::OnOpen => tracing::info!("data channel '{label}' open"),
                DataChannelEvent::OnMessage(msg) => {
                    let text = String::from_utf8_lossy(&msg.data);
                    let handled = injector
                        .lock()
                        .map(|mut inj| inj.handle_message(&text))
                        .unwrap_or(false);
                    if !handled {
                        tracing::debug!("unhandled data channel message on '{label}': {text}");
                    }
                }
                DataChannelEvent::OnClose => {
                    tracing::info!("data channel '{label}' closed");
                    break;
                }
                _ => {}
            }
        }
    }));
}
