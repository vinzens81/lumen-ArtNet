//! Projects: universes, patched fixtures, groups and the stage.

mod network;
mod patch;
mod stage;
mod universe;

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use network::{is_ipv4, ArtNetNode, ExpectedNode, LocalNetwork};
pub use patch::{is_hex_color, validate_patch, FixtureSpec, Group, GroupSpec, PatchIssue, PatchedFixture, MAX_ADDRESS};
pub use stage::{Position, PositionLimits, StagePlan, StageShape, StageShapeKind};
pub use universe::{ArtNetAddress, ArtNetTarget, OutputProtocol, SacnOutput, Universe, UniverseSpec};

use crate::scene::{move_in_dark, FadeCurve};
use crate::time::Instant;
use crate::{DomainResult, Validation};

pub type ProjectId = i64;
pub type FixtureId = i64;
pub type UniverseId = i64;
pub type GroupId = i64;

/// A project, e.g. a play at a venue. At most one project is active.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: ProjectId,
    pub spec: ProjectSpec,
    pub active: bool,
    pub created_at: Instant,
    pub updated_at: Instant,
}

/// Editable properties of a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectSpec {
    pub name: String,
    pub venue: Option<String>,
    /// global fade-in time of all scenes
    #[serde(with = "crate::time::duration_millis")]
    pub fade_in: Duration,
    /// global fade-out time of all scenes
    #[serde(with = "crate::time::duration_millis")]
    pub fade_out: Duration,
    /// shape of all fades, unless a scene has its own
    pub fade_curve: FadeCurve,
    /// time to dim out heads that move in the dark, unless a scene has its own
    #[serde(with = "crate::time::duration_millis")]
    pub dim_out: Duration,
    /// time heads get to move in the dark, unless a scene has its own
    #[serde(with = "crate::time::duration_millis")]
    pub travel: Duration,
}

impl ProjectSpec {
    pub const DEFAULT_FADE: Duration = Duration::from_secs(3);
    pub const MAX_FADE: Duration = Duration::from_secs(600);

    pub fn new(
        name: &str,
        venue: Option<&str>,
        fade_in: Duration,
        fade_out: Duration,
        fade_curve: FadeCurve,
        dim_out: Duration,
        travel: Duration,
    ) -> DomainResult<Self> {
        Validation::new()
            .require_text(name, "name")
            .require(fade_in <= Self::MAX_FADE, "fadeIn must be between 0 and 10 minutes")
            .require(fade_out <= Self::MAX_FADE, "fadeOut must be between 0 and 10 minutes")
            .require(move_in_dark::in_range(dim_out), "dimOut must be between 0 and 60 s")
            .require(move_in_dark::in_range(travel), "travel must be between 0 and 60 s")
            .finish()?;
        Ok(Self {
            name: name.trim().to_string(),
            venue: venue.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string),
            fade_in,
            fade_out,
            fade_curve,
            dim_out,
            travel,
        })
    }

    /// A project with linear fades and the default times for moving in the dark.
    pub fn simple(name: &str, fade_in: Duration, fade_out: Duration) -> DomainResult<Self> {
        Self::new(
            name,
            None,
            fade_in,
            fade_out,
            FadeCurve::Linear,
            move_in_dark::DEFAULT_DIM_OUT,
            move_in_dark::DEFAULT_TRAVEL,
        )
    }
}
