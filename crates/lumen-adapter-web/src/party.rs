//! Party mode: the live fields, the beat and the matrix of a project.

use std::collections::BTreeSet;

use axum::extract::{Path, State};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use lumen_application::party::PartyStatus;
use lumen_domain::composition::KeyMode;
use lumen_domain::party::{PartyCell, PartyFader, PartyFaderKind, PartyMatrix, PartyPage, PartyPlace, PartyPoint};

use crate::error::{invalid, ApiResult, Body};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/party", get(status))
        .route("/api/party/pages/{page}/cells/{row}/{column}/press", post(press))
        .route("/api/party/pages/{page}/cells/{row}/{column}/release", post(release))
        .route("/api/party/pages/{page}/cells/{row}/{column}/slide", post(slide))
        .route("/api/party/clear", post(clear))
        .route("/api/party/beat/tap", post(tap_beat))
        .route("/api/party/beat/bpm", post(set_bpm))
        .route("/api/party/speed", post(set_speed))
        .route("/api/projects/{id}/party-matrix", get(matrix).put(save_matrix))
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PartyResponse {
    pub(crate) on: Vec<PlaceDto>,
    pub(crate) points: Vec<FaderPointDto>,
    pub(crate) bpm: f64,
    pub(crate) beat_origin: i64,
    pub(crate) speed: f64,
}

#[derive(Serialize, Clone)]
pub struct PlaceDto {
    pub(crate) page: u32,
    pub(crate) row: u32,
    pub(crate) column: u32,
}

#[derive(Serialize, Clone)]
pub struct FaderPointDto {
    pub(crate) page: u32,
    pub(crate) row: u32,
    pub(crate) column: u32,
    pub(crate) x: f64,
    pub(crate) y: f64,
}

fn order(place: &PartyPlace) -> (u32, u32, u32) {
    (place.page, place.row, place.column)
}

impl PartyResponse {
    pub fn from(status: &PartyStatus) -> Self {
        let mut on = status.on.clone();
        on.sort_by_key(order);
        let mut points = status.fader_points.clone();
        points.sort_by_key(|(place, _)| order(place));
        Self {
            on: on.iter().map(|p| PlaceDto { page: p.page, row: p.row, column: p.column }).collect(),
            points: points
                .iter()
                .map(|(p, point)| FaderPointDto { page: p.page, row: p.row, column: p.column, x: point.x, y: point.y })
                .collect(),
            bpm: status.bpm,
            beat_origin: status.beat_origin,
            speed: status.speed,
        }
    }
}

fn answer(state: &AppState) -> ApiResult<Json<PartyResponse>> {
    Ok(Json(PartyResponse::from(&state.services.party.status())))
}

async fn status(State(state): State<AppState>) -> ApiResult<Json<PartyResponse>> {
    answer(&state)
}

type PlacePath = Path<(u32, u32, u32)>;

fn place((page, row, column): (u32, u32, u32)) -> PartyPlace {
    PartyPlace { page, row, column }
}

async fn press(State(state): State<AppState>, Path(at): PlacePath) -> ApiResult<Json<PartyResponse>> {
    state.services.party.press(place(at))?;
    answer(&state)
}

async fn release(State(state): State<AppState>, Path(at): PlacePath) -> ApiResult<Json<PartyResponse>> {
    state.services.party.release(place(at))?;
    answer(&state)
}

#[derive(Deserialize)]
pub struct SlideRequest {
    pub(crate) x: Option<f64>,
    pub(crate) y: Option<f64>,
}

impl SlideRequest {
    pub fn to_point(&self) -> ApiResult<PartyPoint> {
        let Some(x) = self.x else { return Err(invalid("x is required")) };
        Ok(PartyPoint::new(x, self.y.unwrap_or(0.5))?)
    }
}

async fn slide(State(state): State<AppState>, Path(at): PlacePath, Body(request): Body<SlideRequest>) -> ApiResult<Json<PartyResponse>> {
    state.services.party.slide(place(at), request.to_point()?)?;
    answer(&state)
}

async fn clear(State(state): State<AppState>) -> ApiResult<Json<PartyResponse>> {
    state.services.party.clear()?;
    answer(&state)
}

async fn tap_beat(State(state): State<AppState>) -> ApiResult<Json<PartyResponse>> {
    state.services.party.tap_beat()?;
    answer(&state)
}

#[derive(Deserialize)]
pub struct BpmRequest {
    #[serde(default)]
    pub(crate) bpm: f64,
}

async fn set_bpm(State(state): State<AppState>, Body(request): Body<BpmRequest>) -> ApiResult<Json<PartyResponse>> {
    state.services.party.set_bpm(request.bpm)?;
    answer(&state)
}

#[derive(Deserialize)]
pub struct SpeedRequest {
    #[serde(default)]
    pub(crate) speed: f64,
}

async fn set_speed(State(state): State<AppState>, Body(request): Body<SpeedRequest>) -> ApiResult<Json<PartyResponse>> {
    state.services.party.set_speed(request.speed)?;
    answer(&state)
}

// --- matrix --------------------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaderDto {
    pub(crate) kind: Option<String>,
    pub(crate) fixture_ids: Option<Vec<i64>>,
}

impl FaderDto {
    fn to_fader(&self) -> ApiResult<PartyFader> {
        let kind = PartyFaderKind::parse(self.kind.as_deref().unwrap_or(""))?;
        Ok(PartyFader::new(kind, self.fixture_ids.clone().unwrap_or_default())?)
    }

    fn from(fader: &PartyFader) -> Self {
        Self { kind: Some(fader.kind.id().to_string()), fixture_ids: Some(fader.fixture_ids.clone()) }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PartyCellDto {
    #[serde(default)]
    pub(crate) row: u32,
    #[serde(default)]
    pub(crate) column: u32,
    pub(crate) label: Option<String>,
    pub(crate) scene_id: Option<i64>,
    pub(crate) composition_id: Option<i64>,
    pub(crate) move_id: Option<i64>,
    pub(crate) color: Option<String>,
    pub(crate) border_color: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) group: Option<String>,
    pub(crate) span: Option<u32>,
    pub(crate) row_span: Option<u32>,
    pub(crate) fader: Option<FaderDto>,
}

impl PartyCellDto {
    pub fn to_cell(&self) -> ApiResult<PartyCell> {
        let mode = match &self.mode {
            None => KeyMode::Toggle,
            Some(mode) => KeyMode::parse(mode)?,
        };
        let fader = match &self.fader {
            Some(fader) => Some(fader.to_fader()?),
            None => None,
        };
        Ok(PartyCell {
            row: self.row,
            column: self.column,
            label: self.label.clone(),
            scene_id: self.scene_id,
            composition_id: self.composition_id,
            move_id: self.move_id,
            color: self.color.clone().unwrap_or_else(|| PartyCell::DEFAULT_COLOR.into()),
            border_color: self.border_color.clone().unwrap_or_else(|| PartyCell::DEFAULT_BORDER.into()),
            mode,
            group: self.group.clone(),
            span: self.span.unwrap_or(1),
            row_span: self.row_span.unwrap_or(1),
            fader,
        }
        .validated()?)
    }

    pub fn from(cell: &PartyCell) -> Self {
        Self {
            row: cell.row,
            column: cell.column,
            label: cell.label.clone(),
            scene_id: cell.scene_id,
            composition_id: cell.composition_id,
            move_id: cell.move_id,
            color: Some(cell.color.clone()),
            border_color: Some(cell.border_color.clone()),
            mode: Some(cell.mode.id().to_string()),
            group: cell.group.clone(),
            span: Some(cell.span),
            row_span: Some(cell.row_span),
            fader: cell.fader.as_ref().map(FaderDto::from),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct PartyPageDto {
    pub(crate) name: Option<String>,
    pub(crate) rows: Option<u32>,
    pub(crate) columns: Option<u32>,
    pub(crate) separators: Option<Vec<u32>>,
    pub(crate) cells: Option<Vec<PartyCellDto>>,
}

impl PartyPageDto {
    fn to_page(&self) -> ApiResult<PartyPage> {
        let cells = self.cells.iter().flatten().map(PartyCellDto::to_cell).collect::<ApiResult<Vec<_>>>()?;
        let separators: BTreeSet<u32> = self.separators.iter().flatten().copied().collect();
        Ok(PartyPage::new(
            self.name.as_deref().unwrap_or(PartyPage::DEFAULT_NAME),
            self.rows.unwrap_or(4),
            self.columns.unwrap_or(4),
            separators,
            cells,
        )?)
    }

    fn from(page: &PartyPage) -> Self {
        Self {
            name: Some(page.name.clone()),
            rows: Some(page.rows),
            columns: Some(page.columns),
            separators: Some(page.separators.iter().copied().collect()),
            cells: Some(page.cells.iter().map(PartyCellDto::from).collect()),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct PartyMatrixDto {
    pub(crate) pages: Option<Vec<PartyPageDto>>,
}

impl PartyMatrixDto {
    pub fn to_matrix(&self) -> ApiResult<PartyMatrix> {
        let pages = self.pages.iter().flatten().map(PartyPageDto::to_page).collect::<ApiResult<Vec<_>>>()?;
        Ok(PartyMatrix::new(pages)?)
    }

    pub fn from(matrix: &PartyMatrix) -> Self {
        Self { pages: Some(matrix.pages.iter().map(PartyPageDto::from).collect()) }
    }
}

async fn matrix(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<PartyMatrixDto>> {
    Ok(Json(PartyMatrixDto::from(&state.services.party_matrix.matrix(id)?)))
}

async fn save_matrix(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Body(request): Body<PartyMatrixDto>,
) -> ApiResult<Json<PartyMatrixDto>> {
    let saved = state.services.party_matrix.save(id, request.to_matrix()?)?;
    Ok(Json(PartyMatrixDto::from(&saved)))
}
