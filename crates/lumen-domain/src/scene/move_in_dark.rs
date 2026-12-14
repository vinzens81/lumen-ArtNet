//! "Move in dark" for the GO into a scene: heads that point somewhere else in the new scene dim out, move while dark
//! and dim in at their new place, instead of sweeping across the stage while lit.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{DomainResult, Validation};

pub const DEFAULT_DIM_OUT: Duration = Duration::from_millis(500);
pub const DEFAULT_TRAVEL: Duration = Duration::from_millis(1500);
pub const MAX: Duration = Duration::from_secs(60);

pub fn in_range(duration: Duration) -> bool {
    duration <= MAX
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct MoveInDark {
    /// whether the heads move in the dark at the GO into this scene
    pub enabled: bool,
    /// time to dim out the heads that move, none = the project's
    #[serde(with = "crate::time::option_duration_millis")]
    pub dim_out: Option<Duration>,
    /// time the heads get to move while dark, none = the project's
    #[serde(with = "crate::time::option_duration_millis")]
    pub travel: Option<Duration>,
}

impl MoveInDark {
    pub const OFF: MoveInDark = MoveInDark { enabled: false, dim_out: None, travel: None };

    pub fn new(enabled: bool, dim_out: Option<Duration>, travel: Option<Duration>) -> DomainResult<Self> {
        Validation::new()
            .require(dim_out.is_none_or(in_range), "dimOut must be between 0 and 60 s")
            .require(travel.is_none_or(in_range), "travel must be between 0 and 60 s")
            .finish()?;
        Ok(Self { enabled, dim_out, travel })
    }

    /// Moving in the dark with the project's times.
    pub fn on() -> Self {
        Self { enabled: true, dim_out: None, travel: None }
    }

    pub fn dim_out_or(&self, project: Duration) -> Duration {
        self.dim_out.unwrap_or(project)
    }

    pub fn travel_or(&self, project: Duration) -> Duration {
        self.travel.unwrap_or(project)
    }
}
