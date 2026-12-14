//! Art-Net: sends DMX frames as ArtDmx packets, finds nodes with ArtPoll and knows the IPv4 networks of this
//! computer.

pub mod packets;

use std::collections::{BTreeSet, HashMap};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use lumen_application::health::{LocalNetworks, NodeDirectory};
use lumen_application::output::{Counters, DmxOutput};
use lumen_domain::output::DmxFrame;
use lumen_domain::project::{ArtNetNode, ArtNetTarget, LocalNetwork, Universe, UniverseSpec};
use lumen_domain::time::{Clock, Instant};

pub const DEFAULT_PORT: u16 = 6454;

/// Network settings of the Art-Net output and discovery.
#[derive(Debug, Clone)]
pub struct ArtNetSettings {
    /// local address to send from and listen on, `0.0.0.0` for any interface
    pub bind_address: Ipv4Addr,
    /// destination UDP port of nodes, 6454 by the Art-Net standard
    pub port: u16,
    /// destination for broadcast universes and ArtPoll, e.g. `2.255.255.255` or the lighting network's broadcast
    pub broadcast_address: Ipv4Addr,
    /// local port for ArtPollReply – nodes always answer to 6454
    pub listen_port: u16,
    /// how often ArtPoll is sent to discover nodes
    pub poll_interval: Duration,
}

impl Default for ArtNetSettings {
    fn default() -> Self {
        Self {
            bind_address: Ipv4Addr::UNSPECIFIED,
            port: DEFAULT_PORT,
            broadcast_address: Ipv4Addr::new(255, 255, 255, 255),
            listen_port: DEFAULT_PORT,
            poll_interval: Duration::from_secs(3),
        }
    }
}

/// Logs at most one message per interval, so a missing network does not flood the log.
pub struct RateLimitedLog {
    last: Mutex<Option<std::time::Instant>>,
    interval: Duration,
}

impl RateLimitedLog {
    pub fn new(interval: Duration) -> Self {
        Self { last: Mutex::new(None), interval }
    }

    pub fn warn(&self, message: impl FnOnce() -> String) {
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_none_or(|t| t.elapsed() > self.interval) {
            *last = Some(std::time::Instant::now());
            log::warn!("{}", message());
        }
    }
}

/// The IPv4 networks of this computer's interfaces that are up – without loopback and VPN tunnels. Read again at
/// most every [`SystemNetworks::REFRESH`], so a plugged-in USB adapter shows up within seconds while the render
/// loop can ask every frame.
pub struct SystemNetworks {
    state: Mutex<(Vec<LocalNetwork>, Option<std::time::Instant>)>,
}

impl SystemNetworks {
    pub const REFRESH: Duration = Duration::from_secs(3);

    pub fn new() -> Self {
        Self { state: Mutex::new((vec![], None)) }
    }

    fn scan() -> Vec<LocalNetwork> {
        let interfaces = match if_addrs::get_if_addrs() {
            Ok(interfaces) => interfaces,
            Err(e) => {
                log::warn!("Cannot read the network interfaces: {e}");
                return vec![];
            }
        };
        let tunnel = |name: &str| ["utun", "ppp", "ipsec", "tun", "tap", "gif", "stf"].iter().any(|p| name.starts_with(p));
        interfaces
            .into_iter()
            .filter(|i| !i.is_loopback() && !tunnel(&i.name))
            .filter_map(|i| match i.addr {
                if_addrs::IfAddr::V4(v4) => {
                    let prefix = u32::from(v4.netmask).count_ones();
                    LocalNetwork::new(&i.name, &v4.ip.to_string(), prefix).ok()
                }
                if_addrs::IfAddr::V6(_) => None,
            })
            .collect()
    }
}

impl Default for SystemNetworks {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalNetworks for SystemNetworks {
    fn networks(&self) -> Vec<LocalNetwork> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.1.is_none_or(|t| t.elapsed() >= Self::REFRESH) {
            state.0 = Self::scan();
            state.1 = Some(std::time::Instant::now());
        }
        state.0.clone()
    }
}

fn parse_ip(ip: &str) -> Option<Ipv4Addr> {
    ip.parse().ok()
}

/// Sends DMX frames as ArtDmx packets via UDP: by unicast to discovered and/or manually configured nodes, or by
/// broadcast. A universe bound to a network interface uses that network's directed broadcast and only the
/// discovered nodes in it. Send errors are logged (rate limited) but never returned, so a missing network does not
/// stop the render loop.
pub struct ArtNetOutput {
    settings: ArtNetSettings,
    nodes: Arc<dyn NodeDirectory>,
    networks: Arc<dyn LocalNetworks>,
    clock: Arc<dyn Clock>,
    socket: UdpSocket,
    sequences: Mutex<HashMap<u16, u8>>,
    packets_sent: AtomicU64,
    send_errors: AtomicU64,
    errors: RateLimitedLog,
}

impl ArtNetOutput {
    pub fn new(
        settings: ArtNetSettings,
        nodes: Arc<dyn NodeDirectory>,
        networks: Arc<dyn LocalNetworks>,
        clock: Arc<dyn Clock>,
    ) -> std::io::Result<Self> {
        let socket = UdpSocket::bind(SocketAddrV4::new(settings.bind_address, 0))?;
        socket.set_broadcast(true)?;
        Ok(Self {
            settings,
            nodes,
            networks,
            clock,
            socket,
            sequences: Mutex::new(HashMap::new()),
            packets_sent: AtomicU64::new(0),
            send_errors: AtomicU64::new(0),
            errors: RateLimitedLog::new(Duration::from_secs(10)),
        })
    }

    /// IP addresses (or the broadcast address) a universe is sent to; none if its network interface is missing,
    /// e.g. the USB adapter was unplugged – the packets would otherwise end up in another network.
    pub fn destinations(&self, universe: &UniverseSpec) -> BTreeSet<String> {
        let network = match &universe.network_interface {
            None => None,
            Some(name) => match self.networks.networks().into_iter().find(|n| &n.interface_name == name) {
                Some(network) => Some(network),
                None => {
                    self.errors.warn(|| {
                        format!("Universe {} is not sent: network interface {name} is not available", universe.number)
                    });
                    return BTreeSet::new();
                }
            },
        };
        let port_address = universe.art_net.port_address();
        match &universe.target {
            ArtNetTarget::Broadcast => BTreeSet::from([network
                .map(|n| n.broadcast_address())
                .unwrap_or_else(|| self.settings.broadcast_address.to_string())]),
            ArtNetTarget::Unicast { discovered, ip_addresses } => {
                let mut result = BTreeSet::new();
                if *discovered {
                    let now = self.clock.now();
                    for node in self.nodes.nodes() {
                        if node.is_online(now)
                            && node.outputs(port_address)
                            && network.as_ref().is_none_or(|n| n.contains(&node.ip_address))
                        {
                            result.insert(node.ip_address);
                        }
                    }
                }
                result.extend(ip_addresses.iter().cloned());
                result
            }
        }
    }

    fn next_sequence(&self, port_address: u16) -> u8 {
        // 1–255, 0 would disable sequencing on the receiver
        let mut sequences = self.sequences.lock().unwrap_or_else(|e| e.into_inner());
        let sequence = sequences.entry(port_address).or_insert(0);
        *sequence = *sequence % 255 + 1;
        *sequence
    }
}

impl DmxOutput for ArtNetOutput {
    fn send(&self, universe: &Universe, frame: &DmxFrame) {
        let spec = &universe.spec;
        if !spec.protocol.sends_art_net() {
            return;
        }
        let destinations = self.destinations(spec);
        if destinations.is_empty() {
            return;
        }
        let port_address = spec.art_net.port_address();
        let data = packets::dmx(self.next_sequence(port_address), port_address, frame);
        for destination in destinations {
            let Some(ip) = parse_ip(&destination) else { continue };
            match self.socket.send_to(&data, SocketAddrV4::new(ip, self.settings.port)) {
                Ok(_) => {
                    self.packets_sent.fetch_add(1, Ordering::Relaxed);
                }
                Err(e) => {
                    self.send_errors.fetch_add(1, Ordering::Relaxed);
                    self.errors.warn(|| format!("Sending Art-Net to {destination} failed: {e}"));
                }
            }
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

/// Offline nodes are forgotten after this time.
const FORGET_AFTER: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
struct Known {
    /// by "ip#bindIndex"
    nodes: HashMap<String, ArtNetNode>,
    online: BTreeSet<String>,
}

/// Finds Art-Net nodes: sends ArtPoll periodically – to the configured broadcast address and to the directed
/// broadcast of every local network – and collects the ArtPollReply packets. Nodes answer to UDP port 6454 of the
/// polling controller, so this listens there (shared with other Art-Net software via SO_REUSEADDR/SO_REUSEPORT).
/// If the port cannot be opened, discovery stays empty and the rest of Lumen keeps working.
pub struct ArtNetDiscovery {
    settings: ArtNetSettings,
    networks: Arc<dyn LocalNetworks>,
    clock: Arc<dyn Clock>,
    on_change: Box<dyn Fn() + Send + Sync>,
    known: Mutex<Known>,
    running: AtomicBool,
}

impl ArtNetDiscovery {
    /// `on_change`: called when a node appears, changes or goes offline.
    pub fn new(
        settings: ArtNetSettings,
        networks: Arc<dyn LocalNetworks>,
        clock: Arc<dyn Clock>,
        on_change: Box<dyn Fn() + Send + Sync>,
    ) -> Arc<Self> {
        Arc::new(Self { settings, networks, clock, on_change, known: Mutex::new(Known::default()), running: AtomicBool::new(false) })
    }

    fn open(&self) -> std::io::Result<UdpSocket> {
        use socket2::{Domain, Protocol, Socket, Type};
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        #[cfg(unix)]
        socket.set_reuse_port(true)?;
        socket.set_broadcast(true)?;
        socket.bind(&SocketAddr::V4(SocketAddrV4::new(self.settings.bind_address, self.settings.listen_port)).into())?;
        let socket: UdpSocket = socket.into();
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        Ok(socket)
    }

    pub fn start(self: &Arc<Self>) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let socket = match self.open() {
            Ok(socket) => Arc::new(socket),
            Err(e) => {
                log::warn!("Art-Net discovery disabled, cannot listen on port {}: {e}", self.settings.listen_port);
                self.running.store(false, Ordering::SeqCst);
                return;
            }
        };
        let receiver = Arc::downgrade(self);
        let receive_socket = socket.clone();
        std::thread::Builder::new()
            .name("lumen-artnet-receive".into())
            .spawn(move || {
                let mut buffer = [0u8; 1024];
                loop {
                    let Some(discovery) = receiver.upgrade() else { break };
                    if !discovery.running.load(Ordering::SeqCst) {
                        break;
                    }
                    match receive_socket.recv_from(&mut buffer) {
                        Ok((length, SocketAddr::V4(from))) => {
                            let now = discovery.clock.now();
                            if let Some(node) = packets::parse_reply(&buffer[..length], &from.ip().to_string(), now) {
                                discovery.register(node);
                            }
                        }
                        Ok(_) => {}
                        Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                        Err(e) => log::debug!("Ignoring Art-Net packet: {e}"),
                    }
                }
            })
            .expect("Art-Net receive thread could not be started");
        let poller = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("lumen-artnet-poll".into())
            .spawn(move || {
                loop {
                    let Some(discovery) = poller.upgrade() else { break };
                    if !discovery.running.load(Ordering::SeqCst) {
                        break;
                    }
                    discovery.poll_tick(&socket);
                    let interval = discovery.settings.poll_interval;
                    drop(discovery);
                    std::thread::sleep(interval);
                }
            })
            .expect("Art-Net poll thread could not be started");
    }

    pub fn stop(&self) {
        self.running.store(false, Ordering::SeqCst);
    }

    /// The configured broadcast address and the directed broadcast of every local network.
    pub fn poll_addresses(&self) -> BTreeSet<String> {
        let mut result = BTreeSet::from([self.settings.broadcast_address.to_string()]);
        result.extend(self.networks.networks().iter().map(LocalNetwork::broadcast_address));
        result
    }

    fn poll_tick(&self, socket: &UdpSocket) {
        let packet = packets::poll();
        for address in self.poll_addresses() {
            let Some(ip) = parse_ip(&address) else { continue };
            if let Err(e) = socket.send_to(&packet, SocketAddrV4::new(ip, self.settings.port)) {
                log::debug!("Sending ArtPoll to {address} failed: {e}");
            }
        }
        self.expire(self.clock.now());
    }

    /// Marks nodes offline that stopped answering and forgets long gone ones.
    fn expire(&self, now: Instant) {
        let changed = {
            let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
            let before = (known.nodes.len(), known.online.len());
            known.nodes.retain(|_, node| node.is_online(now) || now.duration_since(node.last_seen) <= FORGET_AFTER);
            let still_online: BTreeSet<String> =
                known.nodes.iter().filter(|(_, n)| n.is_online(now)).map(|(k, _)| k.clone()).collect();
            known.online.retain(|k| still_online.contains(k));
            before != (known.nodes.len(), known.online.len())
        };
        if changed {
            self.notify();
        }
    }

    fn register(&self, node: ArtNetNode) {
        let key = format!("{}#{}", node.ip_address, node.bind_index);
        let changed = {
            let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
            let came_online = known.online.insert(key.clone());
            let previous = known.nodes.insert(key, node.clone());
            if previous.is_none() {
                log::info!(
                    "Found Art-Net node {} at {}, universes {:?}",
                    node.short_name,
                    node.ip_address,
                    node.port_addresses
                );
            }
            came_online || previous.is_none_or(|p| !p.same_as(&node))
        };
        if changed {
            self.notify();
        }
    }

    fn notify(&self) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.on_change)())).is_err() {
            log::warn!("Node change listener failed");
        }
    }
}

impl NodeDirectory for ArtNetDiscovery {
    fn nodes(&self) -> Vec<ArtNetNode> {
        self.known.lock().unwrap_or_else(|e| e.into_inner()).nodes.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_domain::project::{ArtNetAddress, OutputProtocol, SacnOutput};
    use lumen_domain::time::ManualClock;

    struct Fixed(Vec<LocalNetwork>);
    impl LocalNetworks for Fixed {
        fn networks(&self) -> Vec<LocalNetwork> {
            self.0.clone()
        }
    }
    struct Nodes(Vec<ArtNetNode>);
    impl NodeDirectory for Nodes {
        fn nodes(&self) -> Vec<ArtNetNode> {
            self.0.clone()
        }
    }

    fn spec(target: ArtNetTarget, interface: Option<&str>) -> UniverseSpec {
        UniverseSpec::new(1, None, ArtNetAddress::new(0, 0, 1).unwrap(), target, interface, OutputProtocol::ArtNet, SacnOutput::for_universe(1))
            .unwrap()
    }

    #[test]
    fn destinations_follow_target_and_interface() {
        let now = Instant::from_millis(1_000);
        let node = packets::parse_reply(&packets::tests::esp_reply([192, 168, 0, 150]), "x", now).unwrap();
        let networks = Arc::new(Fixed(vec![LocalNetwork::new("en7", "192.168.0.2", 24).unwrap()]));
        let output = ArtNetOutput::new(
            ArtNetSettings { bind_address: Ipv4Addr::LOCALHOST, ..ArtNetSettings::default() },
            Arc::new(Nodes(vec![node])),
            networks,
            Arc::new(ManualClock::new(now)),
        )
        .unwrap();
        let broadcast = output.destinations(&spec(ArtNetTarget::Broadcast, Some("en7")));
        assert_eq!(broadcast, BTreeSet::from(["192.168.0.255".to_string()]));
        let unicast = output.destinations(&spec(ArtNetTarget::unicast(true, vec!["10.0.0.9".into()]).unwrap(), None));
        assert_eq!(unicast, BTreeSet::from(["10.0.0.9".to_string(), "192.168.0.150".to_string()]));
        assert!(output.destinations(&spec(ArtNetTarget::Broadcast, Some("en9"))).is_empty());
    }
}
