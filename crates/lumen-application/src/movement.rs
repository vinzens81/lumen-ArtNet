//! Figures (shapes in the pan/tilt grid) and moves (a figure laid onto pan/tilt fixtures).

use std::collections::HashMap;
use std::sync::Arc;

use lumen_domain::composition::FixtureAttributes;
use lumen_domain::library::{Attribute, ChannelFunction};
use lumen_domain::movement::{Figure, FigurePoint, FigureSpec, Move, MoveFixture, MoveSpec};
use lumen_domain::party::PartyMatrix;

use crate::composition::patch_attributes;
use crate::events::{StateEvents, StateTopic};
use crate::library::FixtureLibrary;
use crate::output::OutputEngine;
use crate::project::Projects;
use crate::store::Kind;
use crate::{AppError, AppResult};

/// Figures of a project; a change applies to every move using the figure.
pub struct FigureService {
    projects: Projects,
    events: Arc<StateEvents>,
}

impl FigureService {
    pub fn new(projects: Projects, events: Arc<StateEvents>) -> Self {
        Self { projects, events }
    }

    fn published<T>(&self, value: T) -> AppResult<T> {
        self.events.publish(StateTopic::Moves);
        Ok(value)
    }

    /// By name.
    pub fn figures(&self, project_id: i64) -> AppResult<Vec<Figure>> {
        self.projects.require(project_id)?;
        self.projects.figures(project_id)
    }

    pub fn figure(&self, project_id: i64, figure_id: i64) -> AppResult<Figure> {
        self.projects.require(project_id)?;
        self.projects.db().require(project_id, figure_id)
    }

    pub fn create(&self, project_id: i64, spec: FigureSpec) -> AppResult<Figure> {
        self.projects.require(project_id)?;
        let created = self.projects.db().create(Figure { id: 0, project_id, spec })?;
        self.published(created)
    }

    pub fn update(&self, project_id: i64, figure_id: i64, spec: FigureSpec) -> AppResult<Figure> {
        let mut figure = self.figure(project_id, figure_id)?;
        figure.spec = spec;
        self.projects.db().save(&figure)?;
        self.published(figure)
    }

    /// A copy, used by no move.
    pub fn duplicate(&self, project_id: i64, figure_id: i64) -> AppResult<Figure> {
        let original = self.figure(project_id, figure_id)?;
        let mut spec = original.spec;
        spec.name = format!("{} (copy)", spec.name);
        let created = self.projects.db().create(Figure { id: 0, project_id, spec })?;
        self.published(created)
    }

    /// Deletes a figure no move uses; otherwise a conflict names the moves.
    pub fn delete(&self, project_id: i64, figure_id: i64) -> AppResult<()> {
        self.figure(project_id, figure_id)?;
        let users: Vec<String> = self
            .projects
            .moves(project_id)?
            .iter()
            .filter(|m| m.spec.figure_id == figure_id)
            .map(|m| format!("\"{}\"", m.spec.name))
            .collect();
        if !users.is_empty() {
            return Err(AppError::conflict(format!(
                "The figure is used by {} – choose another figure there first",
                users.join(", ")
            )));
        }
        self.projects.db().delete::<Figure>(figure_id)?;
        self.published(())
    }
}

/// Moves of a project: scenes, light markers, party fields and keys play them; pan and tilt come only from moves.
pub struct MoveService {
    projects: Projects,
    library: Arc<FixtureLibrary>,
    output: Arc<OutputEngine>,
    events: Arc<StateEvents>,
}

impl MoveService {
    pub fn new(
        projects: Projects,
        library: Arc<FixtureLibrary>,
        output: Arc<OutputEngine>,
        events: Arc<StateEvents>,
    ) -> Self {
        Self { projects, library, output, events }
    }

    fn published<T>(&self, value: T) -> AppResult<T> {
        self.events.publish(StateTopic::Moves);
        Ok(value)
    }

    /// By name.
    pub fn moves(&self, project_id: i64) -> AppResult<Vec<Move>> {
        self.projects.require(project_id)?;
        self.projects.moves(project_id)
    }

    pub fn movement(&self, project_id: i64, move_id: i64) -> AppResult<Move> {
        self.projects.require(project_id)?;
        self.projects.db().require(project_id, move_id)
    }

    /// The figure and the fixtures must belong to the project; every fixture needs pan and tilt.
    pub fn create(&self, project_id: i64, spec: MoveSpec) -> AppResult<Move> {
        self.projects.require(project_id)?;
        self.require_valid(project_id, &spec)?;
        let created = self.projects.db().create(Move { id: 0, project_id, spec })?;
        self.published(created)
    }

    pub fn update(&self, project_id: i64, move_id: i64, spec: MoveSpec) -> AppResult<Move> {
        let mut movement = self.movement(project_id, move_id)?;
        self.require_valid(project_id, &spec)?;
        movement.spec = spec;
        self.projects.db().save(&movement)?;
        self.published(movement)
    }

    /// A copy, played nowhere.
    pub fn duplicate(&self, project_id: i64, move_id: i64) -> AppResult<Move> {
        let original = self.movement(project_id, move_id)?;
        let mut spec = original.spec;
        spec.name = format!("{} (copy)", spec.name);
        let created = self.projects.db().create(Move { id: 0, project_id, spec })?;
        self.published(created)
    }

    /// Deletes a move that nothing plays; otherwise a conflict names the scenes and party fields.
    pub fn delete(&self, project_id: i64, move_id: i64) -> AppResult<()> {
        self.movement(project_id, move_id)?;
        let mut users: Vec<String> = self
            .projects
            .scenes(project_id)?
            .iter()
            .filter(|s| s.contains_move(move_id))
            .map(|s| format!("scene {}", s.spec.number))
            .collect();
        let matrix: PartyMatrix = self.projects.db().doc(Kind::PartyMatrix, project_id)?.unwrap_or_default();
        for (page, cell) in matrix.placed_cells() {
            if cell.move_id == Some(move_id) {
                let place = lumen_domain::party::PartyPlace { page, row: cell.row, column: cell.column };
                users.push(format!("party {}", place.describe().to_lowercase()));
            }
        }
        if !users.is_empty() {
            return Err(AppError::conflict(format!(
                "The move is played by {} – remove it from there first",
                users.join(", ")
            )));
        }
        self.projects.db().delete::<Move>(move_id)?;
        self.published(())
    }

    /// "Record position": the positions of the given fixtures in the programmer become a move with one point – the
    /// middle of their positions; each fixture gets its distance from it as its own shift. Active project only.
    pub fn record_position(
        &self,
        project_id: i64,
        move_id: Option<i64>,
        name: &str,
        fixture_ids: &[i64],
    ) -> AppResult<Move> {
        self.projects.require_active(project_id)?;
        let existing = move_id.map(|id| self.movement(project_id, id)).transpose()?;
        let values = self.output.programmer_values();
        let pan = Attribute::of(ChannelFunction::Pan);
        let tilt = Attribute::of(ChannelFunction::Tilt);
        let mut positions: Vec<(i64, f64, f64)> = Vec::new();
        for id in fixture_ids {
            if positions.iter().any(|(seen, _, _)| seen == id) {
                continue;
            }
            if let Some(v) = values.get(id)
                && let (Some(x), Some(y)) = (v.get(&pan), v.get(&tilt))
            {
                positions.push((*id, x, y));
            }
        }
        if positions.is_empty() {
            return Err(AppError::invalid("none of the fixtures has pan and tilt in the programmer"));
        }
        let count = positions.len() as f64;
        let middle = FigurePoint::new(
            positions.iter().map(|p| p.1).sum::<f64>() / count,
            positions.iter().map(|p| p.2).sum::<f64>() / count,
        )?;
        let fixtures: Vec<MoveFixture> = positions
            .iter()
            .map(|(id, x, y)| MoveFixture {
                fixture_id: *id,
                shift_x: x - middle.x,
                shift_y: y - middle.y,
                mirror_x: false,
                mirror_y: false,
                reverse: false,
            })
            .collect();
        let move_name = existing.as_ref().map_or(name.to_string(), |m| m.spec.name.clone());
        let figure_id = self.figure_for(project_id, existing.as_ref(), FigureSpec::new(&move_name, false, vec![middle])?)?;
        let spec = match &existing {
            Some(m) => MoveSpec::new(
                &move_name,
                figure_id,
                fixtures,
                1.0,
                1.0,
                0.0,
                0.0,
                0.0,
                m.spec.duration_seconds,
                m.spec.repeat,
                i64::from(m.spec.step_offset),
                m.spec.once_start,
            )?,
            None => MoveSpec::of(&move_name, figure_id, fixtures)?,
        };
        self.require_valid(project_id, &spec)?;
        match existing {
            Some(mut movement) => {
                movement.spec = spec;
                self.projects.db().save(&movement)?;
                self.published(movement)
            }
            None => {
                let created = self.projects.db().create(Move { id: 0, project_id, spec })?;
                self.published(created)
            }
        }
    }

    /// The figure of the move if no other move uses it, otherwise a new one.
    fn figure_for(&self, project_id: i64, movement: Option<&Move>, point: FigureSpec) -> AppResult<i64> {
        if let Some(movement) = movement {
            let figure_id = movement.spec.figure_id;
            let shared = self.projects.moves(project_id)?.iter().any(|o| o.id != movement.id && o.spec.figure_id == figure_id);
            if !shared && let Some(mut figure) = self.projects.db().find::<Figure>(figure_id)? {
                figure.spec = point;
                self.projects.db().save(&figure)?;
                return Ok(figure.id);
            }
        }
        Ok(self.projects.db().create(Figure { id: 0, project_id, spec: point })?.id)
    }

    /// The figure must belong to the project, every fixture too and have pan and tilt.
    fn require_valid(&self, project_id: i64, spec: &MoveSpec) -> AppResult<()> {
        let mut problems = Vec::new();
        match self.projects.db().find::<Figure>(spec.figure_id)? {
            Some(f) if f.project_id == project_id => {}
            _ => problems.push(format!("figure {} does not exist in this project", spec.figure_id)),
        }
        let patched = self.projects.fixtures(project_id)?;
        let attributes = patch_attributes(&patched, &self.library);
        let by_id: HashMap<i64, _> = patched.iter().map(|f| (f.id, f)).collect();
        let pan = Attribute::of(ChannelFunction::Pan);
        let tilt = Attribute::of(ChannelFunction::Tilt);
        for fixture_id in spec.fixture_ids() {
            match by_id.get(&fixture_id) {
                None => problems.push(format!("fixture {fixture_id} does not exist in this project")),
                Some(fixture) if !attributes.has(fixture_id, &pan) || !attributes.has(fixture_id, &tilt) => {
                    problems.push(format!("\"{}\" has no pan and tilt", fixture.spec.name));
                }
                Some(_) => {}
            }
        }
        if !problems.is_empty() {
            return Err(AppError::Invalid(problems));
        }
        Ok(())
    }
}
