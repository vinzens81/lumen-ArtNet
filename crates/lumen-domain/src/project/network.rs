use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::time::Instant;
use crate::{DomainResult, Validation};

/// Dotted IPv4 address as typed for manual targets, e.g. `10.0.0.5` (no leading zeros).
pub fn is_ipv4(text: &str) -> bool {
    parse_ipv4(text).is_some()
}

fn parse_ipv4(text: &str) -> Option<u32> {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let mut value: u32 = 0;
    for part in parts {
        if part.is_empty() || part.len() > 3 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if part.len() > 1 && part.starts_with('0') {
            return None;
        }
        let octet: u32 = part.parse().ok()?;
        if octet > 255 {
            return None;
        }
        value = value << 8 | octet;
    }
    Some(value)
}

fn format_ipv4(value: u32) -> String {
    format!("{}.{}.{}.{}", value >> 24, (value >> 16) & 0xff, (value >> 8) & 0xff, value & 0xff)
}

/// An IPv4 network of a network interface of this computer, e.g. the Wi-Fi (`en0`, 192.168.0.23/24) or a USB
/// Ethernet adapter on the lighting network (`en7`, 2.0.0.10/8). A universe can be bound to one of them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LocalNetwork {
    /// name of the interface, e.g. `en0`; stable while the adapter stays plugged in
    pub interface_name: String,
    /// IPv4 address of this computer in the network
    pub address: String,
    /// network prefix, e.g. 24 for 255.255.255.0
    pub prefix_length: u32,
}

impl LocalNetwork {
    pub fn new(interface_name: &str, address: &str, prefix_length: u32) -> DomainResult<Self> {
        Validation::new()
            .require_text(interface_name, "interfaceName")
            .require(is_ipv4(address), format!("'{address}' is not a valid IPv4 address"))
            .require(prefix_length <= 32, "prefixLength must be between 0 and 32")
            .finish()?;
        Ok(Self { interface_name: interface_name.into(), address: address.into(), prefix_length })
    }

    fn mask(&self) -> u32 {
        if self.prefix_length == 0 { 0 } else { u32::MAX << (32 - self.prefix_length) }
    }

    /// Directed broadcast of the network, e.g. 192.168.0.255 for 192.168.0.23/24 – it leaves via this interface.
    pub fn broadcast_address(&self) -> String {
        format_ipv4(parse_ipv4(&self.address).unwrap_or(0) | !self.mask())
    }

    /// Whether the IPv4 address is in this network, i.e. reached directly via this interface.
    pub fn contains(&self, ip: &str) -> bool {
        let own = parse_ipv4(&self.address).unwrap_or(0);
        parse_ipv4(ip).is_some_and(|value| value & self.mask() == own & self.mask())
    }
}

/// An Art-Net node found on the network via ArtPoll/ArtPollReply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtNetNode {
    pub ip_address: String,
    pub bind_index: u32,
    pub short_name: String,
    pub long_name: String,
    pub mac_address: String,
    /// universes (15-bit port addresses) the node outputs as DMX
    pub port_addresses: Vec<u16>,
    /// free-text status reported by the node
    pub node_report: String,
    /// time of the last ArtPollReply
    pub last_seen: Instant,
}

impl ArtNetNode {
    /// A node that has not answered for this long is considered offline.
    pub const ONLINE_TIMEOUT: Duration = Duration::from_secs(10);

    pub fn is_online(&self, now: Instant) -> bool {
        now.nanos_since(self.last_seen) < Self::ONLINE_TIMEOUT.as_nanos() as i64
    }

    pub fn outputs(&self, port_address: u16) -> bool {
        self.port_addresses.contains(&port_address)
    }

    /// Same node and same reported configuration, ignoring when it was seen.
    pub fn same_as(&self, other: &ArtNetNode) -> bool {
        self.ip_address == other.ip_address
            && self.bind_index == other.bind_index
            && self.short_name == other.short_name
            && self.long_name == other.long_name
            && self.port_addresses == other.port_addresses
            && self.node_report == other.node_report
    }
}

/// An Art-Net node the project needs: it has answered ArtPoll for one of the project's universes before. Remembered,
/// so a node that is missing after a restart – or goes missing during the show – is noticed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ExpectedNode {
    pub ip_address: String,
    /// short name the node reported, for the operator
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipv4() {
        assert!(is_ipv4("10.0.0.5"));
        assert!(is_ipv4("255.255.255.255"));
        assert!(!is_ipv4("256.0.0.1"));
        assert!(!is_ipv4("01.0.0.1"));
        assert!(!is_ipv4("1.2.3"));
        assert!(!is_ipv4("a.b.c.d"));
    }

    #[test]
    fn networks() {
        let net = LocalNetwork::new("en0", "192.168.0.23", 24).unwrap();
        assert_eq!(net.broadcast_address(), "192.168.0.255");
        assert!(net.contains("192.168.0.150"));
        assert!(!net.contains("192.168.1.150"));
        let lighting = LocalNetwork::new("en7", "2.0.0.10", 8).unwrap();
        assert_eq!(lighting.broadcast_address(), "2.255.255.255");
        let all = LocalNetwork::new("x", "10.1.2.3", 0).unwrap();
        assert_eq!(all.broadcast_address(), "255.255.255.255");
        assert!(all.contains("8.8.8.8"));
    }
}
