use std::fmt;

use serde::{Deserialize, Serialize};

use super::{is_ipv4, ProjectId, UniverseId};
use crate::{DomainError, DomainResult, Validation};

/// Art-Net port address, consisting of net (7 bit), subnet (4 bit) and universe (4 bit).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ArtNetAddress {
    pub net: u16,
    pub subnet: u16,
    pub universe: u16,
}

impl ArtNetAddress {
    pub const MAX_PORT_ADDRESS: u16 = 32_767;

    pub fn new(net: i64, subnet: i64, universe: i64) -> DomainResult<Self> {
        Validation::new()
            .require_range(net, 0, 127, "Art-Net net")
            .require_range(subnet, 0, 15, "Art-Net subnet")
            .require_range(universe, 0, 15, "Art-Net universe")
            .finish()?;
        Ok(Self { net: net as u16, subnet: subnet as u16, universe: universe as u16 })
    }

    pub fn from_port_address(port_address: i64) -> DomainResult<Self> {
        Validation::new()
            .require_range(port_address, 0, Self::MAX_PORT_ADDRESS as i64, "Art-Net port-address")
            .finish()?;
        Self::new(port_address >> 8, (port_address >> 4) & 0xF, port_address & 0xF)
    }

    /// 15-bit port address as transmitted in the ArtDmx packet.
    pub fn port_address(self) -> u16 {
        (self.net << 8) | (self.subnet << 4) | self.universe
    }
}

impl fmt::Display for ArtNetAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.net, self.subnet, self.universe)
    }
}

/// Where the Art-Net packets of a universe are sent.
///
/// - `Unicast` with `discovered = true` ("auto", the default): to every node that reported this universe in its
///   ArtPollReply, plus optional manual IP addresses for nodes that do not answer ArtPoll.
/// - `Unicast` with `discovered = false`: only to the manual IP addresses.
/// - `Broadcast`: to everybody on the network – every node receives every universe.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ArtNetTarget {
    Broadcast,
    Unicast {
        /// also send to all nodes found via ArtPoll that output this universe
        discovered: bool,
        /// manual IPv4 addresses
        ip_addresses: Vec<String>,
    },
}

impl ArtNetTarget {
    pub const BROADCAST_TEXT: &'static str = "broadcast";
    pub const AUTO_TEXT: &'static str = "auto";

    pub fn auto() -> Self {
        ArtNetTarget::Unicast { discovered: true, ip_addresses: Vec::new() }
    }

    pub fn unicast(discovered: bool, ip_addresses: Vec<String>) -> DomainResult<Self> {
        let mut ips: Vec<String> = Vec::new();
        for ip in ip_addresses.iter().map(|ip| ip.trim().to_string()) {
            if !ips.contains(&ip) {
                ips.push(ip);
            }
        }
        let mut validation = Validation::new();
        for ip in &ips {
            validation.require(is_ipv4(ip), format!("'{ip}' is not a valid IPv4 address"));
        }
        validation.require(
            discovered || !ips.is_empty(),
            "unicast needs at least one IP address (or use auto/broadcast)",
        );
        validation.finish()?;
        Ok(ArtNetTarget::Unicast { discovered, ip_addresses: ips })
    }

    /// Parses the text form: `broadcast`, `auto`, `auto,10.0.0.5` or `10.0.0.5,10.0.0.6`.
    pub fn parse(text: &str) -> DomainResult<Self> {
        if text.trim().is_empty() {
            return Err(DomainError::single("target is missing ('auto', 'broadcast' or IPv4 addresses)"));
        }
        let tokens: Vec<&str> = text.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
        if tokens.len() == 1 && tokens[0].eq_ignore_ascii_case(Self::BROADCAST_TEXT) {
            return Ok(ArtNetTarget::Broadcast);
        }
        let discovered = tokens.iter().any(|t| t.eq_ignore_ascii_case(Self::AUTO_TEXT));
        let ips = tokens
            .iter()
            .filter(|t| !t.eq_ignore_ascii_case(Self::AUTO_TEXT))
            .map(|t| t.to_string())
            .collect();
        Self::unicast(discovered, ips)
    }

    /// Text form for storage.
    pub fn as_text(&self) -> String {
        match self {
            ArtNetTarget::Broadcast => Self::BROADCAST_TEXT.to_string(),
            ArtNetTarget::Unicast { discovered, ip_addresses } => {
                let mut parts: Vec<&str> = Vec::new();
                if *discovered {
                    parts.push(Self::AUTO_TEXT);
                }
                parts.extend(ip_addresses.iter().map(String::as_str));
                parts.join(",")
            }
        }
    }
}

impl Serialize for ArtNetTarget {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_text())
    }
}

impl<'de> Deserialize<'de> for ArtNetTarget {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        ArtNetTarget::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// How a universe goes out: Art-Net, sACN (E1.31) or both at once, e.g. while moving a rig from one to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OutputProtocol {
    #[serde(rename = "artnet")]
    ArtNet,
    #[serde(rename = "sacn")]
    Sacn,
    #[serde(rename = "both")]
    Both,
}

impl OutputProtocol {
    pub fn as_text(self) -> &'static str {
        match self {
            OutputProtocol::ArtNet => "artnet",
            OutputProtocol::Sacn => "sacn",
            OutputProtocol::Both => "both",
        }
    }

    pub fn sends_art_net(self) -> bool {
        self != OutputProtocol::Sacn
    }

    pub fn sends_sacn(self) -> bool {
        self != OutputProtocol::ArtNet
    }

    pub fn parse(text: &str) -> DomainResult<Self> {
        let text = text.trim();
        [OutputProtocol::ArtNet, OutputProtocol::Sacn, OutputProtocol::Both]
            .into_iter()
            .find(|p| p.as_text().eq_ignore_ascii_case(text))
            .ok_or_else(|| DomainError::single(format!("protocol must be artnet, sacn or both, was '{text}'")))
    }
}

/// How a universe goes out by sACN (ANSI E1.31).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SacnOutput {
    /// sACN universe number, 1–63999 (sACN counts from 1)
    pub universe: u16,
    /// 0–200, receivers take the source with the highest priority; 100 by default
    pub priority: u8,
    /// manual IPv4 addresses; none = multicast to [`SacnOutput::multicast_address`], the usual way
    pub ip_addresses: Vec<String>,
}

impl SacnOutput {
    pub const MIN_UNIVERSE: i64 = 1;
    pub const MAX_UNIVERSE: i64 = 63_999;
    pub const DEFAULT_PRIORITY: u8 = 100;
    pub const MAX_PRIORITY: i64 = 200;

    pub fn new(universe: i64, priority: i64, ip_addresses: Vec<String>) -> DomainResult<Self> {
        let mut ips: Vec<String> = Vec::new();
        for ip in ip_addresses.iter().map(|ip| ip.trim()).filter(|ip| !ip.is_empty()) {
            if !ips.iter().any(|i| i == ip) {
                ips.push(ip.to_string());
            }
        }
        let mut validation = Validation::new();
        validation
            .require_range(universe, Self::MIN_UNIVERSE, Self::MAX_UNIVERSE, "sACN universe")
            .require_range(priority, 0, Self::MAX_PRIORITY, "sACN priority");
        for ip in &ips {
            validation.require(is_ipv4(ip), format!("'{ip}' is not a valid IPv4 address"));
        }
        validation.finish()?;
        Ok(Self { universe: universe as u16, priority: priority as u8, ip_addresses: ips })
    }

    /// sACN universe = Lumen's universe number (capped), multicast, default priority.
    pub fn for_universe(number: i64) -> Self {
        Self {
            universe: number.clamp(Self::MIN_UNIVERSE, Self::MAX_UNIVERSE) as u16,
            priority: Self::DEFAULT_PRIORITY,
            ip_addresses: Vec::new(),
        }
    }

    pub fn multicast(&self) -> bool {
        self.ip_addresses.is_empty()
    }

    /// The multicast group of the universe, `239.255.<high byte>.<low byte>`.
    pub fn multicast_address(&self) -> String {
        format!("239.255.{}.{}", self.universe >> 8, self.universe & 0xFF)
    }
}

/// A DMX universe (512 channels) of a project and its output settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Universe {
    pub id: UniverseId,
    pub project_id: ProjectId,
    pub spec: UniverseSpec,
}

impl Universe {
    /// Display name, e.g. "Universe 1 – Stage".
    pub fn display_name(&self) -> String {
        match &self.spec.name {
            Some(name) => format!("Universe {} – {name}", self.spec.number),
            None => format!("Universe {}", self.spec.number),
        }
    }
}

/// Editable properties of a universe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniverseSpec {
    /// logical number within the project (1, 2, …), shown in the patch
    pub number: u32,
    pub name: Option<String>,
    pub art_net: ArtNetAddress,
    pub target: ArtNetTarget,
    /// the network interface its packets go out on, e.g. the adapter of the lighting network; none = all networks
    pub network_interface: Option<String>,
    /// Art-Net, sACN or both; `art_net`/`target` and `sacn` are kept either way
    pub protocol: OutputProtocol,
    pub sacn: SacnOutput,
}

impl UniverseSpec {
    pub fn new(
        number: i64,
        name: Option<&str>,
        art_net: ArtNetAddress,
        target: ArtNetTarget,
        network_interface: Option<&str>,
        protocol: OutputProtocol,
        sacn: SacnOutput,
    ) -> DomainResult<Self> {
        Validation::new()
            .require(number >= 1, format!("number must be at least 1, was {number}"))
            .require(
                network_interface.is_none_or(|n| n.chars().count() <= 64),
                "networkInterface must have at most 64 characters",
            )
            .finish()?;
        let clean = |v: Option<&str>| v.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        Ok(Self {
            number: number as u32,
            name: clean(name),
            art_net,
            target,
            network_interface: clean(network_interface),
            protocol,
            sacn,
        })
    }

    /// An Art-Net universe on all networks; its sACN settings are the defaults for its number.
    pub fn art_net(number: i64, name: Option<&str>, art_net: ArtNetAddress, target: ArtNetTarget) -> DomainResult<Self> {
        Self::new(number, name, art_net, target, None, OutputProtocol::ArtNet, SacnOutput::for_universe(number))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_address_round_trip() {
        let address = ArtNetAddress::new(1, 2, 3).unwrap();
        assert_eq!(address.port_address(), 0x123);
        assert_eq!(ArtNetAddress::from_port_address(0x123).unwrap(), address);
        assert!(ArtNetAddress::new(128, 0, 0).is_err());
    }

    #[test]
    fn targets() {
        assert_eq!(ArtNetTarget::parse("auto").unwrap(), ArtNetTarget::auto());
        assert_eq!(ArtNetTarget::parse(" Broadcast ").unwrap(), ArtNetTarget::Broadcast);
        let target = ArtNetTarget::parse("auto, 10.0.0.5,10.0.0.5").unwrap();
        assert_eq!(target.as_text(), "auto,10.0.0.5");
        assert!(ArtNetTarget::parse("10.0.0.300").is_err());
        assert!(ArtNetTarget::parse("").is_err());
    }

    #[test]
    fn sacn_multicast_address() {
        let sacn = SacnOutput::new(300, 100, vec![]).unwrap();
        assert_eq!(sacn.multicast_address(), "239.255.1.44");
        assert!(SacnOutput::new(0, 100, vec![]).is_err());
        assert!(SacnOutput::new(1, 201, vec![]).is_err());
    }
}
