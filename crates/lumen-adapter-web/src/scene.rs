//! Scenes: what they play, their keys and the sections of their script.

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use lumen_application::scene::SceneInput;
use lumen_domain::composition::KeyMode;
use lumen_domain::scene::{
    FadeCurve, MoveInDark, Scene, SceneComposition, SceneKey, SceneLook, SceneMove, SceneNumber, SceneSection,
    SceneTiming, SectionTiming,
};

use crate::composition::{optional_body, RecordRequest};
use crate::error::{invalid, ApiResult, Body};
use crate::json::{duration_ms, millis};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/scenes", get(scenes).post(create))
        .route("/api/projects/{id}/scenes/{scene_id}", put(update).delete(delete))
        .route("/api/projects/{id}/scenes/{scene_id}/duplicate", post(duplicate))
        .route("/api/projects/{id}/scenes/{scene_id}/record", post(record))
        .route("/api/projects/{id}/scenes/{scene_id}/compositions", put(set_compositions))
        .route("/api/projects/{id}/scenes/{scene_id}/sections", put(set_section))
        .route("/api/projects/{id}/scenes/{scene_id}/keys", put(set_keys))
        .route("/api/projects/{id}/scenes/{scene_id}/load", post(load))
}

fn optional_ms(ms: Option<i64>) -> Option<std::time::Duration> {
    ms.map(duration_ms)
}

/// Scene timing from the JSON fields; none = the project's.
pub fn timing(
    fade_in_ms: Option<i64>,
    fade_out_ms: Option<i64>,
    delay_ms: Option<i64>,
    fade_curve: Option<&str>,
    move_in_dark: Option<bool>,
    dim_out_ms: Option<i64>,
    travel_ms: Option<i64>,
) -> ApiResult<SceneTiming> {
    let curve = match fade_curve.filter(|c| !c.trim().is_empty()) {
        Some(curve) => Some(FadeCurve::parse(curve)?),
        None => None,
    };
    Ok(SceneTiming::new(
        optional_ms(fade_in_ms),
        optional_ms(fade_out_ms),
        duration_ms(delay_ms.unwrap_or(0)),
        curve,
        MoveInDark::new(move_in_dark == Some(true), optional_ms(dim_out_ms), optional_ms(travel_ms))?,
    )?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneRequest {
    pub(crate) number: Option<String>,
    pub(crate) name: Option<String>,
    pub(crate) cue_note: Option<String>,
    pub(crate) auto_follow_ms: Option<i64>,
    pub(crate) fade_in_ms: Option<i64>,
    pub(crate) fade_out_ms: Option<i64>,
    pub(crate) delay_ms: Option<i64>,
    pub(crate) fade_curve: Option<String>,
    pub(crate) script: Option<String>,
    pub(crate) record: Option<bool>,
    pub(crate) move_in_dark: Option<bool>,
    pub(crate) dim_out_ms: Option<i64>,
    pub(crate) travel_ms: Option<i64>,
}

impl SceneRequest {
    fn input(&self, number: Option<SceneNumber>) -> ApiResult<SceneInput> {
        Ok(SceneInput {
            number,
            name: self.name.clone().unwrap_or_default(),
            cue_note: self.cue_note.clone(),
            auto_follow: optional_ms(self.auto_follow_ms),
            timing: timing(
                self.fade_in_ms,
                self.fade_out_ms,
                self.delay_ms,
                self.fade_curve.as_deref(),
                self.move_in_dark,
                self.dim_out_ms,
                self.travel_ms,
            )?,
            script: self.script.clone().unwrap_or_default(),
        })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneCompositionDto {
    pub(crate) composition_id: Option<i64>,
    pub(crate) level: Option<f64>,
    pub(crate) speed_factor: Option<f64>,
    pub(crate) restart: Option<bool>,
    pub(crate) fade_in_ms: Option<i64>,
    pub(crate) fade_out_ms: Option<i64>,
}

impl SceneCompositionDto {
    pub fn to_use(&self) -> ApiResult<SceneComposition> {
        let Some(composition_id) = self.composition_id else { return Err(invalid("compositionId is missing")) };
        Ok(SceneComposition::new(
            composition_id,
            self.level.unwrap_or(1.0),
            self.speed_factor.unwrap_or(1.0),
            self.restart == Some(true),
            optional_ms(self.fade_in_ms),
            optional_ms(self.fade_out_ms),
        )?)
    }

    pub fn from(use_: &SceneComposition) -> Self {
        Self {
            composition_id: Some(use_.composition_id),
            level: Some(use_.level),
            speed_factor: Some(use_.speed_factor),
            restart: Some(use_.restart),
            fade_in_ms: use_.fade_in.map(millis),
            fade_out_ms: use_.fade_out.map(millis),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneLookDto {
    pub(crate) look_id: Option<i64>,
    pub(crate) level: Option<f64>,
}

impl SceneLookDto {
    pub fn to_use(&self) -> ApiResult<SceneLook> {
        let Some(look_id) = self.look_id else { return Err(invalid("lookId is missing")) };
        Ok(SceneLook::new(look_id, self.level.unwrap_or(1.0))?)
    }

    pub fn from(use_: &SceneLook) -> Self {
        Self { look_id: Some(use_.look_id), level: Some(use_.level) }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneMoveDto {
    pub(crate) move_id: Option<i64>,
}

impl SceneMoveDto {
    pub fn to_use(&self) -> ApiResult<SceneMove> {
        let Some(move_id) = self.move_id else { return Err(invalid("moveId is missing")) };
        Ok(SceneMove::of(move_id))
    }

    pub fn from(use_: &SceneMove) -> Self {
        Self { move_id: Some(use_.move_id) }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionDto {
    pub(crate) marker: Option<String>,
    pub(crate) compositions: Option<Vec<SceneCompositionDto>>,
    pub(crate) looks: Option<Vec<SceneLookDto>>,
    pub(crate) moves: Option<Vec<SceneMoveDto>>,
    pub(crate) fade_in_ms: Option<i64>,
    pub(crate) fade_out_ms: Option<i64>,
}

impl SectionDto {
    pub fn from(section: &SceneSection) -> Self {
        Self {
            marker: Some(section.marker.clone()),
            compositions: Some(section.compositions.iter().map(SceneCompositionDto::from).collect()),
            looks: Some(section.looks.iter().map(SceneLookDto::from).collect()),
            moves: Some(section.moves.iter().map(SceneMoveDto::from).collect()),
            fade_in_ms: section.timing.fade_in.map(millis),
            fade_out_ms: section.timing.fade_out.map(millis),
        }
    }

    pub fn timing(&self) -> ApiResult<SectionTiming> {
        Ok(SectionTiming::new(optional_ms(self.fade_in_ms), optional_ms(self.fade_out_ms))?)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneKeyDto {
    pub(crate) slot: Option<i64>,
    pub(crate) composition_id: Option<i64>,
    pub(crate) move_id: Option<i64>,
    pub(crate) mode: Option<String>,
    pub(crate) fade_ms: Option<i64>,
}

impl SceneKeyDto {
    pub fn to_key(&self) -> ApiResult<SceneKey> {
        let (Some(slot), true) = (self.slot, self.composition_id.is_some() || self.move_id.is_some()) else {
            return Err(invalid("slot and compositionId or moveId of a key are required"));
        };
        let mode = match &self.mode {
            None => KeyMode::Toggle,
            Some(mode) => KeyMode::parse(mode)?,
        };
        Ok(SceneKey::new(slot, self.composition_id, self.move_id, mode, duration_ms(self.fade_ms.unwrap_or(0)))?)
    }

    pub fn from(key: &SceneKey) -> Self {
        Self {
            slot: Some(i64::from(key.slot)),
            composition_id: key.composition_id,
            move_id: key.move_id,
            mode: Some(key.mode.id().to_string()),
            fade_ms: Some(millis(key.fade)),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SceneResponse {
    pub(crate) id: i64,
    pub(crate) number: String,
    pub(crate) name: String,
    pub(crate) cue_note: Option<String>,
    pub(crate) auto_follow_ms: Option<i64>,
    pub(crate) fade_in_ms: Option<i64>,
    pub(crate) fade_out_ms: Option<i64>,
    pub(crate) delay_ms: i64,
    pub(crate) fade_curve: Option<&'static str>,
    pub(crate) move_in_dark: bool,
    pub(crate) dim_out_ms: Option<i64>,
    pub(crate) travel_ms: Option<i64>,
    pub(crate) script: String,
    pub(crate) compositions: Vec<SceneCompositionDto>,
    pub(crate) keys: Vec<SceneKeyDto>,
    pub(crate) looks: Vec<SceneLookDto>,
    pub(crate) moves: Vec<SceneMoveDto>,
    pub(crate) sections: Vec<SectionDto>,
}

impl SceneResponse {
    pub fn from(scene: &Scene) -> Self {
        let spec = &scene.spec;
        let timing = &spec.timing;
        Self {
            id: scene.id,
            number: spec.number.to_string(),
            name: spec.name.clone(),
            cue_note: spec.cue_note.clone(),
            auto_follow_ms: spec.auto_follow.map(millis),
            fade_in_ms: timing.fade_in.map(millis),
            fade_out_ms: timing.fade_out.map(millis),
            delay_ms: millis(timing.delay),
            fade_curve: timing.curve.map(FadeCurve::id),
            move_in_dark: timing.move_in_dark.enabled,
            dim_out_ms: timing.move_in_dark.dim_out.map(millis),
            travel_ms: timing.move_in_dark.travel.map(millis),
            script: spec.script.clone(),
            compositions: scene.compositions.iter().map(SceneCompositionDto::from).collect(),
            keys: scene.keys.iter().map(SceneKeyDto::from).collect(),
            looks: scene.looks.iter().map(SceneLookDto::from).collect(),
            moves: scene.moves.iter().map(SceneMoveDto::from).collect(),
            sections: scene.sections.iter().map(SectionDto::from).collect(),
        }
    }
}

fn parse_number(number: Option<&str>) -> ApiResult<Option<SceneNumber>> {
    match number.filter(|n| !n.trim().is_empty()) {
        Some(number) => Ok(Some(SceneNumber::parse(number)?)),
        None => Ok(None),
    }
}

async fn scenes(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<SceneResponse>>> {
    Ok(Json(state.services.scenes.scenes(id)?.iter().map(SceneResponse::from).collect()))
}

async fn create(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<SceneRequest>,
) -> ApiResult<(StatusCode, Json<SceneResponse>)> {
    let input = request.input(parse_number(request.number.as_deref())?)?;
    let scene = state.services.scenes.create(id, input, request.record == Some(true))?;
    Ok((StatusCode::CREATED, Json(SceneResponse::from(&scene))))
}

async fn update(
    State(state): State<AppState>,
    Path((id, scene_id)): Path<(i64, i64)>,
    Body(request): Body<SceneRequest>,
) -> ApiResult<Json<SceneResponse>> {
    let Some(number) = &request.number else { return Err(invalid("number is missing")) };
    let number = SceneNumber::parse(number)?;
    let scene = state.services.scenes.update(id, scene_id, number, request.input(Some(number))?)?;
    Ok(Json(SceneResponse::from(&scene)))
}

#[derive(Deserialize)]
pub struct DuplicateRequest {
    pub(crate) number: Option<String>,
}

async fn duplicate(
    State(state): State<AppState>,
    Path((id, scene_id)): Path<(i64, i64)>,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<SceneResponse>)> {
    let request = optional_body::<DuplicateRequest>(&body)?;
    let number = parse_number(request.as_ref().and_then(|r| r.number.as_deref()))?;
    let scene = state.services.scenes.duplicate(id, scene_id, number)?;
    Ok((StatusCode::CREATED, Json(SceneResponse::from(&scene))))
}

async fn record(State(state): State<AppState>, Path((id, scene_id)): Path<(i64, i64)>, body: Bytes) -> ApiResult<Json<SceneResponse>> {
    let options = optional_body::<RecordRequest>(&body)?.unwrap_or_default().to_options()?;
    Ok(Json(SceneResponse::from(&state.services.scenes.record(id, scene_id, &options)?)))
}

async fn set_compositions(
    State(state): State<AppState>,
    Path((id, scene_id)): Path<(i64, i64)>,
    Body(uses): Body<Vec<SceneCompositionDto>>,
) -> ApiResult<Json<SceneResponse>> {
    let uses = uses.iter().map(SceneCompositionDto::to_use).collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(SceneResponse::from(&state.services.scenes.set_compositions(id, scene_id, uses)?)))
}

async fn set_section(
    State(state): State<AppState>,
    Path((id, scene_id)): Path<(i64, i64)>,
    Body(section): Body<SectionDto>,
) -> ApiResult<Json<SceneResponse>> {
    let compositions = section.compositions.iter().flatten().map(SceneCompositionDto::to_use).collect::<ApiResult<Vec<_>>>()?;
    let looks = section.looks.iter().flatten().map(SceneLookDto::to_use).collect::<ApiResult<Vec<_>>>()?;
    let moves = section.moves.iter().flatten().map(SceneMoveDto::to_use).collect::<ApiResult<Vec<_>>>()?;
    let scene = state.services.scenes.set_section(
        id,
        scene_id,
        section.marker.as_deref().unwrap_or(""),
        compositions,
        looks,
        moves,
        section.timing()?,
    )?;
    Ok(Json(SceneResponse::from(&scene)))
}

async fn set_keys(
    State(state): State<AppState>,
    Path((id, scene_id)): Path<(i64, i64)>,
    Body(keys): Body<Vec<SceneKeyDto>>,
) -> ApiResult<Json<SceneResponse>> {
    let keys = keys.iter().map(SceneKeyDto::to_key).collect::<ApiResult<Vec<_>>>()?;
    Ok(Json(SceneResponse::from(&state.services.scenes.set_keys(id, scene_id, keys)?)))
}

async fn load(State(state): State<AppState>, Path((id, scene_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.scenes.load_into_programmer(id, scene_id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete(State(state): State<AppState>, Path((id, scene_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.scenes.delete(id, scene_id)?;
    Ok(StatusCode::NO_CONTENT)
}
