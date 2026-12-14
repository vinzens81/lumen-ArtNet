//! Access (PIN and network access), backups, the fixture library and the Art-Net nodes.

use axum::extract::{Path, Query, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use lumen_application::access::UnlockResult;
use lumen_application::backup::Backup;
use lumen_application::health::{NodeCheck, NodeStatus, OutputHealth};
use lumen_domain::library::{ChannelDefinition, FixtureType, LibraryIssue, Mode};
use lumen_domain::project::LocalNetwork;

use crate::error::{invalid, problem, ApiResult, Body};
use crate::json::instant;
use crate::session::{is_unlocked, SessionId};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/access", get(access_status))
        .route("/api/access/unlock", post(unlock))
        .route("/api/access/lock", post(lock))
        .route("/api/access/pin", put(set_pin))
        .route("/api/access/network", put(set_network_access))
        .route("/api/backups", get(backups).post(create_backup))
        .route("/api/library/import/ofl", post(import_ofl))
        .route("/api/library/reload", post(reload_library))
        .route("/api/library/fixture-types", get(fixture_types))
        .route("/api/library/fixture-types/{id}", get(fixture_type))
        .route("/api/library/issues", get(library_issues))
        .route("/api/artnet/nodes", get(nodes))
        .route("/api/artnet/expected-nodes/{ip}", delete(forget_node))
        .route("/api/artnet/networks", get(networks))
}

// --- access --------------------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessResponse {
    /// a PIN protects the setup
    pin_set: bool,
    /// this client may change the configuration
    unlocked: bool,
    /// setting: accept connections from other devices (after a restart)
    network_access: bool,
    /// the running server accepts connections from other devices
    network_access_active: bool,
    /// switched on by configuration, the setting has no effect
    network_access_forced: bool,
    /// addresses other devices can use, while network access is active
    urls: Vec<String>,
}

fn access_response(state: &AppState, session: &SessionId) -> AccessResponse {
    let access = &state.services.access;
    let active = access.network_access_active();
    AccessResponse {
        pin_set: access.pin_set(),
        unlocked: is_unlocked(state, session),
        network_access: access.network_access(),
        network_access_active: active,
        network_access_forced: access.network_access_forced(),
        urls: if active { network_urls(state.settings.port) } else { vec![] },
    }
}

/// Addresses other devices can use to reach this server.
pub fn network_urls(port: u16) -> Vec<String> {
    let mut urls: Vec<String> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(v4) if !v4.ip.is_link_local() => Some(format!("http://{}:{port}", v4.ip)),
            _ => None,
        })
        .collect();
    urls.sort();
    urls.dedup();
    urls
}

async fn access_status(State(state): State<AppState>, session: SessionId) -> Json<AccessResponse> {
    Json(access_response(&state, &session))
}

#[derive(Deserialize)]
pub struct PinRequest {
    pin: Option<String>,
}

async fn unlock(State(state): State<AppState>, session: SessionId, Body(body): Body<PinRequest>) -> ApiResult<Response> {
    Ok(match state.services.access.unlock(body.pin.as_deref().unwrap_or(""))? {
        UnlockResult::Unlocked(epoch) => {
            state.sessions.unlock(&session, epoch);
            Json(access_response(&state, &session)).into_response()
        }
        UnlockResult::WrongPin => problem(StatusCode::FORBIDDEN, "Wrong PIN", None),
        UnlockResult::Blocked(retry_in) => {
            let seconds = retry_in.as_millis().div_ceil(1000).max(1);
            let mut response = problem(
                StatusCode::TOO_MANY_REQUESTS,
                &format!("Too many wrong PINs – try again in {seconds} s"),
                None,
            );
            if let Ok(value) = seconds.to_string().parse() {
                response.headers_mut().insert(header::RETRY_AFTER, value);
            }
            response
        }
    })
}

async fn lock(State(state): State<AppState>, session: SessionId) -> StatusCode {
    state.sessions.lock(&session);
    StatusCode::NO_CONTENT
}

/// Sets, changes (`pin`) or removes (`pin: null`) the PIN; this client stays unlocked.
async fn set_pin(State(state): State<AppState>, session: SessionId, Body(body): Body<PinRequest>) -> ApiResult<Json<AccessResponse>> {
    let access = &state.services.access;
    access.set_pin(body.pin.as_deref().filter(|p| !p.is_empty()))?;
    state.sessions.unlock(&session, access.lock_epoch());
    Ok(Json(access_response(&state, &session)))
}

#[derive(Deserialize)]
pub struct NetworkRequest {
    enabled: Option<bool>,
}

async fn set_network_access(
    State(state): State<AppState>,
    session: SessionId,
    Body(body): Body<NetworkRequest>,
) -> ApiResult<Json<AccessResponse>> {
    let Some(enabled) = body.enabled else { return Err(invalid("enabled is missing")) };
    state.services.access.set_network_access(enabled)?;
    Ok(Json(access_response(&state, &session)))
}

// --- backups -------------------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupResponse {
    name: String,
    created_at: String,
    size_bytes: u64,
}

impl BackupResponse {
    fn from(backup: &Backup) -> Self {
        Self { name: backup.name.clone(), created_at: instant(backup.created_at), size_bytes: backup.size_bytes }
    }
}

#[derive(Serialize)]
pub struct BackupsResponse {
    directory: String,
    backups: Vec<BackupResponse>,
}

async fn backups(State(state): State<AppState>) -> ApiResult<Json<BackupsResponse>> {
    let backups = state.services.backups.backups()?;
    Ok(Json(BackupsResponse {
        directory: state.services.backups.location(),
        backups: backups.iter().map(BackupResponse::from).collect(),
    }))
}

async fn create_backup(State(state): State<AppState>) -> ApiResult<(StatusCode, Json<BackupResponse>)> {
    let backup = state.services.backups.create_backup()?;
    Ok((StatusCode::CREATED, Json(BackupResponse::from(&backup))))
}

// --- fixture library -----------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureTypeDto {
    id: String,
    manufacturer: String,
    model: String,
    category: &'static str,
    physical: PhysicalDto,
    modes: Vec<ModeDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PhysicalDto {
    pan_range: Option<i32>,
    tilt_range: Option<i32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModeDto {
    name: String,
    dmx_channel_count: usize,
    heads: u32,
    channels: Vec<ChannelDto>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelDto {
    offset: usize,
    function: &'static str,
    attribute: String,
    head: u32,
    name: String,
    resolution: i32,
    dmx_channel_count: usize,
    default_value: i32,
    invert: bool,
    fade: String,
    ranges: Vec<RangeDto>,
}

#[derive(Serialize)]
pub struct RangeDto {
    from: i32,
    to: i32,
    label: String,
    color: Option<String>,
}

impl FixtureTypeDto {
    pub fn from(fixture_type: &FixtureType) -> Self {
        Self {
            id: fixture_type.id.clone(),
            manufacturer: fixture_type.manufacturer.clone(),
            model: fixture_type.model.clone(),
            category: fixture_type.category.id(),
            physical: PhysicalDto {
                pan_range: fixture_type.physical.pan_range,
                tilt_range: fixture_type.physical.tilt_range,
            },
            modes: fixture_type.modes.iter().map(mode_dto).collect(),
        }
    }
}

fn mode_dto(mode: &Mode) -> ModeDto {
    let mut offset = 1;
    let channels = mode
        .channels
        .iter()
        .map(|channel| {
            let dto = channel_dto(channel, offset);
            offset += channel.dmx_channel_count();
            dto
        })
        .collect();
    ModeDto { name: mode.name.clone(), dmx_channel_count: mode.dmx_channel_count(), heads: mode.heads(), channels }
}

fn channel_dto(channel: &ChannelDefinition, offset: usize) -> ChannelDto {
    ChannelDto {
        offset,
        function: channel.function.id(),
        attribute: channel.attribute().id(),
        head: channel.head,
        name: channel.display_name(),
        resolution: channel.resolution,
        dmx_channel_count: channel.dmx_channel_count(),
        default_value: channel.default_value,
        invert: channel.invert,
        fade: format!("{:?}", channel.effective_fade_behavior()).to_lowercase(),
        ranges: channel
            .ranges
            .iter()
            .map(|r| RangeDto { from: r.from, to: r.to, label: r.label.clone(), color: r.color.clone() })
            .collect(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryIssueDto {
    severity: String,
    source: String,
    fixture_type_id: Option<String>,
    message: String,
}

impl LibraryIssueDto {
    fn from(issue: &LibraryIssue) -> Self {
        Self {
            severity: format!("{:?}", issue.severity).to_lowercase(),
            source: issue.source.clone(),
            fixture_type_id: issue.fixture_type_id.clone(),
            message: issue.message.clone(),
        }
    }
}

#[derive(Deserialize)]
pub struct ImportQuery {
    manufacturer: Option<String>,
    #[serde(default)]
    replace: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportResponse {
    fixture_type: FixtureTypeDto,
    source: String,
    warnings: Vec<String>,
}

async fn import_ofl(
    State(state): State<AppState>,
    Query(query): Query<ImportQuery>,
    json: String,
) -> ApiResult<(StatusCode, Json<ImportResponse>)> {
    let Some(manufacturer) = query.manufacturer else { return Err(invalid("manufacturer is missing")) };
    let result = state.services.fixture_import.import_ofl(&json, &manufacturer, query.replace)?;
    Ok((
        StatusCode::CREATED,
        Json(ImportResponse {
            fixture_type: FixtureTypeDto::from(&result.fixture_type),
            source: result.source,
            warnings: result.warnings,
        }),
    ))
}

async fn reload_library(State(state): State<AppState>) -> StatusCode {
    state.services.library_reloader.reload();
    StatusCode::NO_CONTENT
}

async fn fixture_types(State(state): State<AppState>) -> Json<Vec<FixtureTypeDto>> {
    Json(state.services.library.fixture_types().iter().map(|t| FixtureTypeDto::from(t)).collect())
}

async fn fixture_type(State(state): State<AppState>, Path(id): Path<String>) -> Response {
    match state.services.library.fixture_type(&id) {
        Some(fixture_type) => Json(FixtureTypeDto::from(&fixture_type)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn library_issues(State(state): State<AppState>) -> Json<Vec<LibraryIssueDto>> {
    Json(state.services.library.issues().iter().map(LibraryIssueDto::from).collect())
}

// --- Art-Net nodes -------------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeResponse {
    ip_address: String,
    bind_index: u32,
    short_name: String,
    long_name: String,
    mac_address: String,
    port_addresses: Vec<u16>,
    node_report: String,
    last_seen: String,
    online: bool,
    network_interface: Option<String>,
}

impl NodeResponse {
    fn from(status: &NodeStatus) -> Self {
        let node = &status.node;
        Self {
            ip_address: node.ip_address.clone(),
            bind_index: node.bind_index,
            short_name: node.short_name.clone(),
            long_name: node.long_name.clone(),
            mac_address: node.mac_address.clone(),
            port_addresses: node.port_addresses.clone(),
            node_report: node.node_report.clone(),
            last_seen: instant(node.last_seen),
            online: status.online,
            network_interface: status.network_interface.clone(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NetworkResponse {
    interface_name: String,
    address: String,
    prefix_length: u32,
    broadcast_address: String,
}

impl NetworkResponse {
    fn from(network: &LocalNetwork) -> Self {
        Self {
            interface_name: network.interface_name.clone(),
            address: network.address.clone(),
            prefix_length: network.prefix_length,
            broadcast_address: network.broadcast_address(),
        }
    }
}

async fn nodes(State(state): State<AppState>) -> Json<Vec<NodeResponse>> {
    Json(state.services.nodes.nodes().iter().map(NodeResponse::from).collect())
}

async fn forget_node(State(state): State<AppState>, Path(ip): Path<String>) -> ApiResult<StatusCode> {
    state.services.node_watch.forget(&ip)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn networks(State(state): State<AppState>) -> Json<Vec<NetworkResponse>> {
    Json(state.services.nodes.networks().iter().map(NetworkResponse::from).collect())
}

// --- health --------------------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    level: String,
    problems: Vec<String>,
    render_rate_hz: f64,
    target_rate_hz: u32,
    render_errors: u64,
    last_render_error: Option<String>,
    watchdog_restarts: u32,
    art_net_active: bool,
    packets_per_second: f64,
    send_errors_per_second: f64,
    universes: usize,
    nodes: Vec<NodeHealth>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NodeHealth {
    ip_address: String,
    name: String,
    state: String,
    universes: Vec<u32>,
    last_seen: Option<String>,
}

impl HealthResponse {
    pub fn from(health: &OutputHealth) -> Self {
        Self {
            level: format!("{:?}", health.level).to_lowercase(),
            problems: health.problems.clone(),
            render_rate_hz: health.render_rate_hz,
            target_rate_hz: health.target_rate_hz,
            render_errors: health.render_errors,
            last_render_error: health.last_render_error.clone(),
            watchdog_restarts: health.watchdog_restarts,
            art_net_active: health.art_net_active,
            packets_per_second: health.packets_per_second,
            send_errors_per_second: health.send_errors_per_second,
            universes: health.universes,
            nodes: health.nodes.iter().map(node_health).collect(),
        }
    }
}

fn node_health(check: &NodeCheck) -> NodeHealth {
    NodeHealth {
        ip_address: check.ip_address.clone(),
        name: check.name.clone(),
        state: format!("{:?}", check.state).to_lowercase(),
        universes: check.universes.clone(),
        last_seen: check.last_seen.map(instant),
    }
}
