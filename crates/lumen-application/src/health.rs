//! Art-Net nodes found in the network, the nodes the active project needs, and the health of the light output.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use lumen_domain::project::{ArtNetNode, ArtNetTarget, ExpectedNode, LocalNetwork, Universe};
use lumen_domain::time::{Clock, Instant};

use crate::events::{StateEvents, StateTopic};
use crate::output::{Counters, DmxOutput, RenderLoop, RenderStats};
use crate::project::Projects;
use crate::store::Kind;
use crate::{AppError, AppResult};

/// Art-Net nodes known from discovery (ArtPoll), including nodes that went offline recently.
pub trait NodeDirectory: Send + Sync {
    fn nodes(&self) -> Vec<ArtNetNode>;
}

/// The IPv4 networks of the network interfaces of this computer that are up, without loopback.
pub trait LocalNetworks: Send + Sync {
    fn networks(&self) -> Vec<LocalNetwork>;
}

/// No discovery, no networks: Art-Net is off.
pub struct NoNetwork;

impl NodeDirectory for NoNetwork {
    fn nodes(&self) -> Vec<ArtNetNode> {
        vec![]
    }
}

impl LocalNetworks for NoNetwork {
    fn networks(&self) -> Vec<LocalNetwork> {
        vec![]
    }
}

/// A node with whether it answers and the interface of this computer in its network.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeStatus {
    pub node: ArtNetNode,
    pub online: bool,
    pub network_interface: Option<String>,
}

pub struct NodeService {
    directory: Arc<dyn NodeDirectory>,
    networks: Arc<dyn LocalNetworks>,
    clock: Arc<dyn Clock>,
}

impl NodeService {
    pub fn new(directory: Arc<dyn NodeDirectory>, networks: Arc<dyn LocalNetworks>, clock: Arc<dyn Clock>) -> Self {
        Self { directory, networks, clock }
    }

    /// Known nodes, online ones first, then by IP address.
    pub fn nodes(&self) -> Vec<NodeStatus> {
        let now = self.clock.now();
        let local = self.networks.networks();
        let mut nodes: Vec<NodeStatus> = self
            .directory
            .nodes()
            .into_iter()
            .map(|node| NodeStatus {
                online: node.is_online(now),
                network_interface: local.iter().find(|n| n.contains(&node.ip_address)).map(|n| n.interface_name.clone()),
                node,
            })
            .collect();
        nodes.sort_by(|a, b| {
            (!a.online, ip_key(&a.node.ip_address), a.node.bind_index).cmp(&(!b.online, ip_key(&b.node.ip_address), b.node.bind_index))
        });
        nodes
    }

    /// Networks of this computer a universe can be bound to, by interface name.
    pub fn networks(&self) -> Vec<LocalNetwork> {
        let mut networks = self.networks.networks();
        networks.sort_by(|a, b| a.interface_name.cmp(&b.interface_name));
        networks
    }
}

/// Sorts IP addresses as text, like the clients expect.
fn ip_key(ip: &str) -> String {
    ip.to_string()
}

/// Whether an expected node answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeState {
    /// answers ArtPoll
    Online,
    /// answered before, but not any more
    Offline,
    /// a manual IP address that never answered ArtPoll – whether it works cannot be checked
    Unchecked,
}

/// An expected node and whether it answers.
#[derive(Debug, Clone, PartialEq)]
pub struct NodeCheck {
    pub ip_address: String,
    /// short name the node reported, empty for manual addresses
    pub name: String,
    pub state: NodeState,
    /// numbers of the project's universes the node receives, as far as known
    pub universes: Vec<u32>,
    pub last_seen: Option<Instant>,
}

struct WatchState {
    project_id: Option<i64>,
    universes: Vec<Universe>,
    /// by IP address
    known: BTreeMap<String, ExpectedNode>,
    last: Vec<NodeCheck>,
}

/// Knows which Art-Net nodes the active project needs and checks whether they answer. A node is expected from the
/// moment it reports one of the project's universes in its ArtPollReply; that is saved, so it is also missed after
/// a restart. Manual IP addresses of the universes are watched too.
pub struct NodeWatchService {
    projects: Projects,
    directory: Arc<dyn NodeDirectory>,
    clock: Arc<dyn Clock>,
    state: Mutex<WatchState>,
}

impl NodeWatchService {
    pub fn new(
        projects: Projects,
        directory: Arc<dyn NodeDirectory>,
        clock: Arc<dyn Clock>,
        events: &StateEvents,
    ) -> Arc<Self> {
        let service = Arc::new(Self {
            projects,
            directory,
            clock,
            state: Mutex::new(WatchState { project_id: None, universes: vec![], known: BTreeMap::new(), last: vec![] }),
        });
        let weak: Weak<Self> = Arc::downgrade(&service);
        events.subscribe(move |topic| {
            if matches!(topic, StateTopic::Projects | StateTopic::Patch)
                && let Some(service) = weak.upgrade()
            {
                service.reload();
            }
        });
        service.reload();
        service
    }

    fn state(&self) -> std::sync::MutexGuard<'_, WatchState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn expected(&self, project_id: i64) -> AppResult<Vec<ExpectedNode>> {
        Ok(self.projects.db().doc(Kind::ExpectedNodes, project_id)?.unwrap_or_default())
    }

    /// Reads the active project, its universes sent by Art-Net (sACN has no ArtPoll) and its expected nodes.
    pub fn reload(&self) {
        let loaded = self.projects.active().and_then(|active| match active {
            Some(project) => {
                let universes: Vec<Universe> = self
                    .projects
                    .universes(project.id)?
                    .into_iter()
                    .filter(|u| u.spec.protocol.sends_art_net())
                    .collect();
                Ok((Some(project.id), universes, self.expected(project.id)?))
            }
            None => Ok((None, vec![], vec![])),
        });
        match loaded {
            Ok((project_id, universes, expected)) => {
                let mut state = self.state();
                state.project_id = project_id;
                state.universes = universes;
                state.known = expected.into_iter().map(|n| (n.ip_address.clone(), n)).collect();
            }
            Err(e) => log::warn!("The expected nodes could not be loaded: {e}"),
        }
    }

    /// Learns newly answering nodes and checks all expected ones; called every second while Art-Net is on.
    pub fn check(&self) -> Vec<NodeCheck> {
        let mut state = self.state();
        let Some(project_id) = state.project_id else {
            state.last = vec![];
            return vec![];
        };
        let now = self.clock.now();
        let found = self.directory.nodes();
        self.learn(&mut state, project_id, &found, now);
        let manual = manual_addresses(&state.universes);
        let mut result = Vec::new();
        for node in state.known.values() {
            let replies: Vec<&ArtNetNode> = found.iter().filter(|n| n.ip_address == node.ip_address).collect();
            let online = replies.iter().any(|n| n.is_online(now));
            result.push(NodeCheck {
                ip_address: node.ip_address.clone(),
                name: node.name.clone(),
                state: if online { NodeState::Online } else { NodeState::Offline },
                universes: universes_of(&state.universes, &node.ip_address, &replies),
                last_seen: replies.iter().map(|n| n.last_seen).max(),
            });
        }
        for ip in &manual {
            if state.known.contains_key(ip) {
                continue;
            }
            let replies: Vec<&ArtNetNode> = found.iter().filter(|n| &n.ip_address == ip).collect();
            let online = replies.iter().any(|n| n.is_online(now));
            result.push(NodeCheck {
                ip_address: ip.clone(),
                name: replies.first().map(|n| n.short_name.clone()).unwrap_or_default(),
                state: if online { NodeState::Online } else { NodeState::Unchecked },
                universes: universes_of(&state.universes, ip, &replies),
                last_seen: replies.iter().map(|n| n.last_seen).max(),
            });
        }
        result.sort_by(|a, b| a.ip_address.cmp(&b.ip_address));
        state.last = result.clone();
        result
    }

    /// Result of the last check.
    pub fn nodes(&self) -> Vec<NodeCheck> {
        self.state().last.clone()
    }

    /// Stops expecting a node, e.g. one that was removed from the rig. It is learned again when it answers.
    pub fn forget(&self, ip_address: &str) -> AppResult<()> {
        let mut state = self.state();
        let project_id = state.project_id.ok_or_else(|| AppError::conflict("There is no active project"))?;
        let mut expected = self.expected(project_id)?;
        expected.retain(|n| n.ip_address != ip_address);
        self.projects.db().put_doc(Kind::ExpectedNodes, project_id, &expected)?;
        state.known.remove(ip_address);
        let manual = manual_addresses(&state.universes);
        state.last.retain(|c| c.ip_address != ip_address || manual.contains(ip_address));
        Ok(())
    }

    /// Online nodes that output a universe of the project become expected; a changed name is updated.
    fn learn(&self, state: &mut WatchState, project_id: i64, found: &[ArtNetNode], now: Instant) {
        let ports: Vec<u16> = state.universes.iter().map(|u| u.spec.art_net.port_address()).collect();
        let mut changed = false;
        for node in found {
            if !node.is_online(now) || !node.port_addresses.iter().any(|p| ports.contains(p)) {
                continue;
            }
            let name = if node.short_name.trim().is_empty() { node.long_name.clone() } else { node.short_name.clone() };
            if state.known.get(&node.ip_address).is_none_or(|previous| previous.name != name) {
                state.known.insert(node.ip_address.clone(), ExpectedNode { ip_address: node.ip_address.clone(), name });
                changed = true;
            }
        }
        if changed {
            let expected: Vec<ExpectedNode> = state.known.values().cloned().collect();
            if let Err(e) = self.projects.db().put_doc(Kind::ExpectedNodes, project_id, &expected) {
                log::warn!("The expected nodes could not be saved: {e}");
            }
        }
    }
}

fn manual_addresses(universes: &[Universe]) -> BTreeSet<String> {
    universes
        .iter()
        .flat_map(|u| match &u.spec.target {
            ArtNetTarget::Unicast { ip_addresses, .. } => ip_addresses.clone(),
            ArtNetTarget::Broadcast => vec![],
        })
        .collect()
}

/// Universes the node reported (as far as still known) plus those that list its IP address.
fn universes_of(universes: &[Universe], ip: &str, replies: &[&ArtNetNode]) -> Vec<u32> {
    let ports: Vec<u16> = replies.iter().flat_map(|n| n.port_addresses.iter().copied()).collect();
    let mut numbers: Vec<u32> = universes
        .iter()
        .filter(|u| {
            ports.contains(&u.spec.art_net.port_address())
                || matches!(&u.spec.target, ArtNetTarget::Unicast { ip_addresses, .. } if ip_addresses.iter().any(|a| a == ip))
        })
        .map(|u| u.spec.number)
        .collect();
    numbers.sort_unstable();
    numbers
}

/// How bad a health problem is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HealthLevel {
    Ok,
    Warning,
    Error,
}

/// Whether the light output works, measured over the last second.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputHealth {
    /// worst of all problems
    pub level: HealthLevel,
    /// readable descriptions, empty when everything works
    pub problems: Vec<String>,
    pub render_rate_hz: f64,
    pub target_rate_hz: u32,
    pub render_errors: u64,
    pub last_render_error: Option<String>,
    pub watchdog_restarts: u32,
    /// whether packets are sent into the network at all, by Art-Net or sACN
    pub art_net_active: bool,
    pub packets_per_second: f64,
    pub send_errors_per_second: f64,
    pub universes: usize,
    /// the nodes the project expects, empty while Art-Net is off
    pub nodes: Vec<NodeCheck>,
}

impl OutputHealth {
    pub fn unknown() -> Self {
        Self {
            level: HealthLevel::Ok,
            problems: vec![],
            render_rate_hz: 0.0,
            target_rate_hz: 0,
            render_errors: 0,
            last_render_error: None,
            watchdog_restarts: 0,
            art_net_active: false,
            packets_per_second: 0.0,
            send_errors_per_second: 0.0,
            universes: 0,
            nodes: vec![],
        }
    }
}

/// A render loop without a completed tick for this long is restarted.
pub const STALL_LIMIT: Duration = Duration::from_secs(2);

struct Sample {
    at: std::time::Instant,
    stats: RenderStats,
    counters: Counters,
}

/// Watches the light output once per second: restarts a stalled render loop (watchdog), measures render and packet
/// rates, checks the nodes of the project and publishes the result to all clients.
pub struct OutputHealthService {
    render_loop: Arc<RenderLoop>,
    output: Arc<dyn DmxOutput>,
    universes: Box<dyn Fn() -> usize + Send + Sync>,
    nodes: Box<dyn Fn() -> Vec<NodeCheck> + Send + Sync>,
    events: Arc<StateEvents>,
    previous: Mutex<Option<Sample>>,
    health: Mutex<OutputHealth>,
    running: std::sync::atomic::AtomicBool,
}

impl OutputHealthService {
    /// `universes`: number of universes of the active project; `nodes`: checks the nodes the project expects
    /// (asked only while Art-Net is on).
    pub fn new(
        render_loop: Arc<RenderLoop>,
        output: Arc<dyn DmxOutput>,
        universes: Box<dyn Fn() -> usize + Send + Sync>,
        nodes: Box<dyn Fn() -> Vec<NodeCheck> + Send + Sync>,
        events: Arc<StateEvents>,
    ) -> Arc<Self> {
        Arc::new(Self {
            render_loop,
            output,
            universes,
            nodes,
            events,
            previous: Mutex::new(None),
            health: Mutex::new(OutputHealth::unknown()),
            running: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Samples every second on a thread of its own.
    pub fn start(self: &Arc<Self>) {
        if self.running.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        let weak = Arc::downgrade(self);
        std::thread::Builder::new()
            .name("lumen-output-watchdog".into())
            .spawn(move || {
                loop {
                    std::thread::sleep(Duration::from_secs(1));
                    let Some(service) = weak.upgrade() else { break };
                    if !service.running.load(std::sync::atomic::Ordering::SeqCst) {
                        break;
                    }
                    service.sample();
                }
            })
            .expect("watchdog thread could not be started");
    }

    pub fn stop(&self) {
        self.running.store(false, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn health(&self) -> OutputHealth {
        self.health.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Takes a measurement; called every second.
    pub fn sample(&self) {
        self.render_loop.restart_if_stalled(STALL_LIMIT);
        let current = Sample { at: std::time::Instant::now(), stats: self.render_loop.stats(), counters: self.output.counters() };
        let mut previous = self.previous.lock().unwrap_or_else(|e| e.into_inner());
        let mut publish = false;
        if let Some(before) = previous.as_ref()
            && current.at > before.at
        {
            let checked = if current.counters.active {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.nodes)())).unwrap_or_else(|_| {
                    log::warn!("Checking the Art-Net nodes failed");
                    vec![]
                })
            } else {
                vec![]
            };
            *self.health.lock().unwrap_or_else(|e| e.into_inner()) = evaluate(before, &current, (self.universes)(), checked);
            publish = true;
        }
        *previous = Some(current);
        drop(previous);
        if publish {
            self.events.publish(StateTopic::Health);
        }
    }
}

fn evaluate(from: &Sample, to: &Sample, universes: usize, nodes: Vec<NodeCheck>) -> OutputHealth {
    let seconds = (to.at - from.at).as_secs_f64();
    let render_rate = (to.stats.ticks.saturating_sub(from.stats.ticks)) as f64 / seconds;
    let new_errors = to.stats.errors.saturating_sub(from.stats.errors);
    let packet_rate = (to.counters.packets_sent.saturating_sub(from.counters.packets_sent)) as f64 / seconds;
    let send_error_rate = (to.counters.send_errors.saturating_sub(from.counters.send_errors)) as f64 / seconds;
    let mut level = HealthLevel::Ok;
    let mut problems = Vec::new();
    if !to.stats.running || to.stats.last_tick_age >= STALL_LIMIT {
        level = HealthLevel::Error;
        problems.push("The render loop is not running – the light does not change".to_string());
    } else if render_rate < f64::from(to.stats.rate_hz) * 0.75 {
        level = HealthLevel::Warning;
        problems.push(format!("The render loop is slow ({render_rate:.0} of {} frames per second)", to.stats.rate_hz));
    }
    if to.stats.restarts > from.stats.restarts {
        level = HealthLevel::Error;
        problems.push("The render loop hung and was restarted".to_string());
    }
    if new_errors > 0 {
        level = level.max(HealthLevel::Warning);
        problems.push(format!(
            "Rendering failed {new_errors} times: {}",
            to.stats.last_error.clone().unwrap_or_else(|| "unknown error".into())
        ));
    }
    if to.counters.active {
        if send_error_rate > 0.0 {
            level = level.max(HealthLevel::Warning);
            problems.push("DMX packets cannot be sent (network unavailable?)".to_string());
        } else if universes > 0 && packet_rate == 0.0 {
            level = level.max(HealthLevel::Warning);
            problems.push("No DMX packets are sent – no Art-Net node found for any universe".to_string());
        }
        for node in nodes.iter().filter(|n| n.state == NodeState::Offline) {
            level = level.max(HealthLevel::Warning);
            problems.push(missing(node));
        }
    }
    OutputHealth {
        level,
        problems,
        render_rate_hz: round(render_rate),
        target_rate_hz: to.stats.rate_hz,
        render_errors: to.stats.errors,
        last_render_error: to.stats.last_error.clone(),
        watchdog_restarts: to.stats.restarts,
        art_net_active: to.counters.active,
        packets_per_second: round(packet_rate),
        send_errors_per_second: round(send_error_rate),
        universes,
        nodes,
    }
}

/// e.g. "Node ESP dimmer (192.168.0.150) does not answer – universe 1 may stay dark"
pub fn missing(node: &NodeCheck) -> String {
    let name = if node.name.trim().is_empty() {
        node.ip_address.clone()
    } else {
        format!("{} ({})", node.name, node.ip_address)
    };
    if node.universes.is_empty() {
        return format!("Node {name} does not answer");
    }
    let list: Vec<String> = node.universes.iter().map(u32::to_string).collect();
    format!(
        "Node {name} does not answer – {} {} may stay dark",
        if node.universes.len() == 1 { "universe" } else { "universes" },
        list.join(", ")
    )
}

fn round(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}
