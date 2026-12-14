//! Sends DMX frames as sACN (E1.31) data packets via UDP: by multicast to the group of the universe, or by unicast
//! to manual addresses. Multicast goes out on the network interface of the universe – or not at all while it is
//! missing – and for universes on all networks on every interface with an IPv4 network: the operating system would
//! otherwise pick only the one of its default route, which a lighting network without a router is not. Every few
//! seconds the universes sent are announced by universe discovery; on close the receivers are told that the streams
//! end. Send errors are logged (rate limited) but never returned.

pub mod packet;

use std::collections::{BTreeMap, HashMap};
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lumen_application::health::LocalNetworks;
use lumen_application::output::{Counters, DmxOutput};
use lumen_domain::output::DmxFrame;
use lumen_domain::project::{SacnOutput, Universe, UniverseSpec};
use lumen_domain::time::{Clock, Instant};

pub const DEFAULT_PORT: u16 = 5568;
/// a universe not sent for this long is no longer announced or terminated (receivers drop it after 2.5 s)
const STREAM_TIMEOUT: Duration = Duration::from_millis(2_500);
/// E1.31 6.2.6: a terminated stream is announced three times
const TERMINATE_PACKETS: usize = 3;
/// key of the socket that leaves the interface choice to the operating system
const ANY_INTERFACE: &str = "";

/// Settings of the sACN output.
#[derive(Debug, Clone)]
pub struct SacnSettings {
    /// local address to send from, `0.0.0.0` for any interface
    pub bind_address: Ipv4Addr,
    /// destination UDP port, 5568 by the standard
    pub port: u16,
    /// shown by receivers and consoles, at most 63 bytes are sent
    pub source_name: String,
    /// identifies this source; must stay the same across restarts
    pub cid: [u8; 16],
    /// how often the universes sent are announced (E1.31: every 10 s)
    pub discovery_interval: Duration,
}

/// The last packet sent for an sACN universe.
#[derive(Clone)]
struct Stream {
    sacn: SacnOutput,
    network_interface: String,
    frame: DmxFrame,
    sequence: u8,
    sent_at: Instant,
}

impl Stream {
    fn is_recent(&self, now: Instant) -> bool {
        now.duration_since(self.sent_at) < STREAM_TIMEOUT
    }
}

struct State {
    /// by interface name, [`ANY_INTERFACE`] for universes on all networks
    sockets: HashMap<String, UdpSocket>,
    /// by sACN universe
    streams: BTreeMap<u16, Stream>,
    next_discovery: Option<Instant>,
    last_error_log: Option<std::time::Instant>,
}

pub struct SacnOutputPort {
    settings: SacnSettings,
    networks: Arc<dyn LocalNetworks>,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    packets_sent: AtomicU64,
    send_errors: AtomicU64,
}

impl SacnOutputPort {
    pub fn new(settings: SacnSettings, networks: Arc<dyn LocalNetworks>, clock: Arc<dyn Clock>) -> std::io::Result<Self> {
        let output = Self {
            settings,
            networks,
            clock,
            state: Mutex::new(State { sockets: HashMap::new(), streams: BTreeMap::new(), next_discovery: None, last_error_log: None }),
            packets_sent: AtomicU64::new(0),
            send_errors: AtomicU64::new(0),
        };
        {
            // fail early if the address cannot be bound
            let mut state = output.state();
            output.socket(&mut state, ANY_INTERFACE)?;
        }
        Ok(output)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn log_error(state: &mut State, message: impl FnOnce() -> String) {
        if state.last_error_log.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            state.last_error_log = Some(std::time::Instant::now());
            log::warn!("{}", message());
        }
    }

    /// The interface to send on, [`ANY_INTERFACE`] for all networks; none if the universe's interface is missing.
    fn network_interface(&self, state: &mut State, spec: &UniverseSpec) -> Option<String> {
        let Some(name) = &spec.network_interface else { return Some(ANY_INTERFACE.into()) };
        if !self.networks.networks().iter().any(|n| &n.interface_name == name) {
            Self::log_error(state, || {
                format!("Universe {} is not sent by sACN: network interface {name} is not available", spec.number)
            });
            return None;
        }
        Some(name.clone())
    }

    fn socket<'s>(&self, state: &'s mut State, interface: &str) -> std::io::Result<&'s UdpSocket> {
        if !state.sockets.contains_key(interface) {
            use socket2::{Domain, Protocol, Socket, Type};
            let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
            socket.bind(&SocketAddrV4::new(self.settings.bind_address, 0).into())?;
            socket.set_multicast_ttl_v4(16)?;
            if interface != ANY_INTERFACE {
                let address = self
                    .networks
                    .networks()
                    .into_iter()
                    .find(|n| n.interface_name == interface)
                    .and_then(|n| n.address.parse::<Ipv4Addr>().ok())
                    .ok_or_else(|| std::io::Error::other(format!("network interface {interface} not found")))?;
                socket.set_multicast_if_v4(&address)?;
            }
            state.sockets.insert(interface.to_string(), socket.into());
        }
        Ok(&state.sockets[interface])
    }

    fn send_packet(&self, state: &mut State, interface: &str, destination: Ipv4Addr, data: &[u8]) {
        let result = self.socket(state, interface).and_then(|s| s.send_to(data, SocketAddrV4::new(destination, self.settings.port)));
        match result {
            Ok(_) => {
                self.packets_sent.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => {
                self.send_errors.fetch_add(1, Ordering::Relaxed);
                if interface != ANY_INTERFACE {
                    // e.g. the adapter was unplugged and is back with a new address
                    state.sockets.remove(interface);
                }
                let on = if interface.is_empty() { String::new() } else { format!(" on {interface}") };
                Self::log_error(state, || format!("Sending sACN to {destination}{on} failed: {e}"));
            }
        }
    }

    /// The interface of a universe, or for one on all networks every interface with an IPv4 network (if any).
    fn multicast_interfaces(&self, interface: &str) -> Vec<String> {
        if interface != ANY_INTERFACE {
            return vec![interface.to_string()];
        }
        let mut all: Vec<String> = self.networks.networks().into_iter().map(|n| n.interface_name).collect();
        all.dedup();
        if all.is_empty() { vec![ANY_INTERFACE.to_string()] } else { all }
    }

    fn transmit(&self, state: &mut State, stream: &Stream, options: u8) {
        let sacn = &stream.sacn;
        let data = packet::data(
            &self.settings.cid,
            &self.settings.source_name,
            sacn.priority,
            stream.sequence,
            options,
            sacn.universe,
            &stream.frame,
        );
        if !sacn.multicast() {
            // unicast is routed by the operating system
            for ip in sacn.ip_addresses.iter().filter_map(|ip| ip.parse::<Ipv4Addr>().ok()) {
                self.send_packet(state, ANY_INTERFACE, ip, &data);
            }
            return;
        }
        let Ok(group) = sacn.multicast_address().parse::<Ipv4Addr>() else { return };
        for interface in self.multicast_interfaces(&stream.network_interface) {
            self.send_packet(state, &interface, group, &data);
        }
    }

    /// Universe discovery: per interface, the universes sent there recently.
    fn announce(&self, state: &mut State, now: Instant) {
        let mut by_interface: BTreeMap<String, Vec<u16>> = BTreeMap::new();
        for stream in state.streams.values().filter(|s| s.is_recent(now)) {
            for interface in self.multicast_interfaces(&stream.network_interface) {
                by_interface.entry(interface).or_default().push(stream.sacn.universe);
            }
        }
        for (interface, universes) in by_interface {
            for data in packet::discovery(&self.settings.cid, &self.settings.source_name, &universes) {
                self.send_packet(state, &interface, Ipv4Addr::from(packet::DISCOVERY_ADDRESS), &data);
            }
        }
    }

    /// Tells the receivers of the universes sent recently that this source stops, then closes the sockets.
    pub fn close(&self) {
        let now = self.clock.now();
        let mut state = self.state();
        let streams: Vec<Stream> = state.streams.values().filter(|s| s.is_recent(now)).cloned().collect();
        for mut stream in streams {
            for _ in 0..TERMINATE_PACKETS {
                stream.sequence = stream.sequence.wrapping_add(1);
                self.transmit(&mut state, &stream, packet::OPTION_TERMINATED);
            }
        }
        state.streams.clear();
        state.sockets.clear();
    }
}

impl DmxOutput for SacnOutputPort {
    fn send(&self, universe: &Universe, frame: &DmxFrame) {
        let spec = &universe.spec;
        if !spec.protocol.sends_sacn() {
            return;
        }
        let mut state = self.state();
        let Some(interface) = self.network_interface(&mut state, spec) else { return };
        let now = self.clock.now();
        let sequence = state.streams.get(&spec.sacn.universe).map(|s| s.sequence.wrapping_add(1)).unwrap_or(0);
        let stream = Stream { sacn: spec.sacn.clone(), network_interface: interface, frame: frame.clone(), sequence, sent_at: now };
        self.transmit(&mut state, &stream, 0);
        state.streams.insert(spec.sacn.universe, stream);
        if state.next_discovery.is_none_or(|next| now >= next) {
            state.next_discovery = Some(now + self.settings.discovery_interval);
            self.announce(&mut state, now);
        }
    }

    fn counters(&self) -> Counters {
        Counters {
            active: true,
            packets_sent: self.packets_sent.load(Ordering::Relaxed),
            send_errors: self.send_errors.load(Ordering::Relaxed),
        }
    }
}
