//! Party mode: the fields of the party matrix of the active project that are on form an output layer above the
//! playback, only in party mode.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, Weak};

use lumen_domain::composition::ActiveComposition;
use lumen_domain::library::Mode;
use lumen_domain::output::{LayerOutput, OperatingMode};
use lumen_domain::party::{PartyCell, PartyMatrix, PartyPlace, PartyPoint, PartySwitchboard, PlayableCell};
use lumen_domain::project::FixtureId;
use lumen_domain::time::{Clock, Instant};

use crate::composition::{attributes_of, ProjectShow};
use crate::events::{StateEvents, StateTopic};
use crate::output::OutputLayerSource;
use crate::project::Projects;
use crate::store::Kind;
use crate::{AppError, AppResult};

pub const PARTY_PRIORITY: i32 = 60;

/// Tells the current operating mode.
pub type ModeSource = Arc<dyn Fn() -> OperatingMode + Send + Sync>;

/// Live state of party mode.
#[derive(Debug, Clone, PartialEq)]
pub struct PartyStatus {
    /// the fields that are on
    pub on: Vec<PartyPlace>,
    /// the point last touched on each gradient and pad field, also of those that are off
    pub fader_points: Vec<(PartyPlace, PartyPoint)>,
    pub bpm: f64,
    /// epoch milliseconds of the last beat, or -1 if no tempo has been set
    pub beat_origin: i64,
    /// the speed master factor (0–2)
    pub speed: f64,
}

struct State {
    board: PartySwitchboard,
    project_id: Option<i64>,
}

/// Live control in party mode. Commands are only accepted in party mode; fields stay on while switching modes,
/// another project starts with all fields off.
pub struct PartyService {
    projects: Projects,
    mode: ModeSource,
    clock: Arc<dyn Clock>,
    events: Arc<StateEvents>,
    state: Mutex<State>,
}

impl PartyService {
    pub fn new(projects: Projects, mode: ModeSource, clock: Arc<dyn Clock>, events: Arc<StateEvents>) -> Arc<Self> {
        let service = Arc::new(Self {
            projects,
            mode,
            clock,
            events: events.clone(),
            state: Mutex::new(State { board: PartySwitchboard::new(), project_id: None }),
        });
        let weak: Weak<Self> = Arc::downgrade(&service);
        events.subscribe(move |topic| {
            if matches!(
                topic,
                StateTopic::Projects
                    | StateTopic::PartyMatrix
                    | StateTopic::Scenes
                    | StateTopic::Compositions
                    | StateTopic::Looks
                    | StateTopic::Moves
            ) && let Some(service) = weak.upgrade()
            {
                service.reload();
            }
        });
        service.reload();
        service
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Loads the matrix of the active project with what its fields play (read outside the lock).
    pub fn reload(&self) {
        let (active, playable) = match self.projects.active().and_then(|active| {
            let playable = match &active {
                Some(project) => self.playable(project.id)?,
                None => vec![],
            };
            Ok((active.map(|p| p.id), playable))
        }) {
            Ok(loaded) => loaded,
            Err(e) => {
                log::error!("The party matrix could not be loaded: {e}");
                return;
            }
        };
        {
            let mut state = self.state();
            if state.project_id != active {
                state.board = PartySwitchboard::new();
                state.project_id = active;
            }
            state.board.configure(playable);
        }
        self.events.publish(StateTopic::Party);
    }

    fn playable(&self, project_id: i64) -> AppResult<Vec<PlayableCell>> {
        let show = ProjectShow::load(&self.projects, project_id)?;
        let scenes = show.scene_lights();
        let compositions = show.playable_compositions();
        let moves = show.playable_moves();
        let matrix: PartyMatrix = self.projects.db().doc(Kind::PartyMatrix, project_id)?.unwrap_or_default();
        Ok(matrix
            .placed_cells()
            .map(|(page, cell)| PlayableCell {
                page,
                cell: cell.clone(),
                compositions: compositions_of(cell, &scenes, &compositions, &moves),
            })
            .collect())
    }

    pub fn status(&self) -> PartyStatus {
        let state = self.state();
        let mut fader_points: Vec<(PartyPlace, PartyPoint)> =
            state.board.fader_points().iter().map(|(place, point)| (*place, *point)).collect();
        fader_points.sort_by_key(|(place, _)| *place);
        PartyStatus {
            on: state.board.on_places(),
            fader_points,
            bpm: state.board.beat().bpm(),
            beat_origin: state.board.beat().origin_millis(),
            speed: state.board.speed(),
        }
    }

    fn control(&self, party_only: bool, action: impl FnOnce(&mut PartySwitchboard, Instant) -> AppResult<()>) -> AppResult<()> {
        if party_only && (self.mode)() != OperatingMode::Party {
            return Err(AppError::conflict("Switch to party mode first"));
        }
        let now = self.clock.now();
        action(&mut self.state().board, now)?;
        self.events.publish(StateTopic::Party);
        Ok(())
    }

    /// Toggle fields switch, flash fields go on until released; switching on ends the others of the group.
    pub fn press(&self, place: PartyPlace) -> AppResult<()> {
        self.control(true, |board, now| Ok(board.press(place, now)?))
    }

    pub fn release(&self, place: PartyPlace) -> AppResult<()> {
        self.control(false, |board, _| Ok(board.release(place)?))
    }

    /// Touches a gradient or pad field: it goes on (ending the others of its group) with the values of the point.
    pub fn slide(&self, place: PartyPlace, point: PartyPoint) -> AppResult<()> {
        self.control(true, |board, now| Ok(board.slide(place, point, now)?))
    }

    /// Everything off.
    pub fn clear(&self) -> AppResult<()> {
        self.control(true, |board, _| {
            board.clear();
            Ok(())
        })
    }

    /// Taps the tempo: two or more taps set the BPM from their average interval.
    pub fn tap_beat(&self) -> AppResult<()> {
        self.control(true, |board, now| {
            board.beat_mut().tap(now);
            Ok(())
        })
    }

    pub fn set_bpm(&self, bpm: f64) -> AppResult<()> {
        self.control(true, |board, _| {
            board.beat_mut().set_bpm(bpm);
            Ok(())
        })
    }

    /// Sets the speed master factor (0 = frozen, 1 = programmed, 2 = twice).
    pub fn set_speed(&self, speed: f64) -> AppResult<()> {
        self.control(true, |board, _| {
            board.set_speed(speed);
            Ok(())
        })
    }
}

fn compositions_of(
    cell: &PartyCell,
    scenes: &HashMap<i64, Vec<ActiveComposition>>,
    compositions: &HashMap<i64, ActiveComposition>,
    moves: &HashMap<i64, ActiveComposition>,
) -> Vec<ActiveComposition> {
    if let Some(id) = cell.scene_id {
        return scenes.get(&id).cloned().unwrap_or_default();
    }
    if let Some(id) = cell.composition_id {
        return compositions.get(&id).cloned().into_iter().collect();
    }
    if let Some(id) = cell.move_id {
        return moves.get(&id).cloned().into_iter().collect();
    }
    vec![]
}

impl OutputLayerSource for PartyService {
    fn layer(&self, now: Instant, modes: &HashMap<FixtureId, Mode>) -> LayerOutput {
        let attributes = attributes_of(modes);
        LayerOutput { priority: PARTY_PRIORITY, fixtures: self.state().board.output(now, &attributes) }
    }

    fn active_in(&self, mode: OperatingMode) -> bool {
        mode == OperatingMode::Party
    }
}

/// Sets up the party matrix of a project.
pub struct PartyMatrixService {
    projects: Projects,
    events: Arc<StateEvents>,
}

impl PartyMatrixService {
    pub fn new(projects: Projects, events: Arc<StateEvents>) -> Self {
        Self { projects, events }
    }

    pub fn matrix(&self, project_id: i64) -> AppResult<PartyMatrix> {
        self.projects.require(project_id)?;
        Ok(self.projects.db().doc(Kind::PartyMatrix, project_id)?.unwrap_or_default())
    }

    /// Replaces the matrix; its scenes, compositions, moves and the fixtures of gradients must belong to the project.
    pub fn save(&self, project_id: i64, matrix: PartyMatrix) -> AppResult<PartyMatrix> {
        self.projects.require(project_id)?;
        let scene_ids: HashSet<i64> = self.projects.scenes(project_id)?.iter().map(|s| s.id).collect();
        let composition_ids: HashSet<i64> = self.projects.compositions(project_id)?.iter().map(|c| c.id).collect();
        let move_ids: HashSet<i64> = self.projects.moves(project_id)?.iter().map(|m| m.id).collect();
        let fixture_ids: HashSet<i64> = self.projects.fixtures(project_id)?.iter().map(|f| f.id).collect();
        let mut errors = Vec::new();
        for (page, cell) in matrix.placed_cells() {
            let field = PartyPlace { page, row: cell.row, column: cell.column }.describe();
            if let Some(id) = cell.scene_id.filter(|id| !scene_ids.contains(id)) {
                errors.push(format!("{field} plays unknown scene {id}"));
            }
            if let Some(id) = cell.composition_id.filter(|id| !composition_ids.contains(id)) {
                errors.push(format!("{field} plays unknown composition {id}"));
            }
            if let Some(id) = cell.move_id.filter(|id| !move_ids.contains(id)) {
                errors.push(format!("{field} plays unknown move {id}"));
            }
            if let Some(fader) = &cell.fader {
                for id in fader.fixture_ids.iter().filter(|id| !fixture_ids.contains(id)) {
                    errors.push(format!("{field} sets unknown fixture {id}"));
                }
            }
        }
        if !errors.is_empty() {
            return Err(AppError::Invalid(errors));
        }
        self.projects.db().put_doc(Kind::PartyMatrix, project_id, &matrix)?;
        self.events.publish(StateTopic::PartyMatrix);
        Ok(matrix)
    }
}
