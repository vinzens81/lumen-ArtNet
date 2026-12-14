//! The live connection `/ws`: state changes are pushed to every client (at most every 33 ms, collected per topic),
//! subscribed streams (output values, DMX frames, composition previews) every 100 ms when they changed, and fast
//! controls (programmer, master, keys, faders, party) come in as commands.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use lumen_application::error::AppError;
use lumen_application::events::StateTopic;
use lumen_domain::output::DmxFrame;
use lumen_domain::party::{PartyPlace, PartyPoint};

use crate::json::{preset_refs_json, value_map_json, values_from_json};
use crate::party::PartyResponse;
use crate::playback::PlaybackResponse;
use crate::session::{is_unlocked, SessionId};
use crate::system::HealthResponse;
use crate::{AppState, Services};

const FLUSH_INTERVAL: Duration = Duration::from_millis(33);
const STREAM_INTERVAL: Duration = Duration::from_millis(100);
/// Messages waiting for a slow client; more are dropped for it.
const QUEUE_LIMIT: usize = 256;
/// Topics a client gets right after connecting.
const INITIAL: [StateTopic; 6] =
    [StateTopic::Programmer, StateTopic::Output, StateTopic::Playback, StateTopic::Mode, StateTopic::Party, StateTopic::Health];

pub fn routes() -> Router<AppState> {
    Router::new().route("/ws", get(upgrade))
}

struct Client {
    sender: mpsc::Sender<String>,
    session: SessionId,
    topics: BTreeSet<String>,
    last_sent: HashMap<String, String>,
}

/// The connected clients and the state changes not sent yet.
#[derive(Default)]
pub struct Live {
    clients: Mutex<HashMap<u64, Client>>,
    dirty: Mutex<HashSet<StateTopic>>,
    next_id: AtomicU64,
    started: AtomicBool,
}

impl Live {
    /// Listens to the state events of the services; the timers start with the first client.
    pub fn new(services: &Services) -> Arc<Self> {
        let live = Arc::new(Self::default());
        let weak = Arc::downgrade(&live);
        services.events.subscribe(move |topic| {
            if let Some(live) = weak.upgrade() {
                live.dirty.lock().unwrap_or_else(|e| e.into_inner()).insert(topic);
            }
        });
        live
    }

    fn start(self: &Arc<Self>, services: Arc<Services>) {
        if self.started.swap(true, Ordering::SeqCst) {
            return;
        }
        self.dirty.lock().unwrap_or_else(|e| e.into_inner()).clear();
        let weak = Arc::downgrade(self);
        let flusher = services.clone();
        tokio::spawn(repeat(weak.clone(), FLUSH_INTERVAL, move |live| live.flush(&flusher)));
        tokio::spawn(repeat(weak, STREAM_INTERVAL, move |live| live.stream(&services)));
    }

    fn clients(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Client>> {
        self.clients.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn flush(&self, services: &Services) {
        let topics: Vec<StateTopic> = {
            let mut dirty = self.dirty.lock().unwrap_or_else(|e| e.into_inner());
            dirty.drain().collect()
        };
        if topics.is_empty() || self.clients().is_empty() {
            return;
        }
        let texts: Vec<String> = topics.into_iter().map(|topic| message(services, topic).to_string()).collect();
        for client in self.clients().values() {
            for text in &texts {
                let _ = client.sender.try_send(text.clone());
            }
        }
    }

    fn stream(&self, services: &Services) {
        let wanted: BTreeSet<String> = self.clients().values().flat_map(|c| c.topics.iter().cloned()).collect();
        if wanted.is_empty() {
            return;
        }
        let texts: HashMap<String, String> =
            wanted.into_iter().filter_map(|topic| stream_message(services, &topic).map(|m| (topic, m.to_string()))).collect();
        for client in self.clients().values_mut() {
            for topic in &client.topics {
                if let Some(text) = texts.get(topic)
                    && client.last_sent.get(topic) != Some(text)
                    && client.sender.try_send(text.clone()).is_ok()
                {
                    client.last_sent.insert(topic.clone(), text.clone());
                }
            }
        }
    }

    fn subscribe(&self, id: u64, topics: Option<Vec<String>>) -> Result<(), String> {
        let mut valid = BTreeSet::new();
        for topic in topics.unwrap_or_default() {
            let numbered = |prefix: &str, digits: usize| {
                topic.strip_prefix(prefix).is_some_and(|n| (1..=digits).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit()))
            };
            if topic != "output" && !numbered("dmx:", 4) && !numbered("preview:", 18) {
                return Err(format!("Unknown live topic '{topic}'"));
            }
            valid.insert(topic);
        }
        if let Some(client) = self.clients().get_mut(&id) {
            client.topics = valid;
            client.last_sent.clear();
        }
        Ok(())
    }
}

async fn repeat(live: Weak<Live>, interval: Duration, tick: impl Fn(&Live) + Send + Sync + 'static) {
    let tick = Arc::new(tick);
    let mut timer = tokio::time::interval(interval);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        timer.tick().await;
        let Some(live) = live.upgrade() else { return };
        let tick = tick.clone();
        // the services take locks and may render; keep that off the async workers
        if tokio::task::spawn_blocking(move || tick(&live)).await.is_err() {
            log::warn!("Live update failed");
        }
    }
}

fn message(services: &Services, topic: StateTopic) -> Value {
    match topic {
        StateTopic::Programmer => json!({
            "type": "programmer",
            "values": value_map_json(&services.output.programmer_values()),
            "presets": preset_refs_json(&services.output.programmer_presets()),
        }),
        StateTopic::Output => {
            let master = services.output.master();
            json!({ "type": "master", "level": master.level, "blackout": master.blackout })
        }
        StateTopic::Playback => json!({ "type": "playback", "status": PlaybackResponse::from(&services.playback.status()) }),
        StateTopic::Mode => json!({ "type": "mode", "mode": services.output.mode().id() }),
        StateTopic::Party => json!({ "type": "party", "status": PartyResponse::from(&services.party.status()) }),
        StateTopic::Health => json!({ "type": "health", "health": HealthResponse::from(&services.health.health()) }),
        StateTopic::Patch => json!({ "type": "patch" }),
        StateTopic::Scenes => json!({ "type": "scenes" }),
        StateTopic::Looks => json!({ "type": "looks" }),
        StateTopic::Nodes => json!({ "type": "nodes" }),
        StateTopic::Projects => json!({ "type": "projects" }),
        StateTopic::Access => json!({ "type": "access" }),
        StateTopic::Library => json!({ "type": "library" }),
        StateTopic::Compositions | StateTopic::StagePreview => json!({ "type": "compositions" }),
        StateTopic::PartyMatrix => json!({ "type": "partyMatrix" }),
        StateTopic::Presets => json!({ "type": "presets" }),
        StateTopic::Faders => json!({ "type": "faders" }),
        StateTopic::Moves => json!({ "type": "moves" }),
    }
}

fn stream_message(services: &Services, topic: &str) -> Option<Value> {
    if topic == "output" {
        return Some(json!({ "type": "output", "values": value_map_json(&services.output.output_values()) }));
    }
    if let Some(universe) = topic.strip_prefix("dmx:") {
        let universe: u32 = universe.parse().ok()?;
        let frame = services.output.last_frame(universe)?;
        let values: Vec<u8> = (1..=DmxFrame::SIZE).map(|channel| frame.get(channel)).collect();
        return Some(json!({ "type": "dmx", "universe": universe, "values": values }));
    }
    let composition_id: i64 = topic.strip_prefix("preview:")?.parse().ok()?;
    let values = services.preview.preview_values(composition_id).ok()?;
    Some(json!({ "type": "preview", "compositionId": composition_id, "values": value_map_json(&values) }))
}

/// Same origin is always allowed; localhost and 127.0.0.1 on any port cover the Vite dev server.
fn origin_allowed(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) else { return true };
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let Some(rest) = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")) else { return false };
    if rest == host {
        return true;
    }
    let name = rest.rsplit_once(':').map_or(rest, |(name, port)| if port.chars().all(|c| c.is_ascii_digit()) { name } else { rest });
    origin.starts_with("http://") && matches!(name, "localhost" | "127.0.0.1")
}

async fn upgrade(State(state): State<AppState>, session: SessionId, headers: HeaderMap, socket: WebSocketUpgrade) -> Response {
    if !origin_allowed(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    socket.on_upgrade(move |socket| connected(state, session, socket))
}

async fn connected(state: AppState, session: SessionId, socket: WebSocket) {
    let live = state.live.clone();
    live.start(state.services.clone());
    let (sender, mut queue) = mpsc::channel::<String>(QUEUE_LIMIT);
    let id = live.next_id.fetch_add(1, Ordering::Relaxed);
    for topic in INITIAL {
        let _ = sender.try_send(message(&state.services, topic).to_string());
    }
    live.clients().insert(id, Client { sender: sender.clone(), session, topics: BTreeSet::new(), last_sent: HashMap::new() });

    let (mut outgoing, mut incoming) = socket.split();
    let writer = tokio::spawn(async move {
        while let Some(text) = queue.recv().await {
            let send = outgoing.send(Message::Text(text.into()));
            match tokio::time::timeout(Duration::from_secs(2), send).await {
                Ok(Ok(())) => {}
                _ => break,
            }
        }
    });
    while let Some(Ok(message)) = incoming.next().await {
        match message {
            Message::Text(text) => {
                let state = state.clone();
                let result = tokio::task::spawn_blocking(move || command(&state, id, text.as_str())).await;
                if let Ok(Err(error)) = result {
                    let _ = sender.try_send(json!({ "type": "error", "message": error }).to_string());
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    live.clients().remove(&id);
    writer.abort();
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Command {
    #[serde(rename = "type")]
    kind: Option<String>,
    fixture_ids: Option<Vec<i64>>,
    values: Option<HashMap<String, Option<f64>>>,
    level: Option<f64>,
    active: Option<bool>,
    topics: Option<Vec<String>>,
    slot: Option<u32>,
    scene_id: Option<i64>,
    line: Option<u32>,
    section: Option<usize>,
    page: Option<u32>,
    row: Option<u32>,
    column: Option<u32>,
    x: Option<f64>,
    y: Option<f64>,
}

fn text(error: AppError) -> String {
    match error {
        AppError::Invalid(errors) => errors.join("; "),
        other => other.message(),
    }
}

fn command(state: &AppState, client: u64, payload: &str) -> Result<(), String> {
    let command: Command = serde_json::from_str(payload).map_err(|e| format!("Invalid message: {e}"))?;
    run(state, client, &command).map_err(text)
}

fn run(state: &AppState, client: u64, c: &Command) -> Result<(), AppError> {
    let services = &state.services;
    let invalid = |text: &str| AppError::Invalid(vec![text.to_string()]);
    let slot = || c.slot.ok_or_else(|| invalid("slot is missing"));
    let unlocked = || {
        let session = state.live.clients().get(&client).map(|c| c.session.clone()).unwrap_or(SessionId(String::new()));
        if is_unlocked(state, &session) { Ok(()) } else { Err(AppError::Locked(crate::error::LOCKED.into())) }
    };
    match c.kind.as_deref().unwrap_or("") {
        "programmer.set" => {
            unlocked()?;
            let values = values_from_json(c.values.as_ref())?;
            services.output.set_selection_values(c.fixture_ids.as_deref().unwrap_or(&[]), &values)?;
        }
        "master.set" => {
            services.output.set_master_level(c.level.ok_or_else(|| invalid("level is missing"))?)?;
        }
        "blackout.set" => {
            services.output.set_blackout(c.active == Some(true));
        }
        "subscribe" => state.live.subscribe(client, c.topics.clone()).map_err(|e| invalid(&e))?,
        "keys.press" => {
            services.playback.press_key(slot()?)?;
        }
        "keys.release" => {
            services.playback.release_key(slot()?)?;
        }
        "fader.set" => {
            let level = c.level.ok_or_else(|| invalid("level is required"))?;
            services.playback.set_fader(slot()?, level)?;
        }
        "party.slide" => {
            let (Some(page), Some(row), Some(column), Some(x)) = (c.page, c.row, c.column, c.x) else {
                return Err(invalid("page, row, column and x are required"));
            };
            unlocked()?;
            services.party.slide(PartyPlace { page, row, column }, PartyPoint::new(x, c.y.unwrap_or(0.5))?)?;
        }
        "party.tap" => {
            unlocked()?;
            services.party.tap_beat()?;
        }
        "party.speed" => {
            let level = c.level.ok_or_else(|| invalid("level is required"))?;
            unlocked()?;
            services.party.set_speed(level)?;
        }
        "playback.go" => {
            services.playback.go()?;
        }
        "playback.back" => {
            services.playback.back()?;
        }
        "playback.pause" => {
            services.playback.toggle_pause()?;
        }
        "playback.finish" => {
            services.playback.finish()?;
        }
        "playback.script" => {
            let (Some(scene_id), Some(line)) = (c.scene_id, c.line) else {
                return Err(invalid("sceneId and line are required"));
            };
            services.playback.set_script_line(scene_id, line, c.section)?;
        }
        other => return Err(invalid(&format!("Unknown command '{other}'"))),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(origin: Option<&str>, host: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(header::HOST, HeaderValue::from_str(host).unwrap());
        if let Some(origin) = origin {
            headers.insert(header::ORIGIN, HeaderValue::from_str(origin).unwrap());
        }
        headers
    }

    #[test]
    fn origins() {
        assert!(origin_allowed(&headers(None, "192.168.1.5:8080")));
        assert!(origin_allowed(&headers(Some("http://192.168.1.5:8080"), "192.168.1.5:8080")));
        assert!(origin_allowed(&headers(Some("http://localhost:5173"), "127.0.0.1:8080")));
        assert!(origin_allowed(&headers(Some("http://127.0.0.1:5173"), "127.0.0.1:8080")));
        assert!(!origin_allowed(&headers(Some("http://evil.example"), "192.168.1.5:8080")));
        assert!(!origin_allowed(&headers(Some("http://localhost.evil.example:80"), "192.168.1.5:8080")));
    }
}
