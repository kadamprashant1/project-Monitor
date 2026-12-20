//! Self-signed TLS certificate generation for LAN HTTPS/WSS.

use anyhow::Context;
use rcgen::{CertifiedKey, generate_simple_self_signed};
use std::net::Ipv4Addr;

/// Generate an ECDSA P-256 self-signed certificate with SANs for the LAN IP,
/// `localhost`, and `127.0.0.1`.
///
/// The browser will show its normal "not trusted" interstitial once per host.
/// Production TODO: persist and reuse the key/cert, regenerate on IP change,
/// expose the SHA-256 fingerprint in the host UI, and offer a local-CA mode.
pub fn generate_self_signed(ip: Ipv4Addr) -> anyhow::Result<(Vec<u8>, Vec<u8>)> {
    let names = vec![
        ip.to_string(),
        "localhost".to_string(),
        "127.0.0.1".to_string(),
    ];
    let CertifiedKey { cert, signing_key } =
        generate_simple_self_signed(names).context("generate self-signed certificate")?;
    Ok((
        cert.pem().into_bytes(),
        signing_key.serialize_pem().into_bytes(),
    ))
}
