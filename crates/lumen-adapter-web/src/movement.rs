//! Figures, moves and quick setup. Pan and tilt are shown in DMX units (0–255), sizes in percent.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use lumen_application::quicksetup::{PartyTarget, QuickSetupRequest, QuickSetupResult};
use lumen_domain::movement::{Figure, FigurePoint, FigureSpec, Move, MoveFixture, MoveRepeat, MoveSpec, OnceStart};

use crate::error::{invalid, ApiResult, Body};
use crate::AppState;

const DMX: f64 = 255.0;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/figures", get(figures).post(create_figure))
        .route("/api/projects/{id}/figures/{figure_id}", get(figure).put(update_figure).delete(delete_figure))
        .route("/api/projects/{id}/figures/{figure_id}/duplicate", post(duplicate_figure))
        .route("/api/projects/{id}/moves", get(moves).post(create_move))
        .route("/api/projects/{id}/moves/record-position", post(record_position))
        .route("/api/projects/{id}/moves/{move_id}", get(movement).put(update_move).delete(delete_move))
        .route("/api/projects/{id}/moves/{move_id}/duplicate", post(duplicate_move))
        .route("/api/projects/{id}/quick-setup", post(quick_setup))
}

#[derive(Serialize, Deserialize, Clone, Copy)]
pub struct PointDto {
    x: f64,
    y: f64,
}

impl PointDto {
    fn to_point(self) -> ApiResult<FigurePoint> {
        Ok(FigurePoint::of_dmx(self.x, self.y)?)
    }

    fn from(point: &FigurePoint) -> Self {
        Self { x: point.x * DMX, y: point.y * DMX }
    }
}

#[derive(Deserialize)]
pub struct FigureRequest {
    name: Option<String>,
    closed: Option<bool>,
    points: Option<Vec<PointDto>>,
}

impl FigureRequest {
    pub fn to_spec(&self) -> ApiResult<FigureSpec> {
        let points = self.points.iter().flatten().map(|p| p.to_point()).collect::<ApiResult<Vec<_>>>()?;
        Ok(FigureSpec::new(self.name.as_deref().unwrap_or(""), self.closed != Some(false), points)?)
    }
}

#[derive(Serialize)]
pub struct FigureResponse {
    id: i64,
    name: String,
    closed: bool,
    points: Vec<PointDto>,
}

impl FigureResponse {
    pub fn from(figure: &Figure) -> Self {
        Self {
            id: figure.id,
            name: figure.spec.name.clone(),
            closed: figure.spec.closed,
            points: figure.spec.points.iter().map(PointDto::from).collect(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveFixtureDto {
    fixture_id: Option<i64>,
    shift_x: Option<f64>,
    shift_y: Option<f64>,
    mirror_x: Option<bool>,
    mirror_y: Option<bool>,
    reverse: Option<bool>,
}

impl MoveFixtureDto {
    fn to_fixture(&self) -> ApiResult<MoveFixture> {
        let Some(fixture_id) = self.fixture_id else { return Err(invalid("fixtureId of a move fixture is missing")) };
        Ok(MoveFixture::new(
            fixture_id,
            self.shift_x.unwrap_or(0.0) / DMX,
            self.shift_y.unwrap_or(0.0) / DMX,
            self.mirror_x == Some(true),
            self.mirror_y == Some(true),
            self.reverse == Some(true),
        )?)
    }

    fn from(fixture: &MoveFixture) -> Self {
        Self {
            fixture_id: Some(fixture.fixture_id),
            shift_x: Some(fixture.shift_x * DMX),
            shift_y: Some(fixture.shift_y * DMX),
            mirror_x: Some(fixture.mirror_x),
            mirror_y: Some(fixture.mirror_y),
            reverse: Some(fixture.reverse),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveRequest {
    name: Option<String>,
    figure_id: Option<i64>,
    fixtures: Option<Vec<MoveFixtureDto>>,
    size_x: Option<f64>,
    size_y: Option<f64>,
    shift_x: Option<f64>,
    shift_y: Option<f64>,
    rotation: Option<f64>,
    duration_ms: Option<i64>,
    repeat: Option<String>,
    step_offset: Option<i64>,
    once_start: Option<String>,
}

impl MoveRequest {
    pub fn to_spec(&self) -> ApiResult<MoveSpec> {
        let Some(figure_id) = self.figure_id else { return Err(invalid("figureId is missing")) };
        let fixtures = self.fixtures.iter().flatten().map(MoveFixtureDto::to_fixture).collect::<ApiResult<Vec<_>>>()?;
        let repeat = match &self.repeat {
            None => MoveRepeat::Loop,
            Some(repeat) => MoveRepeat::from_id(repeat)?,
        };
        let once_start = match &self.once_start {
            None => OnceStart::Sequential,
            Some(start) => OnceStart::from_id(start)?,
        };
        Ok(MoveSpec::new(
            self.name.as_deref().unwrap_or(""),
            figure_id,
            fixtures,
            self.size_x.unwrap_or(100.0) / 100.0,
            self.size_y.unwrap_or(100.0) / 100.0,
            self.shift_x.unwrap_or(0.0) / DMX,
            self.shift_y.unwrap_or(0.0) / DMX,
            self.rotation.unwrap_or(0.0),
            self.duration_ms.map_or(MoveSpec::DEFAULT_DURATION, |ms| ms as f64 / 1000.0),
            repeat,
            self.step_offset.unwrap_or(0),
            once_start,
        )?)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveResponse {
    id: i64,
    name: String,
    figure_id: i64,
    fixtures: Vec<MoveFixtureDto>,
    size_x: f64,
    size_y: f64,
    shift_x: f64,
    shift_y: f64,
    rotation: f64,
    duration_ms: i64,
    repeat: &'static str,
    step_offset: u32,
    once_start: &'static str,
}

impl MoveResponse {
    pub fn from(movement: &Move) -> Self {
        let spec = &movement.spec;
        Self {
            id: movement.id,
            name: spec.name.clone(),
            figure_id: spec.figure_id,
            fixtures: spec.fixtures.iter().map(MoveFixtureDto::from).collect(),
            size_x: spec.size_x * 100.0,
            size_y: spec.size_y * 100.0,
            shift_x: spec.shift_x * DMX,
            shift_y: spec.shift_y * DMX,
            rotation: spec.rotation_degrees,
            duration_ms: (spec.duration_seconds * 1000.0).round() as i64,
            repeat: spec.repeat.id(),
            step_offset: spec.step_offset,
            once_start: spec.once_start.id(),
        }
    }
}

async fn figures(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<FigureResponse>>> {
    Ok(Json(state.services.figures.figures(id)?.iter().map(FigureResponse::from).collect()))
}

async fn figure(State(state): State<AppState>, Path((id, figure_id)): Path<(i64, i64)>) -> ApiResult<Json<FigureResponse>> {
    Ok(Json(FigureResponse::from(&state.services.figures.figure(id, figure_id)?)))
}

async fn create_figure(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<FigureRequest>,
) -> ApiResult<(StatusCode, Json<FigureResponse>)> {
    let figure = state.services.figures.create(id, request.to_spec()?)?;
    Ok((StatusCode::CREATED, Json(FigureResponse::from(&figure))))
}

async fn update_figure(
    State(state): State<AppState>,
    Path((id, figure_id)): Path<(i64, i64)>,
    Body(request): Body<FigureRequest>,
) -> ApiResult<Json<FigureResponse>> {
    Ok(Json(FigureResponse::from(&state.services.figures.update(id, figure_id, request.to_spec()?)?)))
}

async fn duplicate_figure(
    State(state): State<AppState>,
    Path((id, figure_id)): Path<(i64, i64)>,
) -> ApiResult<(StatusCode, Json<FigureResponse>)> {
    Ok((StatusCode::CREATED, Json(FigureResponse::from(&state.services.figures.duplicate(id, figure_id)?))))
}

async fn delete_figure(State(state): State<AppState>, Path((id, figure_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.figures.delete(id, figure_id)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn moves(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<MoveResponse>>> {
    Ok(Json(state.services.moves.moves(id)?.iter().map(MoveResponse::from).collect()))
}

async fn movement(State(state): State<AppState>, Path((id, move_id)): Path<(i64, i64)>) -> ApiResult<Json<MoveResponse>> {
    Ok(Json(MoveResponse::from(&state.services.moves.movement(id, move_id)?)))
}

async fn create_move(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<MoveRequest>,
) -> ApiResult<(StatusCode, Json<MoveResponse>)> {
    let movement = state.services.moves.create(id, request.to_spec()?)?;
    Ok((StatusCode::CREATED, Json(MoveResponse::from(&movement))))
}

async fn update_move(
    State(state): State<AppState>,
    Path((id, move_id)): Path<(i64, i64)>,
    Body(request): Body<MoveRequest>,
) -> ApiResult<Json<MoveResponse>> {
    Ok(Json(MoveResponse::from(&state.services.moves.update(id, move_id, request.to_spec()?)?)))
}

async fn duplicate_move(State(state): State<AppState>, Path((id, move_id)): Path<(i64, i64)>) -> ApiResult<(StatusCode, Json<MoveResponse>)> {
    Ok((StatusCode::CREATED, Json(MoveResponse::from(&state.services.moves.duplicate(id, move_id)?))))
}

async fn delete_move(State(state): State<AppState>, Path((id, move_id)): Path<(i64, i64)>) -> ApiResult<StatusCode> {
    state.services.moves.delete(id, move_id)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordPositionRequest {
    move_id: Option<i64>,
    name: Option<String>,
    fixture_ids: Option<Vec<i64>>,
}

async fn record_position(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<RecordPositionRequest>,
) -> ApiResult<Json<MoveResponse>> {
    let movement = state.services.moves.record_position(
        id,
        request.move_id,
        request.name.as_deref().unwrap_or(""),
        &request.fixture_ids.unwrap_or_default(),
    )?;
    Ok(Json(MoveResponse::from(&movement)))
}

// --- quick setup ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickSetupBody {
    fixture_ids: Option<Vec<i64>>,
    name: Option<String>,
    intensity: Option<bool>,
    colors: Option<bool>,
    moves: Option<bool>,
    party_buttons: Option<bool>,
    gradients: Option<bool>,
    party_page: Option<usize>,
    new_party_page: Option<bool>,
}

#[derive(Serialize)]
pub struct Made {
    id: i64,
    name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickSetupResponse {
    name: String,
    looks: Vec<Made>,
    compositions: Vec<Made>,
    moves: Vec<Made>,
    presets: Vec<Made>,
    party_page: Option<usize>,
    party_rows: Vec<u32>,
    notes: Vec<String>,
}

impl QuickSetupResponse {
    fn from(result: QuickSetupResult) -> Self {
        Self {
            name: result.name,
            looks: result.looks.iter().map(|l| Made { id: l.id, name: l.spec.name.clone() }).collect(),
            compositions: result.compositions.iter().map(|c| Made { id: c.id, name: c.spec.name.clone() }).collect(),
            moves: result.moves.iter().map(|m| Made { id: m.id, name: m.spec.name.clone() }).collect(),
            presets: result.presets.iter().map(|p| Made { id: p.id, name: p.spec.name.clone() }).collect(),
            party_page: result.party_page,
            party_rows: result.party_rows,
            notes: result.notes,
        }
    }
}

async fn quick_setup(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(body): Body<QuickSetupBody>,
) -> ApiResult<Json<QuickSetupResponse>> {
    let new_page = body.new_party_page == Some(true);
    let party_page = match (body.party_page, new_page) {
        (Some(_), true) => return Err(invalid("choose an existing page or a new one, not both")),
        (Some(page), false) => PartyTarget::Page(page),
        (None, true) => PartyTarget::NewPage,
        (None, false) => PartyTarget::FirstWithRoom,
    };
    let request = QuickSetupRequest {
        fixture_ids: body.fixture_ids.unwrap_or_default(),
        name: body.name,
        intensity: body.intensity == Some(true),
        colors: body.colors == Some(true),
        moves: body.moves == Some(true),
        party_buttons: body.party_buttons == Some(true),
        gradients: body.gradients == Some(true),
        party_page,
    };
    Ok(Json(QuickSetupResponse::from(state.services.quick_setup.set_up(id, request)?)))
}
