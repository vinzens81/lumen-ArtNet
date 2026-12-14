//! Projects, the patch (universes, fixtures, groups) and the stage.

use std::collections::HashMap;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use lumen_domain::project::{
    ArtNetAddress, ArtNetTarget, FixtureSpec, Group, GroupSpec, OutputProtocol, PatchIssue, PatchedFixture, Position,
    PositionLimits, Project, ProjectSpec, SacnOutput, StagePlan, StageShape, StageShapeKind, Universe, UniverseSpec,
};
use lumen_domain::scene::FadeCurve;
use lumen_domain::scene::move_in_dark;

use crate::error::{invalid, ApiResult, Body};
use crate::json::{duration_ms, instant, millis};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects", get(projects).post(create))
        .route("/api/projects/active", get(active_project))
        .route("/api/projects/{id}", get(project).put(update).delete(delete))
        .route("/api/projects/{id}/activate", post(activate))
        .route("/api/projects/{id}/universes", get(universes).post(create_universe))
        .route("/api/projects/{id}/universes/{universe_id}", put(update_universe).delete(delete_universe))
        .route("/api/projects/{id}/fixtures", get(fixtures).post(create_fixture))
        .route("/api/projects/{id}/fixtures/positions", put(place_fixtures))
        .route("/api/projects/{id}/fixtures/{fixture_id}", put(update_fixture).delete(delete_fixture))
        .route("/api/projects/{id}/fixtures/{fixture_id}/stage-shape", put(shape_fixture))
        .route("/api/projects/{id}/groups", get(groups).post(create_group))
        .route("/api/projects/{id}/groups/{group_id}", put(update_group).delete(delete_group))
        .route("/api/projects/{id}/patch/issues", get(issues))
        .route("/api/projects/{id}/stage/plan", get(stage_plan).put(set_stage_plan).delete(remove_stage_plan))
}

// --- projects ------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectRequest {
    pub(crate) name: Option<String>,
    pub(crate) venue: Option<String>,
    pub(crate) fade_in_ms: Option<i64>,
    pub(crate) fade_out_ms: Option<i64>,
    pub(crate) fade_curve: Option<String>,
    pub(crate) dim_out_ms: Option<i64>,
    pub(crate) travel_ms: Option<i64>,
}

impl ProjectRequest {
    pub(crate) fn to_spec(&self) -> ApiResult<ProjectSpec> {
        let default_fade = millis(ProjectSpec::DEFAULT_FADE);
        Ok(ProjectSpec::new(
            self.name.as_deref().unwrap_or(""),
            self.venue.as_deref(),
            duration_ms(self.fade_in_ms.unwrap_or(default_fade)),
            duration_ms(self.fade_out_ms.unwrap_or(default_fade)),
            match &self.fade_curve {
                None => FadeCurve::Linear,
                Some(curve) => FadeCurve::parse(curve)?,
            },
            duration_ms(self.dim_out_ms.unwrap_or(millis(move_in_dark::DEFAULT_DIM_OUT))),
            duration_ms(self.travel_ms.unwrap_or(millis(move_in_dark::DEFAULT_TRAVEL))),
        )?)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectResponse {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) venue: Option<String>,
    pub(crate) fade_in_ms: i64,
    pub(crate) fade_out_ms: i64,
    pub(crate) fade_curve: &'static str,
    pub(crate) dim_out_ms: i64,
    pub(crate) travel_ms: i64,
    pub(crate) active: bool,
    pub(crate) created_at: String,
    pub(crate) updated_at: String,
}

impl ProjectResponse {
    pub fn from(project: &Project) -> Self {
        let spec = &project.spec;
        Self {
            id: project.id,
            name: spec.name.clone(),
            venue: spec.venue.clone(),
            fade_in_ms: millis(spec.fade_in),
            fade_out_ms: millis(spec.fade_out),
            fade_curve: spec.fade_curve.id(),
            dim_out_ms: millis(spec.dim_out),
            travel_ms: millis(spec.travel),
            active: project.active,
            created_at: instant(project.created_at),
            updated_at: instant(project.updated_at),
        }
    }
}

async fn projects(State(state): State<AppState>) -> ApiResult<Json<Vec<ProjectResponse>>> {
    Ok(Json(state.services.projects.projects()?.iter().map(ProjectResponse::from).collect()))
}

async fn active_project(State(state): State<AppState>) -> ApiResult<Response> {
    Ok(match state.services.projects.active_project()? {
        Some(project) => Json(ProjectResponse::from(&project)).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

async fn project(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<ProjectResponse>> {
    Ok(Json(ProjectResponse::from(&state.services.projects.project(id)?)))
}

async fn create(State(state): State<AppState>, Body(request): Body<ProjectRequest>) -> ApiResult<(StatusCode, Json<ProjectResponse>)> {
    let project = state.services.projects.create(request.to_spec()?)?;
    Ok((StatusCode::CREATED, Json(ProjectResponse::from(&project))))
}

async fn update(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<ProjectRequest>,
) -> ApiResult<Json<ProjectResponse>> {
    Ok(Json(ProjectResponse::from(&state.services.projects.update(id, request.to_spec()?)?)))
}

async fn delete(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    state.services.projects.delete(id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn activate(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<ProjectResponse>> {
    Ok(Json(ProjectResponse::from(&state.services.projects.activate(id)?)))
}

// --- universes -----------------------------------------------------------------------------------------------

const MODE_AUTO: &str = "auto";
const MODE_UNICAST: &str = "unicast";
const MODE_BROADCAST: &str = "broadcast";

#[derive(Serialize, Deserialize, Clone, Copy)]
pub struct ArtNetDto {
    pub(crate) net: i64,
    pub(crate) subnet: i64,
    pub(crate) universe: i64,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SacnDto {
    pub(crate) universe: Option<i64>,
    pub(crate) priority: Option<i64>,
    pub(crate) ip_addresses: Option<Vec<String>>,
}

impl SacnDto {
    fn from(sacn: &SacnOutput) -> Self {
        Self {
            universe: Some(i64::from(sacn.universe)),
            priority: Some(i64::from(sacn.priority)),
            ip_addresses: Some(sacn.ip_addresses.clone()),
        }
    }

    fn to_output(&self, number: i64) -> ApiResult<SacnOutput> {
        let defaults = SacnOutput::for_universe(number.max(1));
        Ok(SacnOutput::new(
            self.universe.unwrap_or(i64::from(defaults.universe)),
            self.priority.unwrap_or(i64::from(defaults.priority)),
            self.ip_addresses.clone().unwrap_or_default(),
        )?)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseRequest {
    pub(crate) number: Option<i64>,
    pub(crate) name: Option<String>,
    pub(crate) artnet: Option<ArtNetDto>,
    pub(crate) mode: Option<String>,
    pub(crate) ip_addresses: Option<Vec<String>>,
    pub(crate) network_interface: Option<String>,
    pub(crate) protocol: Option<String>,
    pub(crate) sacn: Option<SacnDto>,
}

impl UniverseRequest {
    pub(crate) fn to_spec(&self) -> ApiResult<UniverseSpec> {
        let number = self.number.unwrap_or(0);
        let address = match self.artnet {
            Some(a) => ArtNetAddress::new(a.net, a.subnet, a.universe)?,
            None => ArtNetAddress::from_port_address((number - 1).max(0))?,
        };
        let ips = self.ip_addresses.clone().unwrap_or_default();
        let target = match self.mode.as_deref().unwrap_or(MODE_AUTO) {
            MODE_AUTO => ArtNetTarget::unicast(true, ips)?,
            MODE_UNICAST => ArtNetTarget::unicast(false, ips)?,
            MODE_BROADCAST => ArtNetTarget::Broadcast,
            other => return Err(invalid(format!("mode must be auto, unicast or broadcast, was '{other}'"))),
        };
        let protocol = match &self.protocol {
            None => OutputProtocol::ArtNet,
            Some(p) => OutputProtocol::parse(p)?,
        };
        let sacn = self.sacn.as_ref().map_or_else(|| SacnDto::default().to_output(number), |s| s.to_output(number))?;
        Ok(UniverseSpec::new(
            number,
            self.name.as_deref(),
            address,
            target,
            self.network_interface.as_deref(),
            protocol,
            sacn,
        )?)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UniverseResponse {
    pub(crate) id: i64,
    pub(crate) number: u32,
    pub(crate) name: Option<String>,
    pub(crate) display_name: String,
    pub(crate) artnet: ArtNetDto,
    pub(crate) port_address: u16,
    pub(crate) mode: &'static str,
    pub(crate) ip_addresses: Vec<String>,
    pub(crate) network_interface: Option<String>,
    pub(crate) protocol: &'static str,
    pub(crate) sacn: SacnDto,
}

impl UniverseResponse {
    pub fn from(universe: &Universe) -> Self {
        let spec = &universe.spec;
        let a = spec.art_net;
        let (mode, ips) = match &spec.target {
            ArtNetTarget::Broadcast => (MODE_BROADCAST, vec![]),
            ArtNetTarget::Unicast { discovered, ip_addresses } => {
                (if *discovered { MODE_AUTO } else { MODE_UNICAST }, ip_addresses.clone())
            }
        };
        Self {
            id: universe.id,
            number: spec.number,
            name: spec.name.clone(),
            display_name: universe.display_name(),
            artnet: ArtNetDto { net: i64::from(a.net), subnet: i64::from(a.subnet), universe: i64::from(a.universe) },
            port_address: a.port_address(),
            mode,
            ip_addresses: ips,
            network_interface: spec.network_interface.clone(),
            protocol: spec.protocol.as_text(),
            sacn: SacnDto::from(&spec.sacn),
        }
    }
}

async fn universes(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<UniverseResponse>>> {
    Ok(Json(state.services.patch.universes(id)?.iter().map(UniverseResponse::from).collect()))
}

async fn create_universe(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<UniverseRequest>,
) -> ApiResult<(StatusCode, Json<UniverseResponse>)> {
    let universe = state.services.patch.create_universe(id, request.to_spec()?)?;
    Ok((StatusCode::CREATED, Json(UniverseResponse::from(&universe))))
}

async fn update_universe(
    State(state): State<AppState>,
    Path((id, universe_id)): Path<(i64, i64)>,
    Body(request): Body<UniverseRequest>,
) -> ApiResult<Json<UniverseResponse>> {
    Ok(Json(UniverseResponse::from(&state.services.patch.update_universe(id, universe_id, request.to_spec()?)?)))
}

async fn delete_universe(State(state): State<AppState>, Path((id, universe_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.patch.delete_universe(id, universe_id)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- fixtures ------------------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy)]
pub struct PositionDto {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

#[derive(Serialize, Deserialize, Default)]
pub struct StageShapeDto {
    pub(crate) kind: Option<String>,
    pub(crate) rotation: Option<i64>,
    pub(crate) length: Option<f64>,
}

impl StageShapeDto {
    fn to_shape(&self) -> ApiResult<StageShape> {
        let kind = match &self.kind {
            None => StageShapeKind::Auto,
            Some(kind) => StageShapeKind::parse(kind)?,
        };
        Ok(StageShape::new(kind, self.rotation.unwrap_or(0).rem_euclid(360), self.length.unwrap_or(StageShape::DEFAULT_LENGTH))?)
    }

    fn from(shape: &StageShape) -> Self {
        Self { kind: Some(shape.kind.id().to_string()), rotation: Some(i64::from(shape.rotation)), length: Some(shape.length) }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct LimitsDto {
    pub(crate) pan_min: i32,
    pub(crate) pan_max: i32,
    pub(crate) tilt_min: i32,
    pub(crate) tilt_max: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureRequest {
    pub(crate) name: Option<String>,
    pub(crate) short_name: Option<String>,
    pub(crate) fixture_type_id: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) universe_id: Option<i64>,
    pub(crate) address: Option<i64>,
    pub(crate) position: Option<PositionDto>,
    pub(crate) sort_order: Option<i32>,
    pub(crate) stage_shape: Option<StageShapeDto>,
    pub(crate) limits: Option<LimitsDto>,
}

impl FixtureRequest {
    pub(crate) fn to_spec(&self) -> ApiResult<FixtureSpec> {
        let position = match self.position {
            Some(p) => Some(Position::new(p.x, p.y)?),
            None => None,
        };
        let limits = match self.limits {
            Some(l) => Some(PositionLimits::new(l.pan_min, l.pan_max, l.tilt_min, l.tilt_max)?),
            None => None,
        };
        let shape = match &self.stage_shape {
            Some(shape) => shape.to_shape()?,
            None => StageShape::default(),
        };
        Ok(FixtureSpec::new(
            self.name.as_deref().unwrap_or(""),
            self.short_name.as_deref(),
            self.fixture_type_id.as_deref().unwrap_or(""),
            self.mode.as_deref().unwrap_or(""),
            self.universe_id.unwrap_or(0),
            self.address.unwrap_or(0),
            position,
            self.sort_order.unwrap_or(0),
            shape,
            limits,
        )?)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FixtureResponse {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) short_name: Option<String>,
    pub(crate) fixture_type_id: String,
    pub(crate) mode: String,
    pub(crate) universe_id: i64,
    pub(crate) address: u32,
    pub(crate) channel_count: Option<usize>,
    pub(crate) last_address: Option<usize>,
    pub(crate) position: Option<PositionDto>,
    pub(crate) sort_order: i32,
    pub(crate) stage_shape: StageShapeDto,
    pub(crate) limits: Option<LimitsDto>,
}

pub fn fixture_response(state: &AppState, fixture: &PatchedFixture) -> FixtureResponse {
    let spec = &fixture.spec;
    let channel_count = state
        .services
        .library
        .fixture_type(&spec.fixture_type_id)
        .and_then(|t| t.mode(&spec.mode_name).map(|m| m.dmx_channel_count()));
    FixtureResponse {
        id: fixture.id,
        name: spec.name.clone(),
        short_name: spec.short_name.clone(),
        fixture_type_id: spec.fixture_type_id.clone(),
        mode: spec.mode_name.clone(),
        universe_id: spec.universe_id,
        address: spec.address,
        channel_count,
        last_address: channel_count.map(|count| spec.address as usize + count - 1),
        position: spec.position.map(|p| PositionDto { x: p.x, y: p.y }),
        sort_order: spec.sort_order,
        stage_shape: StageShapeDto::from(&spec.stage_shape),
        limits: spec.limits.map(|l| LimitsDto { pan_min: l.pan_min, pan_max: l.pan_max, tilt_min: l.tilt_min, tilt_max: l.tilt_max }),
    }
}

async fn fixtures(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<FixtureResponse>>> {
    let fixtures = state.services.patch.fixtures(id)?;
    Ok(Json(fixtures.iter().map(|f| fixture_response(&state, f)).collect()))
}

async fn create_fixture(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<FixtureRequest>,
) -> ApiResult<(StatusCode, Json<FixtureResponse>)> {
    let fixture = state.services.patch.create_fixture(id, request.to_spec()?)?;
    Ok((StatusCode::CREATED, Json(fixture_response(&state, &fixture))))
}

async fn update_fixture(
    State(state): State<AppState>,
    Path((id, fixture_id)): Path<(i64, i64)>,
    Body(request): Body<FixtureRequest>,
) -> ApiResult<Json<FixtureResponse>> {
    let fixture = state.services.patch.update_fixture(id, fixture_id, request.to_spec()?)?;
    Ok(Json(fixture_response(&state, &fixture)))
}

async fn delete_fixture(State(state): State<AppState>, Path((id, fixture_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.patch.delete_fixture(id, fixture_id)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- groups --------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupRequest {
    pub(crate) name: Option<String>,
    pub(crate) color: Option<String>,
    pub(crate) sort_order: Option<i32>,
    pub(crate) fixture_ids: Option<Vec<i64>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupResponse {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) color: Option<String>,
    pub(crate) sort_order: i32,
    pub(crate) fixture_ids: Vec<i64>,
}

impl GroupResponse {
    fn from(group: &Group) -> Self {
        let spec = &group.spec;
        Self {
            id: group.id,
            name: spec.name.clone(),
            color: spec.color.clone(),
            sort_order: spec.sort_order,
            fixture_ids: spec.fixture_ids.clone(),
        }
    }
}

pub(crate) fn group_spec(request: &GroupRequest) -> ApiResult<GroupSpec> {
    Ok(GroupSpec::new(
        request.name.as_deref().unwrap_or(""),
        request.color.as_deref(),
        request.sort_order.unwrap_or(0),
        request.fixture_ids.clone().unwrap_or_default(),
    )?)
}

async fn groups(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<GroupResponse>>> {
    Ok(Json(state.services.patch.groups(id)?.iter().map(GroupResponse::from).collect()))
}

async fn create_group(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<GroupRequest>,
) -> ApiResult<(StatusCode, Json<GroupResponse>)> {
    let group = state.services.patch.create_group(id, group_spec(&request)?)?;
    Ok((StatusCode::CREATED, Json(GroupResponse::from(&group))))
}

async fn update_group(
    State(state): State<AppState>,
    Path((id, group_id)): Path<(i64, i64)>,
    Body(request): Body<GroupRequest>,
) -> ApiResult<Json<GroupResponse>> {
    Ok(Json(GroupResponse::from(&state.services.patch.update_group(id, group_id, group_spec(&request)?)?)))
}

async fn delete_group(State(state): State<AppState>, Path((id, group_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.patch.delete_group(id, group_id)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- issues --------------------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PatchIssueResponse {
    pub(crate) severity: String,
    pub(crate) fixture_ids: Vec<i64>,
    pub(crate) universe_ids: Vec<i64>,
    pub(crate) message: String,
}

impl PatchIssueResponse {
    fn from(issue: &PatchIssue) -> Self {
        Self {
            severity: format!("{:?}", issue.severity).to_lowercase(),
            fixture_ids: issue.fixture_ids.clone(),
            universe_ids: issue.universe_ids.clone(),
            message: issue.message.clone(),
        }
    }
}

async fn issues(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<PatchIssueResponse>>> {
    Ok(Json(state.services.patch.issues(id)?.iter().map(PatchIssueResponse::from).collect()))
}

// --- stage ---------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct PositionsRequest {
    pub(crate) positions: Option<HashMap<i64, Option<PositionDto>>>,
}

async fn place_fixtures(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<PositionsRequest>,
) -> ApiResult<StatusCode> {
    let Some(positions) = request.positions else { return Err(invalid("positions is missing")) };
    let mut placed = HashMap::new();
    for (fixture_id, position) in positions {
        placed.insert(fixture_id, match position {
            Some(p) => Some(Position::new(p.x, p.y)?),
            None => None,
        });
    }
    state.services.stage.place_fixtures(id, &placed)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn shape_fixture(
    State(state): State<AppState>,
    Path((id, fixture_id)): Path<(i64, i64)>,
    Body(request): Body<Option<StageShapeDto>>,
) -> ApiResult<StatusCode> {
    let Some(request) = request else { return Err(invalid("stage shape is missing")) };
    state.services.stage.shape_fixture(id, fixture_id, request.to_shape()?)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn stage_plan(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Response> {
    Ok(match state.services.stage.stage_plan(id)? {
        Some(plan) => (
            [
                (header::CONTENT_TYPE, plan.content_type().to_string()),
                (header::CACHE_CONTROL, "no-cache".to_string()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
            ],
            plan.data().to_vec(),
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    })
}

async fn set_stage_plan(State(state): State<AppState>, Path(id): Path<i64>, headers: HeaderMap, data: Bytes) -> ApiResult<Response> {
    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or("").trim().to_lowercase())
        .unwrap_or_default();
    if !StagePlan::CONTENT_TYPES.contains(&content_type.as_str()) {
        return Ok(crate::error::problem(StatusCode::UNSUPPORTED_MEDIA_TYPE, "The stage plan must be a PNG, JPEG or WebP image", None));
    }
    let plan = StagePlan::new(&content_type, data.to_vec())?;
    state.services.stage.set_stage_plan(id, &plan)?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn remove_stage_plan(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<StatusCode> {
    state.services.stage.remove_stage_plan(id)?;
    Ok(StatusCode::NO_CONTENT)
}
