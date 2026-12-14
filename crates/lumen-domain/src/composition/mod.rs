//! Compositions: the second level of the show – sequences of looks, effects, keys and faders.

mod active;
mod colors;
mod faders;
mod generator;
mod keys;
mod patterns;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

pub use active::{contribution, mix, overlay, ActiveComposition, AllAttributes, FixtureAttributes, ModeAttributes, MOVE_IDS};
pub use colors::{cmy as colors_cmy, hue, saturation, FixtureColors, Mixing, WheelSlot};
pub use faders::{Fader, FaderStatus, Faders, PlayableFader};
pub use generator::{generate, GeneratedStep, GeneratedSteps};
pub use keys::{ExtraKeys, KeyStatus, PlayableKey};
pub use patterns::{
    Chase, ChaseDirection, ColorCycle, Effect, Flicker, FlickerCharacter, MovePattern, Pattern, PatternKind, Rainbow,
    SequenceMode, SequenceStep, StepSequence, Wave, WaveShape,
};

use crate::folders;
use crate::library::FadeBehavior;
use crate::look::{Look, LookId};
use crate::output::{FixtureValues, ValueMap};
use crate::project::{FixtureId, GroupId, ProjectId};
use crate::{DomainError, DomainResult, Validation};

pub type CompositionId = i64;

/// An RGB color with components 0–1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
}

impl Color {
    pub fn new(red: f64, green: f64, blue: f64) -> DomainResult<Self> {
        let ok = |v: f64| (0.0..=1.0).contains(&v);
        Validation::new()
            .require(
                ok(red) && ok(green) && ok(blue),
                format!("color components must be between 0 and 1, was {red}/{green}/{blue}"),
            )
            .finish()?;
        Ok(Self { red, green, blue })
    }

    /// Linear blend: `amount` 0 = this color, 1 = the other.
    pub fn blend(self, other: Color, amount: f64) -> Color {
        Color {
            red: self.red + (other.red - self.red) * amount,
            green: self.green + (other.green - self.green) * amount,
            blue: self.blue + (other.blue - self.blue) * amount,
        }
    }

    /// h, s, v in 0–1.
    pub fn hsv(hue: f64, saturation: f64, value: f64) -> Color {
        let h = (hue - hue.floor()) * 6.0;
        let i = (h.floor() as i64) % 6;
        let f = h - h.floor();
        let p = value * (1.0 - saturation);
        let q = value * (1.0 - f * saturation);
        let t = value * (1.0 - (1.0 - f) * saturation);
        let (red, green, blue) = match i {
            0 => (value, t, p),
            1 => (q, value, p),
            2 => (p, value, t),
            3 => (p, q, value),
            4 => (t, p, value),
            _ => (value, p, q),
        };
        Color { red, green, blue }
    }

    /// A color written `#rrggbb`.
    pub fn parse_hex(hex: &str) -> Option<Color> {
        if hex.len() != 7 || !hex.starts_with('#') || !hex[1..].bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(&hex[1..], 16).ok()?;
        Some(Color {
            red: f64::from((value >> 16) & 255) / 255.0,
            green: f64::from((value >> 8) & 255) / 255.0,
            blue: f64::from(value & 255) / 255.0,
        })
    }

    pub fn to_hex(self) -> String {
        let c = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        format!("#{:02x}{:02x}{:02x}", c(self.red), c(self.green), c(self.blue))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IntensityMode {
    /// The pattern sets the intensity; with a base intensity the higher one wins (HTP).
    #[default]
    Absolute,
    /// The pattern scales the base intensity, e.g. a flickering candle around the programmed level.
    Relative,
}

impl IntensityMode {
    pub fn id(self) -> &'static str {
        match self {
            IntensityMode::Absolute => "absolute",
            IntensityMode::Relative => "relative",
        }
    }

    pub fn from_id(id: &str) -> DomainResult<Self> {
        match id {
            "absolute" => Ok(IntensityMode::Absolute),
            "relative" => Ok(IntensityMode::Relative),
            _ => Err(DomainError::single(format!("intensityMode must be absolute or relative, was '{id}'"))),
        }
    }
}

/// How a composition runs through its steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlayMode {
    /// from the first to the last step, then again
    #[default]
    Loop,
    /// there and back
    PingPong,
    /// once through, then the last step stays (e.g. a sunrise)
    Once,
}

impl PlayMode {
    pub fn id(self) -> &'static str {
        match self {
            PlayMode::Loop => "loop",
            PlayMode::PingPong => "ping_pong",
            PlayMode::Once => "once",
        }
    }

    pub fn from_id(id: &str) -> DomainResult<Self> {
        [PlayMode::Loop, PlayMode::PingPong, PlayMode::Once]
            .into_iter()
            .find(|m| m.id() == id)
            .ok_or_else(|| DomainError::single(format!("playMode must be one of loop, ping_pong, once, was '{id}'")))
    }

    fn sequence_mode(self) -> SequenceMode {
        if self == PlayMode::PingPong { SequenceMode::PingPong } else { SequenceMode::Loop }
    }
}

/// How an extra key in show mode behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyMode {
    /// Press switches on, the next press switches off.
    #[default]
    Toggle,
    /// On while the key is held down.
    Flash,
}

impl KeyMode {
    pub fn id(self) -> &'static str {
        match self {
            KeyMode::Toggle => "toggle",
            KeyMode::Flash => "flash",
        }
    }

    pub fn parse(id: &str) -> DomainResult<Self> {
        match id {
            "toggle" => Ok(KeyMode::Toggle),
            "flash" => Ok(KeyMode::Flash),
            _ => Err(DomainError::single(format!("mode must be toggle or flash, was '{id}'"))),
        }
    }
}

/// Which fixtures a generator runs an effect on, in which order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Target {
    /// Members of a group, in group order at the time the steps are generated.
    Group { group_id: GroupId },
    /// A fixed list of fixtures.
    Fixtures { fixture_ids: Vec<FixtureId> },
}

impl Target {
    pub fn fixtures(fixture_ids: Vec<FixtureId>) -> DomainResult<Self> {
        let mut distinct = fixture_ids.clone();
        distinct.sort_unstable();
        distinct.dedup();
        Validation::new().require(distinct.len() == fixture_ids.len(), "a fixture is in the target twice").finish()?;
        Ok(Target::Fixtures { fixture_ids })
    }
}

/// What the steps of a composition were generated from, kept only to generate them again with changed settings
/// ("Regenerate"); playing the composition does not use it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GeneratorSettings {
    pub effect: Effect,
    pub target: Target,
    /// every head of a multi-pixel fixture is an element of its own (a chase runs along a LED bar)
    pub per_head: bool,
}

fn valid_time(seconds: f64) -> bool {
    (0.0..=CompositionSpec::MAX_SECONDS).contains(&seconds)
}

/// Editable properties of a composition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompositionSpec {
    pub name: String,
    /// default fade into a step
    pub fade_seconds: f64,
    /// default hold of a step
    pub hold_seconds: f64,
    pub play_mode: PlayMode,
    /// absolute: sets the intensity (HTP with others); relative: scales what lies below in the scene
    pub intensity_mode: IntensityMode,
    /// the effect the steps were generated from, if any
    pub generator: Option<GeneratorSettings>,
    /// the folder the composition is listed in, e.g. "Manual" or "Auto generated"
    pub folder: String,
}

impl CompositionSpec {
    pub const MAX_SECONDS: f64 = 3600.0;
    /// Fade plus hold of a step: shorter steps would run faster than the output.
    pub const MIN_STEP_SECONDS: f64 = 0.02;

    pub fn new(
        name: &str,
        fade_seconds: f64,
        hold_seconds: f64,
        play_mode: PlayMode,
        intensity_mode: IntensityMode,
        generator: Option<GeneratorSettings>,
        folder: Option<&str>,
    ) -> DomainResult<Self> {
        let folder = folders::normalize(folder);
        Validation::new()
            .require_text(name, "name")
            .require(
                valid_time(fade_seconds) && valid_time(hold_seconds),
                "fade and hold must be between 0 and 3600 s",
            )
            .require(
                fade_seconds + hold_seconds >= Self::MIN_STEP_SECONDS,
                "fade and hold must together be at least 0.02 s",
            )
            .require(
                folder.chars().count() <= folders::MAX_LENGTH,
                format!("folder must have at most {} characters", folders::MAX_LENGTH),
            )
            .finish()?;
        Ok(Self {
            name: name.trim().to_string(),
            fade_seconds,
            hold_seconds,
            play_mode,
            intensity_mode,
            generator,
            folder,
        })
    }

    /// A new composition: 1 s fade, 2 s hold, looping, absolute intensity.
    pub fn of(name: &str) -> DomainResult<Self> {
        Self::new(name, 1.0, 2.0, PlayMode::Loop, IntensityMode::Absolute, None, None)
    }
}

/// A step of a composition: plays a look, with the composition's default times unless overridden.
///
/// A step can run in parallel with the step before it: consecutive parallel steps form one row that starts at the
/// same time and plays all its looks together. The row takes its times from its first step, so a parallel step has
/// no times of its own.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CompositionStep {
    pub look_id: LookId,
    /// fade into this step, none = the composition's default
    pub fade_seconds: Option<f64>,
    /// hold of this step, none = the composition's default
    pub hold_seconds: Option<f64>,
    /// starts together with the step before it instead of after it
    pub parallel: bool,
}

impl CompositionStep {
    pub fn new(look_id: LookId, fade_seconds: Option<f64>, hold_seconds: Option<f64>, parallel: bool) -> DomainResult<Self> {
        Validation::new()
            .require(
                fade_seconds.is_none_or(valid_time) && hold_seconds.is_none_or(valid_time),
                "fade and hold of a step must be between 0 and 3600 s",
            )
            .require(
                !parallel || (fade_seconds.is_none() && hold_seconds.is_none()),
                "a parallel step takes the times of its row and has no times of its own",
            )
            .finish()?;
        Ok(Self { look_id, fade_seconds, hold_seconds, parallel })
    }

    /// A step with the default times.
    pub fn of(look_id: LookId) -> Self {
        Self { look_id, fade_seconds: None, hold_seconds: None, parallel: false }
    }

    /// A step that runs together with the step before it.
    pub fn parallel_of(look_id: LookId) -> Self {
        Self { look_id, fade_seconds: None, hold_seconds: None, parallel: true }
    }

    pub fn fade_or(&self, default: f64) -> f64 {
        self.fade_seconds.unwrap_or(default)
    }

    pub fn hold_or(&self, default: f64) -> f64 {
        self.hold_seconds.unwrap_or(default)
    }
}

/// The second level of the show: a sequence of 1–n steps, each playing a look, fading and holding by the default
/// times of the composition or the step's own. Steps marked parallel join the row of the step before them and play
/// at the same time. A composition can be part of any number of scenes; a change applies to all of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Composition {
    pub id: CompositionId,
    pub project_id: ProjectId,
    pub spec: CompositionSpec,
    pub steps: Vec<CompositionStep>,
}

impl Composition {
    pub fn new(id: CompositionId, project_id: ProjectId, spec: CompositionSpec, steps: Vec<CompositionStep>) -> DomainResult<Self> {
        Self::validate_steps(&spec, &steps)?;
        Ok(Self { id, project_id, spec, steps })
    }

    /// Every step must last at least [`CompositionSpec::MIN_STEP_SECONDS`] with its resolved times, and the first
    /// step cannot run in parallel with a step before it.
    pub fn validate_steps(spec: &CompositionSpec, steps: &[CompositionStep]) -> DomainResult<()> {
        let mut validation = Validation::new();
        validation.require(steps.first().is_none_or(|s| !s.parallel), "the first step cannot be parallel");
        for (i, step) in steps.iter().enumerate() {
            validation.require(
                step.parallel
                    || step.fade_or(spec.fade_seconds) + step.hold_or(spec.hold_seconds) >= CompositionSpec::MIN_STEP_SECONDS,
                format!("step {}: fade and hold must together be at least 0.02 s", i + 1),
            );
        }
        validation.finish()
    }

    /// The steps as the engine plays them, with their times resolved: one step per row, playing the looks of all
    /// parallel steps together (intensity HTP, other attributes from the later step). A look that no longer exists
    /// plays as an empty step (everything of the composition dark).
    pub fn sequence(&self, looks: &HashMap<LookId, Look>) -> StepSequence {
        let mut steps = Vec::new();
        for row in self.rows() {
            let first = row[0];
            let mut values: ValueMap = HashMap::new();
            for step in &row {
                let Some(look) = looks.get(&step.look_id) else { continue };
                for (fixture_id, fixture_values) in &look.values {
                    let combined = match values.get(fixture_id) {
                        Some(earlier) => combine(earlier, fixture_values),
                        None => fixture_values.clone(),
                    };
                    values.insert(*fixture_id, combined);
                }
            }
            steps.push(SequenceStep {
                hold_seconds: first.hold_or(self.spec.hold_seconds),
                fade_seconds: first.fade_or(self.spec.fade_seconds),
                values,
            });
        }
        StepSequence { steps, play_mode: self.spec.play_mode.sequence_mode(), intensity_mode: self.spec.intensity_mode }
    }

    /// The steps grouped into rows: a step starts a new row unless it runs parallel to the one before.
    pub fn rows(&self) -> Vec<Vec<CompositionStep>> {
        let mut rows: Vec<Vec<CompositionStep>> = Vec::new();
        for step in &self.steps {
            match rows.last_mut() {
                Some(row) if step.parallel => row.push(*step),
                _ => rows.push(vec![*step]),
            }
        }
        rows
    }

    /// Ids of the looks the steps play, in step order (a look may appear more than once).
    pub fn look_ids(&self) -> Vec<LookId> {
        self.steps.iter().map(|s| s.look_id).collect()
    }
}

/// Two looks on one fixture in the same row: intensity HTP, everything else from the later look.
fn combine(earlier: &FixtureValues, later: &FixtureValues) -> FixtureValues {
    let mut result = earlier.clone();
    for (attribute, value) in later.iter() {
        if attribute.function().default_fade() == FadeBehavior::Intensity {
            let max = earlier.get(attribute).map_or(value, |e| e.max(value));
            result.set(attribute.clone(), max);
        } else {
            result.set(attribute.clone(), value);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Attribute;

    #[test]
    fn hsv_and_hex() {
        assert_eq!(Color::hsv(0.0, 1.0, 1.0), Color::new(1.0, 0.0, 0.0).unwrap());
        assert_eq!(Color::hsv(1.0 / 3.0, 1.0, 1.0).to_hex(), "#00ff00");
        assert_eq!(Color::parse_hex("#FF8000").unwrap().to_hex(), "#ff8000");
        assert!(Color::parse_hex("red").is_none());
    }

    #[test]
    fn parallel_steps_form_rows_and_combine() {
        let spec = CompositionSpec::of("c").unwrap();
        let composition = Composition::new(
            1,
            1,
            spec,
            vec![CompositionStep::of(1), CompositionStep::parallel_of(2), CompositionStep::of(3)],
        )
        .unwrap();
        assert_eq!(composition.rows().len(), 2);
        let d = Attribute::dimmer();
        let red = Attribute::parse("red").unwrap();
        let looks: HashMap<LookId, Look> = [
            (1, Look::of([(7, FixtureValues::of([(d.clone(), 0.8), (red.clone(), 0.1)]))].into())),
            (2, Look::of([(7, FixtureValues::of([(d.clone(), 0.3), (red.clone(), 0.9)]))].into())),
        ]
        .into();
        let sequence = composition.sequence(&looks);
        assert_eq!(sequence.steps[0].values[&7].get(&d), Some(0.8));
        assert_eq!(sequence.steps[0].values[&7].get(&red), Some(0.9));
        assert!(sequence.steps[1].values.is_empty());
    }

    #[test]
    fn first_step_cannot_be_parallel() {
        let spec = CompositionSpec::of("c").unwrap();
        assert!(Composition::new(1, 1, spec, vec![CompositionStep::parallel_of(1)]).is_err());
    }
}
