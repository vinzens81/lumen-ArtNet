//! Show playback (GO, keys, faders, script), the operating mode and the fader bar of a project.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use lumen_application::playback::PlaybackStatus;
use lumen_domain::composition::{Fader, FaderStatus, KeyStatus};
use lumen_domain::output::OperatingMode;

use crate::error::{invalid, ApiResult, Body};
use crate::json::millis;
use crate::session::{require_unlocked, SessionId};
use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/playback", get(status))
        .route("/api/playback/go", post(go))
        .route("/api/playback/back", post(back))
        .route("/api/playback/pause", post(pause))
        .route("/api/playback/stop", post(stop))
        .route("/api/playback/finish", post(finish))
        .route("/api/playback/resume", post(resume).delete(dismiss_resume))
        .route("/api/playback/keys/{slot}/press", post(press_key))
        .route("/api/playback/keys/{slot}/release", post(release_key))
        .route("/api/playback/faders/{slot}", put(set_fader))
        .route("/api/playback/next", put(set_next))
        .route("/api/playback/script", put(set_script_line))
        .route("/api/mode", get(mode).put(set_mode))
        .route("/api/projects/{id}/faders", get(faders))
        .route("/api/projects/{id}/faders/{slot}", put(save_fader).delete(delete_fader))
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct PlaybackResponse {
    pub(crate) available: bool,
    pub(crate) position: i64,
    pub(crate) scene_count: usize,
    pub(crate) current_scene_id: Option<i64>,
    pub(crate) next_scene_id: Option<i64>,
    pub(crate) next_is_end: bool,
    pub(crate) fade: Option<FadeResponse>,
    pub(crate) paused: bool,
    pub(crate) auto_follow_in_ms: Option<i64>,
    pub(crate) resume_scene_id: Option<i64>,
    pub(crate) keys: Vec<KeyResponse>,
    pub(crate) script_line: u32,
    pub(crate) section: usize,
    pub(crate) faders: Vec<FaderLevelResponse>,
    pub(crate) show_time_ms: Option<i64>,
    pub(crate) show_time_running: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct KeyResponse {
    pub(crate) slot: u32,
    pub(crate) name: String,
    pub(crate) mode: &'static str,
    pub(crate) on: bool,
    pub(crate) level: f64,
}

#[derive(Serialize, Clone)]
pub struct FaderLevelResponse {
    pub(crate) slot: u32,
    pub(crate) name: String,
    pub(crate) level: f64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FadeResponse {
    pub(crate) from_scene_id: Option<i64>,
    pub(crate) elapsed_ms: i64,
    pub(crate) fade_in_ms: i64,
    pub(crate) fade_out_ms: i64,
    pub(crate) delay_ms: i64,
    pub(crate) within_scene: bool,
}

impl PlaybackResponse {
    pub fn from(status: &PlaybackStatus) -> Self {
        Self {
            available: status.available,
            position: status.position,
            scene_count: status.scene_count,
            current_scene_id: status.current_scene_id,
            next_scene_id: status.next_scene_id,
            next_is_end: status.next_is_end,
            fade: status.fade.as_ref().map(|f| FadeResponse {
                from_scene_id: f.from_scene_id,
                elapsed_ms: millis(f.elapsed),
                fade_in_ms: millis(f.fade_in),
                fade_out_ms: millis(f.fade_out),
                delay_ms: millis(f.delay),
                within_scene: f.within_scene,
            }),
            paused: status.paused,
            auto_follow_in_ms: status.auto_follow_in.map(millis),
            resume_scene_id: status.resume_scene_id,
            keys: status.keys.iter().map(key_response).collect(),
            script_line: status.script_line,
            section: status.section,
            faders: status.faders.iter().map(fader_level).collect(),
            show_time_ms: status.show_time.map(millis),
            show_time_running: status.show_time_running,
        }
    }
}

fn key_response(key: &KeyStatus) -> KeyResponse {
    KeyResponse {
        slot: key.slot,
        name: key.name.clone(),
        mode: key.mode.id(),
        on: key.on,
        level: (key.level * 1000.0).round() / 1000.0,
    }
}

fn fader_level(fader: &FaderStatus) -> FaderLevelResponse {
    FaderLevelResponse { slot: fader.slot, name: fader.name.clone(), level: fader.level }
}

type Answer = ApiResult<Json<PlaybackResponse>>;

fn answer(status: PlaybackStatus) -> Answer {
    Ok(Json(PlaybackResponse::from(&status)))
}

async fn status(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.status())
}

async fn go(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.go()?)
}

async fn back(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.back()?)
}

async fn pause(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.toggle_pause()?)
}

async fn stop(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.stop()?)
}

async fn finish(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.finish()?)
}

async fn resume(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.resume()?)
}

async fn dismiss_resume(State(state): State<AppState>) -> Answer {
    answer(state.services.playback.dismiss_resume()?)
}

async fn press_key(State(state): State<AppState>, Path(slot): Path<u32>) -> Answer {
    answer(state.services.playback.press_key(slot)?)
}

async fn release_key(State(state): State<AppState>, Path(slot): Path<u32>) -> Answer {
    answer(state.services.playback.release_key(slot)?)
}

#[derive(Deserialize)]
pub struct LevelRequest {
    pub(crate) level: Option<f64>,
}

async fn set_fader(State(state): State<AppState>, Path(slot): Path<u32>, Body(request): Body<LevelRequest>) -> Answer {
    let Some(level) = request.level else { return Err(invalid("level is missing")) };
    answer(state.services.playback.set_fader(slot, level)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextRequest {
    pub(crate) scene_id: Option<i64>,
}

async fn set_next(State(state): State<AppState>, Body(request): Body<NextRequest>) -> Answer {
    let Some(scene_id) = request.scene_id else { return Err(invalid("sceneId is missing")) };
    answer(state.services.playback.set_next(scene_id)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptLineRequest {
    pub(crate) scene_id: Option<i64>,
    pub(crate) line: Option<u32>,
    pub(crate) section: Option<usize>,
}

async fn set_script_line(State(state): State<AppState>, Body(request): Body<ScriptLineRequest>) -> Answer {
    let (Some(scene_id), Some(line)) = (request.scene_id, request.line) else {
        return Err(invalid("sceneId and line are required"));
    };
    answer(state.services.playback.set_script_line(scene_id, line, request.section)?)
}

#[derive(Serialize, Deserialize)]
pub struct ModeBody {
    pub(crate) mode: Option<String>,
}

async fn mode(State(state): State<AppState>) -> Json<ModeBody> {
    Json(ModeBody { mode: Some(state.services.output.mode().id().to_string()) })
}

/// Leaving show or party mode needs an unlocked client; entering them does not.
async fn set_mode(State(state): State<AppState>, session: SessionId, Body(body): Body<ModeBody>) -> ApiResult<Json<ModeBody>> {
    let text = body.mode.clone().unwrap_or_default();
    let Some(target) = OperatingMode::parse(&text.to_lowercase()) else {
        return Err(invalid(format!("mode must be setup, show or party, was '{text}'")));
    };
    let output = &state.services.output;
    if output.mode() != OperatingMode::Setup && target != output.mode() {
        require_unlocked(&state, &session)?;
    }
    Ok(Json(ModeBody { mode: Some(output.set_mode(target)?.id().to_string()) }))
}

// --- fader bar -----------------------------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FaderRequest {
    pub(crate) name: Option<String>,
    pub(crate) composition_id: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FaderResponse {
    pub(crate) slot: u32,
    pub(crate) name: Option<String>,
    pub(crate) composition_id: i64,
}

impl FaderResponse {
    fn from(fader: &Fader) -> Self {
        Self { slot: fader.slot, name: fader.name.clone(), composition_id: fader.composition_id }
    }
}

async fn faders(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Json<Vec<FaderResponse>>> {
    Ok(Json(state.services.faders.faders(id)?.iter().map(FaderResponse::from).collect()))
}

async fn save_fader(
    State(state): State<AppState>,
    Path((id, slot)): Path<(i64, i64)>,
    Body(request): Body<FaderRequest>,
) -> ApiResult<Json<FaderResponse>> {
    let Some(composition_id) = request.composition_id else { return Err(invalid("compositionId is missing")) };
    let fader = Fader::new(slot, request.name.as_deref(), composition_id)?;
    Ok(Json(FaderResponse::from(&state.services.faders.save(id, fader)?)))
}

async fn delete_fader(State(state): State<AppState>, Path((id, slot)): Path<(i64, u32)>) -> ApiResult<StatusCode> {
    state.services.faders.delete(id, slot)?;
    Ok(StatusCode::NO_CONTENT)
}
