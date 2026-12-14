use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{in_range, out_of_range, MoveInDark};
use crate::{DomainError, DomainResult, Validation};

/// Shape of a fade over time. A linear fade in DMX values looks fast at the start of a fade-in and slow at its end,
/// because the eye is more sensitive to changes in the dark; the other curves soften that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum FadeCurve {
    /// Constant speed in DMX values.
    #[default]
    #[serde(rename = "linear")]
    Linear,
    /// Starts and ends gently, fastest in the middle (smoothstep); also for colors and positions.
    #[serde(rename = "s-curve")]
    SCurve,
    /// Intensity follows the square of the time: softer in the dark, which looks even to the eye.
    #[serde(rename = "square")]
    Square,
}

impl FadeCurve {
    pub const ALL: [FadeCurve; 3] = [FadeCurve::Linear, FadeCurve::SCurve, FadeCurve::Square];

    pub fn id(self) -> &'static str {
        match self {
            FadeCurve::Linear => "linear",
            FadeCurve::SCurve => "s-curve",
            FadeCurve::Square => "square",
        }
    }

    pub fn parse(id: &str) -> DomainResult<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id).ok_or_else(|| {
            DomainError::single(format!("fade curve '{id}' is unknown, use [linear, s-curve, square]"))
        })
    }

    /// Intensity level for a linear level (0–1), e.g. `1 - progress` of a fade-out.
    pub fn level(self, linear: f64) -> f64 {
        match self {
            FadeCurve::Linear => linear,
            FadeCurve::SCurve => smoothstep(linear),
            FadeCurve::Square => linear * linear,
        }
    }

    /// How far colors, positions and other smooth attributes have moved to their new value.
    pub fn progress(self, linear: f64) -> f64 {
        if self == FadeCurve::SCurve { smoothstep(linear) } else { linear }
    }
}

fn smoothstep(x: f64) -> f64 {
    x * x * (3.0 - 2.0 * x)
}

/// Fade times of the GO into a scene, e.g. 0 s for a flash. They apply to the whole transition into the scene: the
/// fade-in of the scene and the fade-out of what was on stage before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct SceneTiming {
    /// overrides the project's fade-in time, none = the project's
    #[serde(with = "crate::time::option_duration_millis")]
    pub fade_in: Option<Duration>,
    /// overrides the project's fade-out time for the look on stage at GO, none = the project's
    #[serde(with = "crate::time::option_duration_millis")]
    pub fade_out: Option<Duration>,
    /// the fade-in starts this long after GO, while the fade-out starts at once
    #[serde(with = "crate::time::duration_millis")]
    pub delay: Duration,
    /// overrides the project's fade curve, none = the project's
    pub curve: Option<FadeCurve>,
    /// heads that point somewhere else move while dark
    pub move_in_dark: MoveInDark,
}

impl SceneTiming {
    pub const MAX: Duration = Duration::from_secs(600);

    pub fn new(
        fade_in: Option<Duration>,
        fade_out: Option<Duration>,
        delay: Duration,
        curve: Option<FadeCurve>,
        move_in_dark: MoveInDark,
    ) -> DomainResult<Self> {
        Validation::new()
            .require(fade_in.as_ref().is_none_or(in_range), out_of_range("fadeIn"))
            .require(fade_out.as_ref().is_none_or(in_range), out_of_range("fadeOut"))
            .require(in_range(&delay), out_of_range("delay"))
            .finish()?;
        Ok(Self { fade_in, fade_out, delay, curve, move_in_dark })
    }

    /// Times without a curve of their own and without moving in the dark.
    pub fn times(fade_in: Option<Duration>, fade_out: Option<Duration>, delay: Duration) -> DomainResult<Self> {
        Self::new(fade_in, fade_out, delay, None, MoveInDark::OFF)
    }

    /// Whether the scene uses the project's times and curve without a delay.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn fade_in_or(&self, project: Duration) -> Duration {
        self.fade_in.unwrap_or(project)
    }

    pub fn fade_out_or(&self, project: Duration) -> Duration {
        self.fade_out.unwrap_or(project)
    }

    pub fn curve_or(&self, project: FadeCurve) -> FadeCurve {
        self.curve.unwrap_or(project)
    }
}

/// Fade times of the change into a part of a scene, when the script passes its light marker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct SectionTiming {
    /// how long the light of the part takes to fade in, none = the scene's fade-in
    #[serde(with = "crate::time::option_duration_millis")]
    pub fade_in: Option<Duration>,
    /// how long the light before the marker takes to fade out, none = the scene's fade-out
    #[serde(with = "crate::time::option_duration_millis")]
    pub fade_out: Option<Duration>,
}

impl SectionTiming {
    /// The fade times of the scene.
    pub const NONE: SectionTiming = SectionTiming { fade_in: None, fade_out: None };

    pub fn new(fade_in: Option<Duration>, fade_out: Option<Duration>) -> DomainResult<Self> {
        Validation::new()
            .require(fade_in.as_ref().is_none_or(in_range), out_of_range("fadeIn"))
            .require(fade_out.as_ref().is_none_or(in_range), out_of_range("fadeOut"))
            .finish()?;
        Ok(Self { fade_in, fade_out })
    }

    pub fn is_none(&self) -> bool {
        *self == Self::NONE
    }

    pub fn fade_in_or(&self, scene: Duration) -> Duration {
        self.fade_in.unwrap_or(scene)
    }

    pub fn fade_out_or(&self, scene: Duration) -> Duration {
        self.fade_out.unwrap_or(scene)
    }
}
