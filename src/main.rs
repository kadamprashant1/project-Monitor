//! Project Monitor — Stage 4 starter host.
//!
//! WARNING: This is a development starter, not a secure product.
//! It binds to your LAN, uses a self-signed certificate, accepts a 4-digit PIN
//! without rate limiting, keeps input locked until you approve it in the Host
//! UI (/ui), and streams your primary screen through a CPU software encoder.
//! Read README.md before running it.

mod capture_win;
mod input;
mod lan;
mod media;
mod protocol;
mod signaling;
mod tls;
mod webrtc_session;

use anyhow::{Context, Result, anyhow};
use axum_server::tls_rustls::RustlsConfig;
use signaling::AppState;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tracing_subscriber::EnvFilter;

struct Cli {
    bind: Option<Ipv4Addr>,
    port: u16,
    pin: String,
    test_pattern: bool,
    probe_capture: bool,
}

impl Cli {
    fn parse() -> Result<Self> {
        let mut cli = Cli {
            bind: None,
            port: 7443,
            pin: format!("{:04}", rand::random::<u16>() % 10_000),
            test_pattern: false,
            probe_capture: false,
        };
        let mut args = std::env::args().skip(1);
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--bind" => {
                    let value = args
                        .next()
                        .ok_or_else(|| anyhow!("--bind needs an IPv4 address"))?;
                    cli.bind = Some(value.parse().context("parse --bind IPv4")?);
                }
                "--port" => {
                    let value = args
                        .next()
                        .ok_or_else(|| anyhow!("--port needs a number"))?;
                    cli.port = value.parse().context("parse --port")?;
                }
                "--pin" => {
                    let value = args.next().ok_or_else(|| anyhow!("--pin needs 4 digits"))?;
                    anyhow::ensure!(
                        value.len() == 4 && value.chars().all(|c| c.is_ascii_digit()),
                        "--pin must be exactly 4 digits"
                    );
                    cli.pin = value;
                }
                "--test-pattern" => cli.test_pattern = true,
                "--probe-capture" => cli.probe_capture = true,
                "--help" | "-h" => {
                    println!(
                        "project-monitor starter\n\n\
                         USAGE:\n  cargo run --release -- [OPTIONS]\n\n\
                         OPTIONS:\n  \
                         --bind <IPv4>       bind HTTPS/WSS and WebRTC UDP to this LAN address\n  \
                         --port <u16>        HTTPS port (default 7443)\n  \
                         --pin <4 digits>    PIN (default: random, printed at startup)\n  \
                         --test-pattern      use the synthetic moving pattern instead of primary capture\n  \
                         --probe-capture     capture two seconds from DXGI and exit\n  \
                         --help              show this help"
                    );
                    std::process::exit(0);
                }
                other => return Err(anyhow!("unknown argument {other:?} (try --help)")),
            }
        }
        Ok(cli)
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| {
            EnvFilter::new(
                "info,webrtc=warn,rtc=warn,rtc_sctp=warn,rtc_dtls=warn,rtc_ice=warn,rtc_srtp=warn",
            )
        }))
        .compact()
        .init();

    let cli = Cli::parse()?;

    if cli.probe_capture {
        return probe_capture();
    }

    let lan_ip = match cli.bind {
        Some(ip) => ip,
        None => match lan::pick_lan_ipv4() {
            Some(ip) => ip,
            None => {
                tracing::warn!(
                    "no physical private IPv4 found; binding 127.0.0.1 only (not reachable from other devices)"
                );
                Ipv4Addr::LOCALHOST
            }
        },
    };

    let (cert_pem, key_pem) = tls::generate_self_signed(lan_ip).context("generate TLS cert")?;
    let tls_config = RustlsConfig::from_pem(cert_pem, key_pem)
        .await
        .context("build rustls config")?;

    let host_key = format!(
        "{:016x}{:016x}",
        rand::random::<u64>(),
        rand::random::<u64>()
    );
    let state = Arc::new(AppState {
        pin: cli.pin.clone(),
        lan_ip: IpAddr::V4(lan_ip),
        port: cli.port,
        test_pattern: cli.test_pattern,
        host_key: host_key.clone(),
        runtime: Default::default(),
    });
    let app = signaling::router(state);
    let addr = SocketAddr::new(IpAddr::V4(lan_ip), cli.port);

    println!();
    println!("Project Monitor — Stage 4 starter (NOT PRODUCTION)");
    println!("  Viewer URL : https://{lan_ip}:{}/", cli.port);
    println!(
        "  Host UI    : https://{lan_ip}:{}/ui#key={}",
        cli.port, host_key
    );
    println!("  PIN        : {}", cli.pin);
    println!(
        "  Media source: {}",
        if cli.test_pattern {
            "synthetic test pattern (moving gradient) — NOT screen capture"
        } else {
            "DXGI primary-monitor capture (falls back to test pattern if unavailable)"
        }
    );
    println!("  Encoder: OpenH264 software, fixed 1280x720@30 (no GPU/hardware path)");
    println!("  Input forwarding is locked until approved in the Host UI.");
    println!("  Browser: accept the self-signed certificate warning once.");
    println!("  Stop with Ctrl-C.");
    println!();

    let server = axum_server::bind_rustls(addr, tls_config).serve(app.into_make_service());

    tokio::select! {
        result = server => {
            result.context("HTTPS server failed")?;
        }
        _ = tokio::signal::ctrl_c() => {
            tracing::info!("Ctrl-C received; shutting down");
        }
    }
    Ok(())
}

/// Quick diagnostic: try DXGI primary capture, print the actual result, exit.
fn probe_capture() -> Result<()> {
    use crate::media::CaptureSource;
    tracing::info!("probing DXGI primary capture for up to 2 seconds...");
    let mut cap = capture_win::PrimaryMonitorCapture::new()
        .context("DXGI Desktop Duplication failed to start")?;
    let (w, h) = cap.size();
    println!("DXGI capture started: {w}x{h} on '{}'", {
        use media::CaptureSource;
        cap.name()
    });
    let start = std::time::Instant::now();
    let mut captured = 0u32;
    while start.elapsed() < Duration::from_secs(2) {
        match cap.next_frame(250)? {
            Some(frame) => {
                println!(
                    "frame {}: {}x{} BGRA bytes={}",
                    captured + 1,
                    frame.width,
                    frame.height,
                    frame.bgra.len()
                );
                captured += 1;
                if captured >= 3 {
                    break;
                }
            }
            None => continue,
        }
    }
    println!("captured {captured} frame(s) in {:?}", start.elapsed());
    Ok(())
}
