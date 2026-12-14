//! The light output: health, DMX frames, grand master and blackout, the programmer and presets.

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use lumen_domain::library::AttributeGroup;
use lumen_domain::output::MasterState;
use lumen_domain::preset::Preset;

use crate::error::{invalid, ApiResult, Body};
use crate::json::{preset_refs_json, value_map_json, values_from_json, values_json, PresetRefsJson, ValueMapJson, ValuesJson};
use crate::system::HealthResponse;
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/output/health", get(health))
        .route("/api/output/universes/{number}/dmx", get(dmx))
        .route("/api/output/master", get(master).put(set_master))
        .route("/api/output/blackout", put(set_blackout))
        .route("/api/programmer", get(programmer_values).delete(clear))
        .route("/api/programmer/presets", get(programmer_presets))
        .route("/api/programmer/fixtures", patch(set_selection_values))
        .route("/api/programmer/fixtures/{fixture_id}", patch(set_values).delete(clear_fixture))
        .route("/api/programmer/groups/{group_id}", patch(set_group_values))
        .route("/api/programmer/clear", post(clear_fixtures))
        .route("/api/projects/{id}/presets", get(presets).post(create_preset))
        .route("/api/projects/{id}/presets/{preset_id}", put(rename_preset).delete(delete_preset))
        .route("/api/projects/{id}/presets/{preset_id}/record", post(record_preset))
        .route("/api/projects/{id}/presets/{preset_id}/apply", post(apply_preset))
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    Json(HealthResponse::from(&state.services.health.health()))
}

#[derive(Serialize)]
pub struct DmxResponse {
    pub(crate) universe: u32,
    pub(crate) values: Vec<u8>,
}

async fn dmx(State(state): State<AppState>, Path(number): Path<u32>) -> ApiResult<Json<DmxResponse>> {
    let frame = state.services.output.frame(number)?;
    Ok(Json(DmxResponse { universe: number, values: frame.bytes().to_vec() }))
}

#[derive(Serialize)]
pub struct MasterResponse {
    pub(crate) level: f64,
    pub(crate) blackout: bool,
}

impl MasterResponse {
    pub fn from(master: MasterState) -> Self {
        Self { level: master.level, blackout: master.blackout }
    }
}

async fn master(State(state): State<AppState>) -> Json<MasterResponse> {
    Json(MasterResponse::from(state.services.output.master()))
}

#[derive(Deserialize)]
pub struct LevelRequest {
    pub(crate) level: Option<f64>,
}

async fn set_master(State(state): State<AppState>, Body(request): Body<LevelRequest>) -> ApiResult<Json<MasterResponse>> {
    let Some(level) = request.level else { return Err(invalid("level is missing")) };
    Ok(Json(MasterResponse::from(state.services.output.set_master_level(level)?)))
}

#[derive(Deserialize)]
pub struct BlackoutRequest {
    pub(crate) active: Option<bool>,
}

async fn set_blackout(State(state): State<AppState>, Body(request): Body<BlackoutRequest>) -> Json<MasterResponse> {
    Json(MasterResponse::from(state.services.output.set_blackout(request.active == Some(true))))
}

// --- programmer ----------------------------------------------------------------------------------------------

type ValuesBody = HashMap<String, Option<f64>>;

async fn programmer_values(State(state): State<AppState>) -> Json<ValueMapJson> {
    Json(value_map_json(&state.services.output.programmer_values()))
}

async fn programmer_presets(State(state): State<AppState>) -> Json<PresetRefsJson> {
    Json(preset_refs_json(&state.services.output.programmer_presets()))
}

async fn set_values(
    State(state): State<AppState>,
    Path(fixture_id): Path<i64>,
    Body(body): Body<Option<ValuesBody>>,
) -> ApiResult<Json<ValuesJson>> {
    let values = values_from_json(body.as_ref())?;
    Ok(Json(values_json(&state.services.output.set_values(fixture_id, &values)?)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionRequest {
    pub(crate) fixture_ids: Option<Vec<i64>>,
    pub(crate) values: Option<ValuesBody>,
}

async fn set_selection_values(State(state): State<AppState>, Body(request): Body<SelectionRequest>) -> ApiResult<Json<ValueMapJson>> {
    let values = values_from_json(request.values.as_ref())?;
    let ids = request.fixture_ids.unwrap_or_default();
    Ok(Json(value_map_json(&state.services.output.set_selection_values(&ids, &values)?)))
}

async fn set_group_values(
    State(state): State<AppState>,
    Path(group_id): Path<i64>,
    Body(body): Body<Option<ValuesBody>>,
) -> ApiResult<Json<ValueMapJson>> {
    let values = values_from_json(body.as_ref())?;
    Ok(Json(value_map_json(&state.services.output.set_group_values(group_id, &values)?)))
}

async fn clear_fixture(State(state): State<AppState>, Path(fixture_id): Path<i64>) -> ApiResult<StatusCode> {
    state.services.output.clear_fixtures(&[fixture_id])?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FixturesRequest {
    pub(crate) fixture_ids: Option<Vec<i64>>,
}

async fn clear_fixtures(State(state): State<AppState>, Body(request): Body<FixturesRequest>) -> ApiResult<StatusCode> {
    state.services.output.clear_fixtures(&request.fixture_ids.unwrap_or_default())?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clear(State(state): State<AppState>) -> StatusCode {
    state.services.output.clear();
    StatusCode::NO_CONTENT
}

// --- presets -------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetRequest {
    pub(crate) name: Option<String>,
    pub(crate) group: Option<String>,
    pub(crate) fixture_ids: Option<Vec<i64>>,
}

#[derive(Serialize)]
pub struct PresetResponse {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) group: &'static str,
    pub(crate) values: ValueMapJson,
}

impl PresetResponse {
    pub(crate) fn from(preset: &Preset) -> Self {
        Self {
            id: preset.id,
            name: preset.spec.name.clone(),
            group: preset.spec.group.id(),
            values: value_map_json(&preset.values),
        }
    }
}

async fn presets(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<PresetResponse>>> {
    Ok(Json(state.services.presets.presets(id)?.iter().map(PresetResponse::from).collect()))
}

async fn create_preset(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<PresetRequest>,
) -> ApiResult<(StatusCode, Json<PresetResponse>)> {
    let Some(group) = &request.group else { return Err(invalid("group is missing")) };
    let preset = state.services.presets.create(
        id,
        request.name.as_deref().unwrap_or(""),
        AttributeGroup::parse(group)?,
        &request.fixture_ids.unwrap_or_default(),
    )?;
    Ok((StatusCode::CREATED, Json(PresetResponse::from(&preset))))
}

async fn rename_preset(
    State(state): State<AppState>,
    Path((id, preset_id)): Path<(i64, i64)>,
    Body(request): Body<PresetRequest>,
) -> ApiResult<Json<PresetResponse>> {
    let preset = state.services.presets.rename(id, preset_id, request.name.as_deref().unwrap_or(""))?;
    Ok(Json(PresetResponse::from(&preset)))
}

async fn record_preset(
    State(state): State<AppState>,
    Path((id, preset_id)): Path<(i64, i64)>,
    Body(request): Body<FixturesRequest>,
) -> ApiResult<Json<PresetResponse>> {
    let preset = state.services.presets.record(id, preset_id, &request.fixture_ids.unwrap_or_default())?;
    Ok(Json(PresetResponse::from(&preset)))
}

async fn apply_preset(
    State(state): State<AppState>,
    Path((id, preset_id)): Path<(i64, i64)>,
    Body(request): Body<FixturesRequest>,
) -> ApiResult<StatusCode> {
    state.services.presets.apply(id, preset_id, &request.fixture_ids.unwrap_or_default())?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_preset(State(state): State<AppState>, Path((id, preset_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.presets.delete(id, preset_id)?;
    Ok(StatusCode::NO_CONTENT)
}
