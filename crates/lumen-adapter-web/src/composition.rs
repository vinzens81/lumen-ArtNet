//! Looks, compositions (with their effect generators) and the stage preview.

use std::collections::{BTreeSet, HashSet};

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use lumen_application::look::RecordOptions;
use lumen_application::preview::StagePreviewStatus;
use lumen_domain::composition::{
    Chase, ChaseDirection, Color, ColorCycle, Composition, CompositionSpec, CompositionStep, Effect, Flicker,
    FlickerCharacter, GeneratorSettings, IntensityMode, PatternKind, PlayMode, Rainbow, Target, Wave, WaveShape,
};
use lumen_domain::library::AttributeGroup;
use lumen_domain::look::{LookRevision, NamedLook};

use crate::error::{invalid, ApiResult, Body};
use crate::json::{instant, millis, preset_refs_json, value_map_json, PresetRefsJson, ValueMapJson};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/looks", get(looks).post(create_look))
        .route("/api/projects/{id}/looks/{look_id}", get(look).put(update_look).delete(delete_look))
        .route("/api/projects/{id}/looks/{look_id}/duplicate", post(duplicate_look))
        .route("/api/projects/{id}/looks/{look_id}/record", post(record_look))
        .route("/api/projects/{id}/looks/{look_id}/revisions", get(revisions))
        .route("/api/projects/{id}/looks/{look_id}/revisions/{revision_id}/restore", post(restore_revision))
        .route("/api/projects/{id}/looks/{look_id}/load", post(load_look))
        .route("/api/projects/{id}/compositions", get(compositions).post(create_composition))
        .route(
            "/api/projects/{id}/compositions/{composition_id}",
            get(composition).put(update_composition).delete(delete_composition),
        )
        .route("/api/projects/{id}/compositions/{composition_id}/duplicate", post(duplicate_composition))
        .route("/api/projects/{id}/compositions/{composition_id}/record-step", post(record_step))
        .route("/api/projects/{id}/compositions/{composition_id}/generate", post(generate))
        .route("/api/stage-preview", get(preview_status).delete(stop_preview))
        .route("/api/projects/{id}/compositions/{composition_id}/stage-preview", post(show_composition))
        .route("/api/projects/{id}/moves/{move_id}/stage-preview", post(show_move))
        .route("/api/projects/{id}/scenes/{scene_id}/stage-preview", post(show_scene))
        .route("/api/projects/{id}/scenes/{scene_id}/fade-in", post(fade_in))
}

// --- looks ---------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct LookRequest {
    pub(crate) name: Option<String>,
    pub(crate) record: Option<bool>,
    pub(crate) shared: Option<bool>,
    pub(crate) folder: Option<String>,
}

/// What to record: everything (replace), or only some fixtures and attribute groups merged into what is there.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RecordRequest {
    pub(crate) merge: Option<bool>,
    pub(crate) fixture_ids: Option<Vec<i64>>,
    pub(crate) groups: Option<Vec<String>>,
}

impl RecordRequest {
    pub fn to_options(&self) -> ApiResult<RecordOptions> {
        let mut groups = BTreeSet::new();
        for group in self.groups.iter().flatten() {
            groups.insert(AttributeGroup::parse(group)?);
        }
        let fixture_ids = self.fixture_ids.as_ref().map(|ids| ids.iter().copied().collect::<HashSet<i64>>());
        Ok(RecordOptions::new(self.merge == Some(true), fixture_ids, groups)?)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LookResponse {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) owner: Option<i64>,
    pub(crate) fixture_count: usize,
    pub(crate) values: ValueMapJson,
    pub(crate) presets: PresetRefsJson,
    pub(crate) folder: String,
}

impl LookResponse {
    pub fn from(look: &NamedLook) -> Self {
        Self {
            id: look.id,
            name: look.spec.name.clone(),
            owner: look.spec.owner,
            fixture_count: look.look.values.len(),
            values: value_map_json(&look.look.values),
            presets: preset_refs_json(&look.look.presets),
            folder: look.spec.folder.clone(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RevisionResponse {
    pub(crate) id: i64,
    pub(crate) created_at: String,
    pub(crate) reason: String,
    pub(crate) fixture_count: usize,
    pub(crate) values: ValueMapJson,
    pub(crate) presets: PresetRefsJson,
}

impl RevisionResponse {
    fn from(revision: &LookRevision) -> Self {
        Self {
            id: revision.id,
            created_at: instant(revision.created_at),
            reason: revision.reason.clone(),
            fixture_count: revision.look.values.len(),
            values: value_map_json(&revision.look.values),
            presets: preset_refs_json(&revision.look.presets),
        }
    }
}

async fn looks(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<LookResponse>>> {
    Ok(Json(state.services.looks.looks(id)?.iter().map(LookResponse::from).collect()))
}

async fn look(State(state): State<AppState>, Path((id, look_id)): Path<(i64, i64)>) -> ApiResult<Json<LookResponse>> {
    Ok(Json(LookResponse::from(&state.services.looks.look(id, look_id)?)))
}

async fn create_look(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<LookRequest>,
) -> ApiResult<(StatusCode, Json<LookResponse>)> {
    let look = state.services.looks.create(id, request.name.as_deref().unwrap_or(""), request.record == Some(true))?;
    Ok((StatusCode::CREATED, Json(LookResponse::from(&look))))
}

async fn update_look(
    State(state): State<AppState>,
    Path((id, look_id)): Path<(i64, i64)>,
    Body(request): Body<LookRequest>,
) -> ApiResult<Json<LookResponse>> {
    let looks = &state.services.looks;
    let shared = match request.shared {
        Some(shared) => shared,
        None => looks.look(id, look_id)?.spec.is_shared(),
    };
    let look = looks.update(id, look_id, request.name.as_deref().unwrap_or(""), shared, request.folder.as_deref())?;
    Ok(Json(LookResponse::from(&look)))
}

async fn duplicate_look(State(state): State<AppState>, Path((id, look_id)): Path<(i64, i64)>) -> ApiResult<(StatusCode, Json<LookResponse>)> {
    Ok((StatusCode::CREATED, Json(LookResponse::from(&state.services.looks.duplicate(id, look_id)?))))
}

async fn record_look(
    State(state): State<AppState>,
    Path((id, look_id)): Path<(i64, i64)>,
    body: axum::body::Bytes,
) -> ApiResult<Json<LookResponse>> {
    let options = optional_body::<RecordRequest>(&body)?.unwrap_or_default().to_options()?;
    Ok(Json(LookResponse::from(&state.services.looks.record(id, look_id, &options)?)))
}

/// A JSON body that may also be missing.
pub fn optional_body<T: DeserializeOwned>(body: &[u8]) -> ApiResult<Option<T>> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    serde_json::from_slice(body).map_err(|e| invalid(format!("Request body does not fit: {e}")))
}

async fn revisions(State(state): State<AppState>, Path((id, look_id)): Path<(i64, i64)>) -> ApiResult<Json<Vec<RevisionResponse>>> {
    Ok(Json(state.services.looks.revisions(id, look_id)?.iter().map(RevisionResponse::from).collect()))
}

async fn restore_revision(
    State(state): State<AppState>,
    Path((id, look_id, revision_id)): Path<(i64, i64, i64)>,
) -> ApiResult<Json<LookResponse>> {
    Ok(Json(LookResponse::from(&state.services.looks.restore(id, look_id, revision_id)?)))
}

async fn load_look(State(state): State<AppState>, Path((id, look_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.looks.load_into_programmer(id, look_id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_look(State(state): State<AppState>, Path((id, look_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.looks.delete(id, look_id)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- compositions --------------------------------------------------------------------------------------------

fn seconds(ms: Option<i64>, fallback_ms: i64) -> f64 {
    ms.unwrap_or(fallback_ms) as f64 / 1000.0
}

fn ms(seconds: f64) -> i64 {
    (seconds * 1000.0).round() as i64
}

/// An enum value by its lower-case name, e.g. `ping_pong`.
fn enum_value<E: DeserializeOwned>(value: Option<&str>, field: &str, allowed: &[&str], fallback: E) -> ApiResult<E> {
    let Some(value) = value else { return Ok(fallback) };
    serde_json::from_value(Value::String(value.to_lowercase()))
        .map_err(|_| invalid(format!("{field} must be one of [{}], was '{value}'", allowed.join(", "))))
}

fn enum_name<E: Serialize>(value: &E) -> String {
    match serde_json::to_value(value) {
        Ok(Value::String(name)) => name,
        _ => String::new(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositionRequest {
    pub(crate) name: Option<String>,
    pub(crate) fade_ms: Option<i64>,
    pub(crate) hold_ms: Option<i64>,
    pub(crate) play_mode: Option<String>,
    pub(crate) intensity_mode: Option<String>,
    pub(crate) steps: Option<Vec<StepDto>>,
    pub(crate) folder: Option<String>,
}

impl CompositionRequest {
    pub fn to_spec(&self, generator: Option<GeneratorSettings>, current_folder: Option<&str>) -> ApiResult<CompositionSpec> {
        let play_mode = match &self.play_mode {
            None => PlayMode::Loop,
            Some(mode) => PlayMode::from_id(mode)?,
        };
        let intensity_mode = enum_value(self.intensity_mode.as_deref(), "intensityMode", &["absolute", "relative"], IntensityMode::Absolute)?;
        Ok(CompositionSpec::new(
            self.name.as_deref().unwrap_or(""),
            seconds(self.fade_ms, 1000),
            seconds(self.hold_ms, 2000),
            play_mode,
            intensity_mode,
            generator,
            self.folder.as_deref().or(current_folder),
        )?)
    }

    pub fn to_steps(&self) -> ApiResult<Vec<CompositionStep>> {
        self.steps.iter().flatten().map(StepDto::to_step).collect()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepDto {
    pub(crate) look_id: Option<i64>,
    pub(crate) fade_ms: Option<i64>,
    pub(crate) hold_ms: Option<i64>,
    pub(crate) parallel: Option<bool>,
}

impl StepDto {
    fn to_step(&self) -> ApiResult<CompositionStep> {
        let Some(look_id) = self.look_id else { return Err(invalid("lookId of a step is missing")) };
        Ok(CompositionStep::new(
            look_id,
            self.fade_ms.map(|ms| ms as f64 / 1000.0),
            self.hold_ms.map(|ms| ms as f64 / 1000.0),
            self.parallel == Some(true),
        )?)
    }

    fn from(step: &CompositionStep) -> Self {
        Self {
            look_id: Some(step.look_id),
            fade_ms: step.fade_seconds.map(ms),
            hold_ms: step.hold_seconds.map(ms),
            parallel: Some(step.parallel),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TargetDto {
    pub(crate) group_id: Option<i64>,
    pub(crate) fixture_ids: Option<Vec<i64>>,
}

impl TargetDto {
    pub fn to_target(&self) -> ApiResult<Target> {
        match (self.group_id, &self.fixture_ids) {
            (Some(group_id), None) => Ok(Target::Group { group_id }),
            (None, Some(ids)) => Ok(Target::fixtures(ids.clone())?),
            _ => Err(invalid("target needs either groupId or fixtureIds")),
        }
    }

    pub fn from(target: &Target) -> Self {
        match target {
            Target::Group { group_id } => Self { group_id: Some(*group_id), fixture_ids: None },
            Target::Fixtures { fixture_ids } => Self { group_id: None, fixture_ids: Some(fixture_ids.clone()) },
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratorDto {
    pub(crate) kind: Option<String>,
    pub(crate) params: Option<Value>,
    pub(crate) target: Option<TargetDto>,
    pub(crate) per_head: Option<bool>,
}

impl GeneratorDto {
    pub fn to_settings(&self) -> ApiResult<GeneratorSettings> {
        let Some(target) = &self.target else { return Err(invalid("target needs either groupId or fixtureIds")) };
        Ok(GeneratorSettings {
            effect: effect(self.kind.as_deref().unwrap_or(""), self.params.as_ref())?,
            target: target.to_target()?,
            per_head: self.per_head == Some(true),
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratorResponse {
    pub(crate) kind: &'static str,
    pub(crate) params: Value,
    pub(crate) target: TargetDto,
    pub(crate) per_head: bool,
}

pub fn generator_response(settings: &GeneratorSettings) -> GeneratorResponse {
    let params = match &settings.effect {
        Effect::Chase(c) => serde_json::json!({
            "stepMs": ms(c.step_seconds), "width": c.width, "direction": enum_name(&c.direction),
            "softness": c.softness, "min": c.min, "max": c.max,
        }),
        Effect::ColorCycle(c) => serde_json::json!({
            "colors": c.colors.iter().map(|color| color.to_hex()).collect::<Vec<_>>(),
            "holdMs": ms(c.hold_seconds), "fadeMs": ms(c.fade_seconds), "spread": c.spread, "intensity": c.intensity,
        }),
        Effect::Rainbow(r) => serde_json::json!({
            "cycleMs": ms(r.cycle_seconds), "saturation": r.saturation, "spread": r.spread, "intensity": r.intensity,
        }),
        Effect::Wave(w) => serde_json::json!({
            "shape": enum_name(&w.shape), "periodMs": ms(w.period_seconds), "min": w.min, "max": w.max, "spread": w.spread,
        }),
        Effect::Flicker(f) => serde_json::json!({
            "character": enum_name(&f.character), "strength": f.strength, "speed": f.speed, "seed": f.seed,
        }),
    };
    GeneratorResponse {
        kind: settings.effect.kind().id(),
        params,
        target: TargetDto::from(&settings.target),
        per_head: settings.per_head,
    }
}

// parameters per kind, all optional with defaults

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChaseParams {
    step_ms: Option<i64>,
    width: Option<i64>,
    direction: Option<String>,
    softness: Option<f64>,
    min: Option<f64>,
    max: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ColorCycleParams {
    colors: Option<Vec<String>>,
    hold_ms: Option<i64>,
    fade_ms: Option<i64>,
    spread: Option<f64>,
    intensity: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RainbowParams {
    cycle_ms: Option<i64>,
    saturation: Option<f64>,
    spread: Option<f64>,
    intensity: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WaveParams {
    shape: Option<String>,
    period_ms: Option<i64>,
    min: Option<f64>,
    max: Option<f64>,
    spread: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct FlickerParams {
    character: Option<String>,
    strength: Option<f64>,
    speed: Option<f64>,
    seed: Option<i64>,
}

fn read_params<T: DeserializeOwned + Default>(kind: &str, params: Option<&Value>) -> ApiResult<T> {
    match params {
        None | Some(Value::Null) => Ok(T::default()),
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| invalid(format!("Invalid params for {kind}: {e}"))),
    }
}

fn parse_color(hex: &str) -> ApiResult<Color> {
    let valid = hex.len() == 7 && hex.starts_with('#') && hex[1..].chars().all(|c| c.is_ascii_hexdigit());
    match Color::parse_hex(hex) {
        Some(color) if valid => Ok(color),
        _ => Err(invalid(format!("colors must look like #ff8800, was '{hex}'"))),
    }
}

pub fn effect(kind: &str, params: Option<&Value>) -> ApiResult<Effect> {
    let or = |value: Option<f64>, fallback: f64| value.unwrap_or(fallback);
    Ok(match PatternKind::from_id(kind)? {
        PatternKind::Chase => {
            let p: ChaseParams = read_params(kind, params)?;
            let direction = enum_value(p.direction.as_deref(), "direction", &["backward", "forward", "ping_pong", "random"], ChaseDirection::Forward)?;
            Effect::Chase(Chase::new(seconds(p.step_ms, 500), p.width.unwrap_or(1), direction, or(p.softness, 0.0), or(p.min, 0.0), or(p.max, 1.0))?)
        }
        PatternKind::ColorCycle => {
            let p: ColorCycleParams = read_params(kind, params)?;
            let colors = match &p.colors {
                None => vec![parse_color("#ff0000")?, parse_color("#0000ff")?],
                Some(colors) => colors.iter().map(|c| parse_color(c)).collect::<ApiResult<Vec<_>>>()?,
            };
            Effect::ColorCycle(ColorCycle::new(colors, seconds(p.hold_ms, 2000), seconds(p.fade_ms, 1000), or(p.spread, 0.0), or(p.intensity, 1.0))?)
        }
        PatternKind::Rainbow => {
            let p: RainbowParams = read_params(kind, params)?;
            Effect::Rainbow(Rainbow::new(seconds(p.cycle_ms, 10_000), or(p.saturation, 1.0), or(p.spread, 0.0), or(p.intensity, 1.0))?)
        }
        PatternKind::Wave => {
            let p: WaveParams = read_params(kind, params)?;
            let shape = enum_value(p.shape.as_deref(), "shape", &["sawtooth", "sine", "square", "triangle"], WaveShape::Sine)?;
            Effect::Wave(Wave::new(shape, seconds(p.period_ms, 2000), or(p.min, 0.0), or(p.max, 1.0), or(p.spread, 0.0))?)
        }
        PatternKind::Flicker => {
            let p: FlickerParams = read_params(kind, params)?;
            let character = enum_value(p.character.as_deref(), "character", &["broken_tube", "candle", "fire"], FlickerCharacter::Candle)?;
            Effect::Flicker(Flicker::new(character, or(p.strength, 0.5), or(p.speed, 1.0), p.seed.unwrap_or(1))?)
        }
        PatternKind::Steps | PatternKind::Move => return Err(invalid(format!("{kind} is not an effect"))),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompositionResponse {
    pub(crate) id: i64,
    pub(crate) name: String,
    pub(crate) fade_ms: i64,
    pub(crate) hold_ms: i64,
    pub(crate) play_mode: &'static str,
    pub(crate) intensity_mode: &'static str,
    pub(crate) generator: Option<GeneratorResponse>,
    pub(crate) steps: Vec<StepDto>,
    pub(crate) folder: String,
}

impl CompositionResponse {
    pub fn from(composition: &Composition) -> Self {
        let spec = &composition.spec;
        Self {
            id: composition.id,
            name: spec.name.clone(),
            fade_ms: ms(spec.fade_seconds),
            hold_ms: ms(spec.hold_seconds),
            play_mode: spec.play_mode.id(),
            intensity_mode: spec.intensity_mode.id(),
            generator: spec.generator.as_ref().map(generator_response),
            steps: composition.steps.iter().map(StepDto::from).collect(),
            folder: spec.folder.clone(),
        }
    }
}

async fn compositions(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<CompositionResponse>>> {
    Ok(Json(state.services.compositions.compositions(id)?.iter().map(CompositionResponse::from).collect()))
}

async fn composition(State(state): State<AppState>, Path((id, composition_id)): Path<(i64, i64)>) -> ApiResult<Json<CompositionResponse>> {
    Ok(Json(CompositionResponse::from(&state.services.compositions.composition(id, composition_id)?)))
}

async fn create_composition(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<CompositionRequest>,
) -> ApiResult<(StatusCode, Json<CompositionResponse>)> {
    let composition = state.services.compositions.create(id, request.to_spec(None, None)?, request.to_steps()?)?;
    Ok((StatusCode::CREATED, Json(CompositionResponse::from(&composition))))
}

async fn update_composition(
    State(state): State<AppState>,
    Path((id, composition_id)): Path<(i64, i64)>,
    Body(request): Body<CompositionRequest>,
) -> ApiResult<Json<CompositionResponse>> {
    let compositions = &state.services.compositions;
    let stored = compositions.composition(id, composition_id)?.spec;
    let spec = request.to_spec(stored.generator.clone(), Some(&stored.folder))?;
    Ok(Json(CompositionResponse::from(&compositions.update(id, composition_id, spec, request.to_steps()?)?)))
}

async fn duplicate_composition(
    State(state): State<AppState>,
    Path((id, composition_id)): Path<(i64, i64)>,
) -> ApiResult<(StatusCode, Json<CompositionResponse>)> {
    let composition = state.services.compositions.duplicate(id, composition_id)?;
    Ok((StatusCode::CREATED, Json(CompositionResponse::from(&composition))))
}

async fn record_step(State(state): State<AppState>, Path((id, composition_id)): Path<(i64, i64)>) -> ApiResult<Json<CompositionResponse>> {
    Ok(Json(CompositionResponse::from(&state.services.compositions.record_step(id, composition_id)?)))
}

async fn generate(
    State(state): State<AppState>,
    Path((id, composition_id)): Path<(i64, i64)>,
    Body(request): Body<GeneratorDto>,
) -> ApiResult<Json<CompositionResponse>> {
    let composition = state.services.compositions.generate(id, composition_id, request.to_settings()?)?;
    Ok(Json(CompositionResponse::from(&composition)))
}

async fn delete_composition(State(state): State<AppState>, Path((id, composition_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.compositions.delete(id, composition_id)?;
    Ok(StatusCode::NO_CONTENT)
}

// --- stage preview -------------------------------------------------------------------------------------------

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StagePreviewResponse {
    pub(crate) composition_id: Option<i64>,
    pub(crate) move_id: Option<i64>,
    pub(crate) scene_id: Option<i64>,
    pub(crate) marker: Option<String>,
    pub(crate) fade: Option<FadeResponse>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FadeResponse {
    pub(crate) elapsed_ms: i64,
    pub(crate) fade_in_ms: i64,
    pub(crate) fade_out_ms: i64,
    pub(crate) delay_ms: i64,
}

impl StagePreviewResponse {
    pub fn from(status: StagePreviewStatus) -> Self {
        Self {
            composition_id: status.composition_id,
            move_id: status.move_id,
            scene_id: status.scene_id,
            marker: status.marker,
            fade: status.fade.map(|f| FadeResponse {
                elapsed_ms: millis(f.elapsed),
                fade_in_ms: millis(f.fade_in),
                fade_out_ms: millis(f.fade_out),
                delay_ms: millis(f.delay),
            }),
        }
    }
}

#[derive(Deserialize)]
pub struct MarkerQuery {
    pub(crate) marker: Option<String>,
}

fn preview(state: &AppState) -> Json<StagePreviewResponse> {
    Json(StagePreviewResponse::from(state.services.preview.status()))
}

async fn preview_status(State(state): State<AppState>) -> Json<StagePreviewResponse> {
    preview(&state)
}

async fn stop_preview(State(state): State<AppState>) -> Json<StagePreviewResponse> {
    state.services.preview.stop_on_stage();
    preview(&state)
}

async fn show_composition(State(state): State<AppState>, Path((id, composition_id)): Path<(i64, i64)>) -> ApiResult<Json<StagePreviewResponse>> {
    state.services.preview.show_on_stage(id, composition_id)?;
    Ok(preview(&state))
}

async fn show_move(State(state): State<AppState>, Path((id, move_id)): Path<(i64, i64)>) -> ApiResult<Json<StagePreviewResponse>> {
    state.services.preview.show_move_on_stage(id, move_id)?;
    Ok(preview(&state))
}

async fn show_scene(
    State(state): State<AppState>,
    Path((id, scene_id)): Path<(i64, i64)>,
    Query(query): Query<MarkerQuery>,
) -> ApiResult<Json<StagePreviewResponse>> {
    state.services.preview.show_scene_on_stage(id, scene_id, query.marker)?;
    Ok(preview(&state))
}

async fn fade_in(
    State(state): State<AppState>,
    Path((id, scene_id)): Path<(i64, i64)>,
    Query(query): Query<MarkerQuery>,
) -> ApiResult<Json<StagePreviewResponse>> {
    state.services.preview.fade_in(id, scene_id, query.marker)?;
    Ok(preview(&state))
}

