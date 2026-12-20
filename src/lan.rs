//! LAN IPv4 selection for the host.
//!
//! Starter scope: calls `if-addrs` and filters obviously virtual / loopback
//! adapters. The production host should use `GetAdaptersAddresses` plus the
//! default-route metric and let the user override the choice.

use if_addrs::IfAddr;
use std::net::Ipv4Addr;

const VIRTUAL_KEYWORDS: &[&str] = &[
    "loopback",
    "vethernet",
    "hyper-v",
    "wsl",
    "virtual",
    "vmware",
    "vbox",
    "virtualbox",
    "tailscale",
    "zerotier",
    "wireguard",
    "openvpn",
    "vpn",
    "tun",
    "tap",
    "bluetooth",
    "docker",
    "podman",
    "meta",
];

/// True if `name` / `ip` look like a usable physical LAN address.
/// Kept pure so the adapter-selection policy can be unit tested.
pub fn is_plausible_lan_ipv4(name: &str, ip: Ipv4Addr) -> bool {
    if !ip.is_private() || ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() {
        return false;
    }
    let lower = name.trim().to_ascii_lowercase();
    // Linux names the loopback interface exactly "lo"; "loopback" is already in
    // VIRTUAL_KEYWORDS, but a bare "lo" is not a substring of that word.
    if lower == "lo" || lower.starts_with("loopback") {
        return false;
    }
    !VIRTUAL_KEYWORDS.iter().any(|kw| lower.contains(kw))
}

/// Pick the most likely LAN IPv4. Returns `None` when nothing passes the filter.
pub fn pick_lan_ipv4() -> Option<Ipv4Addr> {
    let interfaces = if_addrs::get_if_addrs().ok()?;
    let mut candidates: Vec<(u8, Ipv4Addr, String)> = Vec::new();

    for iface in interfaces {
        let IfAddr::V4(v4) = iface.addr else { continue };
        if !is_plausible_lan_ipv4(&iface.name, v4.ip) {
            continue;
        }
        let lower = iface.name.to_ascii_lowercase();
        // Simple preference score: Wi-Fi/Ethernet names first.
        let score =
            if lower.contains("wi-fi") || lower.contains("wlan") || lower.contains("wireless") {
                0
            } else if lower.contains("ethernet") || lower.contains("eth") {
                1
            } else {
                2
            };
        candidates.push((score, v4.ip, iface.name));
    }

    candidates.sort_by_key(|(score, _, _)| *score);
    candidates.first().map(|(_, ip, _)| *ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_loopback_and_virtual_adapters() {
        assert!(!is_plausible_lan_ipv4("Wi-Fi", Ipv4Addr::LOCALHOST));
        assert!(!is_plausible_lan_ipv4(
            "vEthernet (WSL (Hyper-V firewall))",
            Ipv4Addr::new(172, 31, 0, 1)
        ));
        assert!(!is_plausible_lan_ipv4(
            "Tailscale",
            Ipv4Addr::new(100, 64, 1, 2)
        ));
        assert!(!is_plausible_lan_ipv4("lo", Ipv4Addr::new(192, 168, 1, 2)));
    }

    #[test]
    fn accepts_private_physical_addresses() {
        assert!(is_plausible_lan_ipv4(
            "Wi-Fi",
            Ipv4Addr::new(192, 168, 1, 16)
        ));
        assert!(is_plausible_lan_ipv4(
            "Ethernet",
            Ipv4Addr::new(10, 0, 0, 5)
        ));
        assert!(!is_plausible_lan_ipv4(
            "Ethernet",
            Ipv4Addr::new(8, 8, 8, 8)
        ));
    }
}
