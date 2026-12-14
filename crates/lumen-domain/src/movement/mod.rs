//! Moves: figures for pan/tilt fixtures.

mod path;

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub use path::FigurePath;

use crate::project::{FixtureId, ProjectId};
use crate::{DomainError, DomainResult, Validation};

pub type FigureId = i64;
pub type MoveId = i64;

/// A point of a figure in the pan/tilt grid, normalized: `x` = pan, `y` = tilt, both 0.0–1.0 (= DMX 0–255, finer
/// than one DMX step).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FigurePoint {
    pub x: f64,
    pub y: f64,
}

impl FigurePoint {
    pub fn new(x: f64, y: f64) -> DomainResult<Self> {
        Validation::new()
            .require(
                (0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y),
                format!("a point must be between 0 and 255, was ({}, {})", (x * 255.0).round(), (y * 255.0).round()),
            )
            .finish()?;
        Ok(Self { x, y })
    }

    /// A point that may lie outside the grid, e.g. on the way while computing; callers clamp before output.
    pub(crate) fn raw(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// A point from DMX values (0–255).
    pub fn of_dmx(x: f64, y: f64) -> DomainResult<Self> {
        Self::new(x / 255.0, y / 255.0)
    }
}

/// Editable properties of a figure: only the shape, without fixtures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FigureSpec {
    pub name: String,
    /// after the last point the way goes back to the first (circles, eights); otherwise an open way
    pub closed: bool,
    /// in order, at least one; a single point is a fixed position
    pub points: Vec<FigurePoint>,
}

impl FigureSpec {
    pub const MAX_POINTS: usize = 256;

    pub fn new(name: &str, closed: bool, points: Vec<FigurePoint>) -> DomainResult<Self> {
        Validation::new()
            .require_text(name, "name")
            .require(!points.is_empty(), "a figure needs at least one point")
            .require(points.len() <= Self::MAX_POINTS, format!("a figure has at most {} points", Self::MAX_POINTS))
            .finish()?;
        Ok(Self { name: name.trim().to_string(), closed, points })
    }
}

/// A figure of the project, e.g. "Eight": points in order that a move lets its fixtures follow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Figure {
    pub id: FigureId,
    pub project_id: ProjectId,
    pub spec: FigureSpec,
}

impl Figure {
    pub fn path(&self) -> FigurePath {
        FigurePath::new(&self.spec.points, self.spec.closed)
    }
}

/// How often a move runs through its figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveRepeat {
    /// round after round, without end
    #[default]
    Loop,
    /// once, then the fixtures stay at the end of the way
    Once,
    /// there and back
    PingPong,
}

impl MoveRepeat {
    pub fn id(self) -> &'static str {
        match self {
            MoveRepeat::Loop => "loop",
            MoveRepeat::Once => "once",
            MoveRepeat::PingPong => "ping_pong",
        }
    }

    pub fn from_id(id: &str) -> DomainResult<Self> {
        [MoveRepeat::Loop, MoveRepeat::Once, MoveRepeat::PingPong]
            .into_iter()
            .find(|r| r.id() == id)
            .ok_or_else(|| DomainError::single(format!("repeat must be one of loop, once, ping_pong, was '{id}'")))
    }
}

/// How the fixtures of a move that runs once start when they have an offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnceStart {
    /// all make the same journey from its start, each one later than the one before (a "snake")
    #[default]
    Sequential,
    /// all start at once, each at its own point further along the way, and stop at its end
    Together,
}

impl OnceStart {
    pub fn id(self) -> &'static str {
        match self {
            OnceStart::Sequential => "sequential",
            OnceStart::Together => "together",
        }
    }

    pub fn from_id(id: &str) -> DomainResult<Self> {
        match id {
            "sequential" => Ok(OnceStart::Sequential),
            "together" => Ok(OnceStart::Together),
            _ => Err(DomainError::single(format!("onceStart must be sequential or together, was '{id}'"))),
        }
    }
}

/// A fixture of a move with its own corrections.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MoveFixture {
    pub fixture_id: FixtureId,
    /// own shift of pan, normalized (−1 … 1 = −255 … +255 DMX), on top of the shift of the move
    pub shift_x: f64,
    /// own shift of tilt
    pub shift_y: f64,
    /// pan mirrored around the middle of the figure
    pub mirror_x: bool,
    /// tilt mirrored around the middle of the figure
    pub mirror_y: bool,
    /// follows the figure the other way round
    pub reverse: bool,
}

impl MoveFixture {
    pub fn new(
        fixture_id: FixtureId,
        shift_x: f64,
        shift_y: f64,
        mirror_x: bool,
        mirror_y: bool,
        reverse: bool,
    ) -> DomainResult<Self> {
        Validation::new()
            .require(
                (-1.0..=1.0).contains(&shift_x) && (-1.0..=1.0).contains(&shift_y),
                "the shift of a fixture must be between -255 and 255",
            )
            .finish()?;
        Ok(Self { fixture_id, shift_x, shift_y, mirror_x, mirror_y, reverse })
    }

    /// A fixture without corrections.
    pub fn of(fixture_id: FixtureId) -> Self {
        Self { fixture_id, shift_x: 0.0, shift_y: 0.0, mirror_x: false, mirror_y: false, reverse: false }
    }
}

/// Editable properties of a move: a figure laid onto fixtures.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoveSpec {
    pub name: String,
    pub figure_id: FigureId,
    /// in order; the order decides the offset
    pub fixtures: Vec<MoveFixture>,
    /// scale of pan around the middle of the figure (1 = 100 %)
    pub size_x: f64,
    /// scale of tilt
    pub size_y: f64,
    /// shift of the whole figure in pan, normalized (−1 … 1 = −255 … +255 DMX)
    pub shift_x: f64,
    /// shift in tilt
    pub shift_y: f64,
    /// rotation around the middle of the figure, counter-clockwise, in the DMX grid
    pub rotation_degrees: f64,
    /// time for one round of the figure
    pub duration_seconds: f64,
    pub repeat: MoveRepeat,
    /// points by which each further fixture starts later (0 = all in step)
    pub step_offset: u32,
    /// how fixtures with an offset start when the move runs once
    pub once_start: OnceStart,
}

impl MoveSpec {
    pub const MAX_SIZE: f64 = 4.0;
    pub const MIN_DURATION: f64 = 0.1;
    pub const MAX_DURATION: f64 = 3600.0;
    pub const MAX_OFFSET: i64 = 1000;
    pub const DEFAULT_DURATION: f64 = 8.0;

    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: &str,
        figure_id: FigureId,
        fixtures: Vec<MoveFixture>,
        size_x: f64,
        size_y: f64,
        shift_x: f64,
        shift_y: f64,
        rotation_degrees: f64,
        duration_seconds: f64,
        repeat: MoveRepeat,
        step_offset: i64,
        once_start: OnceStart,
    ) -> DomainResult<Self> {
        let mut ids = HashSet::new();
        Validation::new()
            .require_text(name, "name")
            .require(figure_id > 0, "figureId is missing")
            .require(fixtures.iter().all(|f| ids.insert(f.fixture_id)), "a fixture is in the move twice")
            .require(
                (0.0..=Self::MAX_SIZE).contains(&size_x) && (0.0..=Self::MAX_SIZE).contains(&size_y),
                "size must be between 0 and 400 %",
            )
            .require(
                (-1.0..=1.0).contains(&shift_x) && (-1.0..=1.0).contains(&shift_y),
                "shift must be between -255 and 255",
            )
            .require((-360.0..=360.0).contains(&rotation_degrees), "rotation must be between -360 and 360°")
            .require(
                (Self::MIN_DURATION..=Self::MAX_DURATION).contains(&duration_seconds),
                "duration must be between 0.1 and 3600 s",
            )
            .require(
                (0..=Self::MAX_OFFSET).contains(&step_offset),
                format!("offset must be between 0 and {} steps", Self::MAX_OFFSET),
            )
            .finish()?;
        Ok(Self {
            name: name.trim().to_string(),
            figure_id,
            fixtures,
            size_x,
            size_y,
            shift_x,
            shift_y,
            rotation_degrees,
            duration_seconds,
            repeat,
            step_offset: step_offset as u32,
            once_start,
        })
    }

    /// A new move: the figure as drawn, 8 s per round, looping, all fixtures in step.
    pub fn of(name: &str, figure_id: FigureId, fixtures: Vec<MoveFixture>) -> DomainResult<Self> {
        Self::new(
            name,
            figure_id,
            fixtures,
            1.0,
            1.0,
            0.0,
            0.0,
            0.0,
            Self::DEFAULT_DURATION,
            MoveRepeat::Loop,
            0,
            OnceStart::Sequential,
        )
    }

    pub fn fixture_ids(&self) -> Vec<FixtureId> {
        self.fixtures.iter().map(|f| f.fixture_id).collect()
    }
}

/// A move of the project, e.g. "Eight above the stage": where pan/tilt fixtures point, following a figure or
/// standing at its single point. Pan and tilt come only from moves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Move {
    pub id: MoveId,
    pub project_id: ProjectId,
    pub spec: MoveSpec,
}
