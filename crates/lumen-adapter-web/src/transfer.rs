//! Project files (`.lumen.json`): export of a project with everything in it, and import as a new project. Versions
//! 2–5 of the file format can be read; ids in the file only connect its parts.

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use lumen_application::transfer::ProjectExport;
use lumen_domain::composition::{Composition, Fader};
use lumen_domain::library::AttributeGroup;
use lumen_domain::look::{Look, LookSpec, NamedLook};
use lumen_domain::movement::{Figure, Move};
use lumen_domain::party::{PartyMatrix, PartyPage};
use lumen_domain::preset::{Preset, PresetSpec};
use lumen_domain::project::{Group, PatchedFixture, StagePlan, Universe};
use lumen_domain::scene::{Scene, SceneNumber, SceneSection, SceneSpec};

use crate::composition::{CompositionRequest, CompositionResponse, GeneratorDto, LookResponse};
use crate::error::{invalid, ApiResult, Body};
use crate::json::{instant, preset_refs_from_json, value_map_from_json};
use crate::movement::{FigureRequest, FigureResponse, MoveRequest, MoveResponse};
use crate::output::PresetResponse;
use crate::party::PartyCellDto;
use crate::project::{fixture_response, FixtureRequest, GroupRequest, ProjectRequest, ProjectResponse, UniverseRequest, UniverseResponse};
use crate::scene::{timing, SceneCompositionDto, SceneKeyDto, SceneLookDto, SceneMoveDto, SceneResponse, SectionDto};
use crate::AppState;

pub const FORMAT: &str = "lumen-project";
pub const VERSION: i64 = 5;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/projects/{id}/export", get(export))
        .route("/api/projects/import", post(import))
}

async fn export(State(state): State<AppState>, Path(id): Path<i64>) -> ApiResult<Response> {
    let export = state.services.transfer.export(id)?;
    let file = to_file(&state, &export);
    let name = file_name(&export.project.name);
    let disposition = format!(
        "attachment; filename=\"{}\"; filename*=UTF-8''{}",
        name.chars().map(|c| if c.is_ascii() && c != '"' { c } else { '_' }).collect::<String>(),
        percent_encode(&name)
    );
    Ok(([(header::CONTENT_DISPOSITION, disposition)], Json(file)).into_response())
}

async fn import(State(state): State<AppState>, Body(file): Body<Value>) -> ApiResult<(StatusCode, Json<ProjectResponse>)> {
    let project = state.services.transfer.import(read(&file)?)?;
    Ok((StatusCode::CREATED, Json(ProjectResponse::from(&project))))
}

/// "Show 2026: Hamlet" → "Show 2026_ Hamlet.lumen.json"
fn file_name(project: &str) -> String {
    let cleaned: String =
        project.chars().map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-') { c } else { '_' }).collect();
    format!("{}.lumen.json", cleaned.trim())
}

fn percent_encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-') { (b as char).to_string() } else { format!("%{b:02X}") }
        })
        .collect()
}

// --- export --------------------------------------------------------------------------------------------------

/// The value of a DTO without some of its fields.
fn without<T: serde::Serialize>(dto: &T, fields: &[&str]) -> Value {
    let mut value = serde_json::to_value(dto).unwrap_or(Value::Null);
    if let Value::Object(map) = &mut value {
        for field in fields {
            map.remove(*field);
        }
    }
    value
}

fn to_file(state: &AppState, export: &ProjectExport) -> Value {
    let spec = &export.project;
    let scene_numbers: HashMap<i64, String> = export.scenes.iter().map(|s| (s.id, s.spec.number.to_string())).collect();
    let project = json!({
        "name": spec.name, "venue": spec.venue,
        "fadeInMs": spec.fade_in.as_millis() as i64, "fadeOutMs": spec.fade_out.as_millis() as i64,
        "fadeCurve": spec.fade_curve.id(), "dimOutMs": spec.dim_out.as_millis() as i64,
        "travelMs": spec.travel.as_millis() as i64,
    });
    let scenes: Vec<Value> = export
        .scenes
        .iter()
        .map(|scene| {
            let mut value = without(&SceneResponse::from(scene), &["id"]);
            if let Value::Object(map) = &mut value {
                map.retain(|_, v| !v.is_null());
                if map.get("moveInDark") == Some(&Value::Bool(false)) {
                    map.remove("moveInDark");
                }
            }
            value
        })
        .collect();
    let party_matrix = json!({
        "pages": export.party_matrix.pages.iter().map(|page| json!({
            "name": page.name, "rows": page.rows, "columns": page.columns,
            "separators": page.separators.iter().collect::<Vec<_>>(),
            "cells": page.cells.iter().map(|cell| {
                let mut value = without(&PartyCellDto::from(cell), &["sceneId"]);
                if let Value::Object(map) = &mut value {
                    if let Some(number) = cell.scene_id.and_then(|id| scene_numbers.get(&id)) {
                        map.insert("scene".into(), json!(number));
                    }
                    if cell.span == 1 { map.remove("span"); }
                    if cell.row_span == 1 { map.remove("rowSpan"); }
                    map.retain(|_, v| !v.is_null());
                }
                value
            }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    });
    json!({
        "format": FORMAT,
        "version": VERSION,
        "exportedAt": instant(state.services.clock.now()),
        "project": project,
        "universes": export.universes.iter().map(|u| without(&UniverseResponse::from(u), &["displayName", "portAddress"])).collect::<Vec<_>>(),
        "fixtures": export.fixtures.iter().map(|f| without(&fixture_response(state, f), &["channelCount", "lastAddress"])).collect::<Vec<_>>(),
        "groups": export.groups.iter().map(|g| json!({
            "id": g.id, "name": g.spec.name, "color": g.spec.color, "sortOrder": g.spec.sort_order,
            "fixtureIds": g.spec.fixture_ids,
        })).collect::<Vec<_>>(),
        "looks": export.looks.iter().map(|l| without(&LookResponse::from(l), &["fixtureCount"])).collect::<Vec<_>>(),
        "compositions": export.compositions.iter().map(|c| without(&CompositionResponse::from(c), &[])).collect::<Vec<_>>(),
        "scenes": scenes,
        "stagePlan": export.stage_plan.as_ref().map(|plan| json!({
            "contentType": plan.content_type(),
            "data": base64::engine::general_purpose::STANDARD.encode(plan.data()),
        })),
        "partyMatrix": party_matrix,
        "presets": export.presets.iter().map(|p| without(&PresetResponse::from(p), &[])).collect::<Vec<_>>(),
        "faders": export.faders.iter().map(|f| json!({ "slot": f.slot, "name": f.name, "compositionId": f.composition_id })).collect::<Vec<_>>(),
        "figures": export.figures.iter().map(|f| without(&FigureResponse::from(f), &[])).collect::<Vec<_>>(),
        "moves": export.moves.iter().map(|m| without(&MoveResponse::from(m), &[])).collect::<Vec<_>>(),
    })
}

// --- import --------------------------------------------------------------------------------------------------

fn typed<T: DeserializeOwned>(value: &Value, what: &str) -> ApiResult<T> {
    serde_json::from_value(value.clone()).map_err(|e| invalid(format!("{what} is not valid: {e}")))
}

/// The entries of a list, without nulls.
fn list<'a>(file: &'a Value, field: &str) -> Vec<&'a Value> {
    file.get(field).and_then(Value::as_array).map(|a| a.iter().filter(|v| !v.is_null()).collect()).unwrap_or_default()
}

fn id(entry: &Value, what: &str) -> ApiResult<i64> {
    entry.get("id").and_then(Value::as_i64).ok_or_else(|| invalid(format!("{what} is missing")))
}

fn text<'a>(entry: &'a Value, field: &str) -> Option<&'a str> {
    entry.get(field).and_then(Value::as_str)
}

fn number(entry: &Value, field: &str) -> Option<i64> {
    entry.get(field).and_then(Value::as_i64)
}

pub fn read(file: &Value) -> ApiResult<ProjectExport> {
    let format = text(file, "format");
    if format != Some(FORMAT) {
        return Err(invalid(format!("This is not a Lumen project file (format '{}')", format.unwrap_or("null"))));
    }
    match number(file, "version").unwrap_or(0) {
        1 => Err(invalid(
            "Project files of version 1 are not supported any more – open the file in an older Lumen, export it again and import the new file",
        )),
        2..=VERSION => to_export(file),
        version => Err(invalid(format!("Project file version {version} is not supported (supported: up to {VERSION})"))),
    }
}

fn to_export(file: &Value) -> ApiResult<ProjectExport> {
    let Some(project) = file.get("project").filter(|p| !p.is_null()) else { return Err(invalid("project is missing")) };
    let project: ProjectRequest = typed(project, "project")?;

    // version 2: faders refer to scenes by number, scenes outside the cue list are left out
    let mut first_composition: HashMap<String, i64> = HashMap::new();
    let mut scene_ids: HashMap<String, i64> = HashMap::new();
    let mut scenes = Vec::new();
    for (i, entry) in list(file, "scenes").into_iter().enumerate() {
        let scene = to_scene(entry, i as i64 + 1)?;
        let number = scene.spec.number.to_string();
        if let Some(first) = scene.compositions.first() {
            first_composition.insert(number.clone(), first.composition_id);
        }
        if entry.get("outsideCueList").and_then(Value::as_bool) != Some(true) {
            scene_ids.insert(number, scene.id);
            scenes.push(scene);
        }
    }

    let mut universes = Vec::new();
    for entry in list(file, "universes") {
        let request: UniverseRequest = typed(entry, "a universe")?;
        universes.push(Universe { id: id(entry, "universe id")?, project_id: 0, spec: request.to_spec()? });
    }
    let mut fixtures = Vec::new();
    for entry in list(file, "fixtures") {
        let request: FixtureRequest = typed(entry, "a fixture")?;
        fixtures.push(PatchedFixture { id: id(entry, "fixture id")?, project_id: 0, spec: request.to_spec()? });
    }
    let mut groups = Vec::new();
    for entry in list(file, "groups") {
        let request: GroupRequest = typed(entry, "a group")?;
        groups.push(Group { id: number(entry, "id").unwrap_or(0), project_id: 0, spec: crate::project::group_spec(&request)? });
    }
    let mut looks = Vec::new();
    for entry in list(file, "looks") {
        let values: Option<HashMap<i64, HashMap<String, Option<f64>>>> = typed(entry.get("values").unwrap_or(&Value::Null), "values of a look")?;
        let presets: Option<HashMap<i64, Option<HashMap<String, i64>>>> = typed(entry.get("presets").unwrap_or(&Value::Null), "presets of a look")?;
        let spec = LookSpec::new(text(entry, "name").unwrap_or(""), number(entry, "owner"), text(entry, "folder"))?;
        let look = Look::new(value_map_from_json(values.as_ref())?, preset_refs_from_json(presets.as_ref())?);
        looks.push(NamedLook { id: id(entry, "look id")?, project_id: 0, spec, look });
    }
    let mut compositions = Vec::new();
    for entry in list(file, "compositions") {
        let request: CompositionRequest = typed(entry, "a composition")?;
        let generator = match entry.get("generator").filter(|g| !g.is_null()) {
            Some(generator) => Some(typed::<GeneratorDto>(generator, "a generator")?.to_settings()?),
            None => None,
        };
        let spec = request.to_spec(generator, None)?;
        compositions.push(Composition::new(id(entry, "composition id")?, 0, spec, request.to_steps()?)?);
    }
    let stage_plan = match file.get("stagePlan").filter(|p| !p.is_null()) {
        Some(plan) => {
            let data = match text(plan, "data") {
                Some(data) => base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .map_err(|e| invalid(format!("The stage plan is not valid base64: {e}")))?,
                None => vec![],
            };
            Some(StagePlan::new(text(plan, "contentType").unwrap_or(""), data)?)
        }
        None => None,
    };
    let party_matrix = match file.get("partyMatrix").filter(|m| !m.is_null()) {
        Some(matrix) => to_matrix(matrix, &scene_ids)?,
        None => PartyMatrix::default(),
    };
    let mut presets = Vec::new();
    for entry in list(file, "presets") {
        let name = text(entry, "name").unwrap_or("");
        if text(entry, "group") == Some(AttributeGroup::Position.id()) {
            log::warn!("Position preset \"{name}\" left out – positions are moves now");
            continue;
        }
        let (Some(preset_id), Some(group)) = (number(entry, "id"), text(entry, "group")) else {
            return Err(invalid(format!("Preset '{name}' has no id or group")));
        };
        let values: Option<HashMap<i64, HashMap<String, Option<f64>>>> = typed(entry.get("values").unwrap_or(&Value::Null), "values of a preset")?;
        let spec = PresetSpec::new(name, AttributeGroup::parse(group)?)?;
        presets.push(Preset::new(preset_id, 0, spec, value_map_from_json(values.as_ref())?)?);
    }
    let mut faders = Vec::new();
    for entry in list(file, "faders") {
        let slot = number(entry, "slot");
        let name = text(entry, "name");
        match (slot, number(entry, "compositionId"), text(entry, "scene")) {
            (Some(slot), Some(composition_id), _) => faders.push(Fader::new(slot, name, composition_id)?),
            (Some(slot), None, Some(scene)) => {
                if let Some(composition_id) = first_composition.get(&SceneNumber::parse(scene)?.to_string()) {
                    faders.push(Fader::new(slot, name, *composition_id)?);
                }
            }
            _ => return Err(invalid("A fader has no slot or composition")),
        }
    }
    let mut figures = Vec::new();
    for entry in list(file, "figures") {
        let request: FigureRequest = typed(entry, "a figure")?;
        figures.push(Figure { id: id(entry, "figure id")?, project_id: 0, spec: request.to_spec()? });
    }
    let mut moves = Vec::new();
    for entry in list(file, "moves") {
        let request: MoveRequest = typed(entry, "a move")?;
        moves.push(Move { id: id(entry, "move id")?, project_id: 0, spec: request.to_spec()? });
    }
    Ok(ProjectExport {
        project: project.to_spec()?,
        universes,
        fixtures,
        groups,
        looks,
        compositions,
        scenes,
        stage_plan,
        party_matrix,
        presets,
        faders,
        figures,
        moves,
    })
}

fn to_scene(entry: &Value, scene_id: i64) -> ApiResult<Scene> {
    let name = text(entry, "name").unwrap_or("");
    let Some(number) = text(entry, "number") else { return Err(invalid(format!("Scene '{name}' has no number"))) };
    let flag = |field: &str| entry.get(field).and_then(Value::as_bool);
    let timing = timing(
        number_of(entry, "fadeInMs"),
        number_of(entry, "fadeOutMs"),
        number_of(entry, "delayMs"),
        text(entry, "fadeCurve"),
        flag("moveInDark"),
        number_of(entry, "dimOutMs"),
        number_of(entry, "travelMs"),
    )?;
    let spec = SceneSpec::new(
        SceneNumber::parse(number)?,
        name,
        text(entry, "cueNote"),
        number_of(entry, "autoFollowMs").map(crate::json::duration_ms),
        timing,
        text(entry, "script").unwrap_or(""),
    )?;
    let compositions = list(entry, "compositions")
        .into_iter()
        .map(|v| {
            require_field(v, "compositionId", "compositionId of a scene")?;
            typed::<SceneCompositionDto>(v, "a composition of a scene")?.to_use()
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let keys = list(entry, "keys")
        .into_iter()
        .map(|v| {
            require_field(v, "slot", "A key of a scene has no slot").or(Err(invalid("A key of a scene has no slot")))?;
            typed::<SceneKeyDto>(v, "a key of a scene")?.to_key()
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let looks = list(entry, "looks")
        .into_iter()
        .map(|v| {
            require_field(v, "lookId", "lookId of a scene")?;
            typed::<SceneLookDto>(v, "a look of a scene")?.to_use()
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let moves = list(entry, "moves")
        .into_iter()
        .map(|v| {
            require_field(v, "moveId", "moveId of a scene")?;
            typed::<SceneMoveDto>(v, "a move of a scene")?.to_use()
        })
        .collect::<ApiResult<Vec<_>>>()?;
    let mut sections = Vec::new();
    for value in list(entry, "sections") {
        let marker = text(value, "marker").unwrap_or("");
        if marker.trim().is_empty() {
            return Err(invalid("A part of a scene has no marker"));
        }
        let section: SectionDto = typed(value, "a part of a scene")?;
        let uses = |field: &str| list(value, field);
        sections.push(SceneSection::new(
            marker,
            uses("compositions").into_iter().map(|v| typed::<SceneCompositionDto>(v, "a composition")?.to_use()).collect::<ApiResult<Vec<_>>>()?,
            uses("looks").into_iter().map(|v| typed::<SceneLookDto>(v, "a look")?.to_use()).collect::<ApiResult<Vec<_>>>()?,
            uses("moves").into_iter().map(|v| typed::<SceneMoveDto>(v, "a move")?.to_use()).collect::<ApiResult<Vec<_>>>()?,
            section.timing()?,
        )?);
    }
    Ok(Scene::new(scene_id, 0, spec, compositions, keys, looks, moves, sections)?)
}

fn number_of(entry: &Value, field: &str) -> Option<i64> {
    number(entry, field)
}

fn require_field(entry: &Value, field: &str, what: &str) -> ApiResult<()> {
    if entry.get(field).is_none_or(Value::is_null) {
        return Err(invalid(format!("{what} is missing")));
    }
    Ok(())
}

/// The matrix with scene ids for the scene numbers of the file; a file without pages has one page (version 3).
fn to_matrix(matrix: &Value, scene_ids: &HashMap<String, i64>) -> ApiResult<PartyMatrix> {
    let pages: Vec<&Value> = match matrix.get("pages").filter(|p| !p.is_null()) {
        Some(_) => list(matrix, "pages"),
        None => vec![matrix],
    };
    let pages = pages.into_iter().map(|page| to_page(page, scene_ids)).collect::<ApiResult<Vec<_>>>()?;
    Ok(PartyMatrix::new(pages)?)
}

fn to_page(page: &Value, scene_ids: &HashMap<String, i64>) -> ApiResult<PartyPage> {
    let mut cells = Vec::new();
    for entry in list(page, "cells") {
        let mut value = entry.clone();
        if let Some(scene) = text(entry, "scene") {
            let Some(scene_id) = scene_ids.get(&SceneNumber::parse(scene)?.to_string()) else {
                let row = number(entry, "row").unwrap_or(0) + 1;
                let column = number(entry, "column").unwrap_or(0) + 1;
                return Err(invalid(format!("Field {row}/{column} of the party matrix refers to unknown scene {scene}")));
            };
            if let Value::Object(map) = &mut value {
                map.insert("sceneId".into(), json!(scene_id));
            }
        }
        cells.push(typed::<PartyCellDto>(&value, "a field of the party matrix")?.to_cell()?);
    }
    let separators = list(page, "separators").into_iter().filter_map(Value::as_u64).map(|s| s as u32).collect();
    let size = |field: &str| number(page, field).map_or(4, |n| n.clamp(0, i64::from(u32::MAX)) as u32);
    Ok(PartyPage::new(text(page, "name").unwrap_or(PartyPage::DEFAULT_NAME), size("rows"), size("columns"), separators, cells)?)
}

