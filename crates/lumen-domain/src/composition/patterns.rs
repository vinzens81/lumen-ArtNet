//! What a composition does, as a pure function of time: no clock, no state. The time is already scaled by the speed
//! factor of the composition.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use super::{Color, IntensityMode};
use crate::library::Attribute;
use crate::movement::{FigurePath, FigurePoint, MoveFixture, MoveRepeat, MoveSpec, OnceStart};
use crate::output::{FixtureValues, ValueMap};
use crate::project::FixtureId;
use crate::{DomainError, DomainResult, Validation};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PatternKind {
    Chase,
    ColorCycle,
    Rainbow,
    Wave,
    Flicker,
    Steps,
    Move,
}

impl PatternKind {
    pub fn id(self) -> &'static str {
        match self {
            PatternKind::Chase => "chase",
            PatternKind::ColorCycle => "color_cycle",
            PatternKind::Rainbow => "rainbow",
            PatternKind::Wave => "wave",
            PatternKind::Flicker => "flicker",
            PatternKind::Steps => "steps",
            PatternKind::Move => "move",
        }
    }

    pub fn from_id(id: &str) -> DomainResult<Self> {
        [
            PatternKind::Chase,
            PatternKind::ColorCycle,
            PatternKind::Rainbow,
            PatternKind::Wave,
            PatternKind::Flicker,
            PatternKind::Steps,
            PatternKind::Move,
        ]
        .into_iter()
        .find(|k| k.id() == id)
        .ok_or_else(|| {
            DomainError::single(format!(
                "kind must be one of chase, color_cycle, rainbow, wave, flicker, steps, move, was '{id}'"
            ))
        })
    }
}

/// Position in a cycle, 0 ≤ result < 1.
pub(crate) fn cycle(value: f64) -> f64 {
    value - value.floor()
}

/// A moment before `seconds`: the end of a cycle without wrapping around to its start.
pub(crate) fn just_before(seconds: f64) -> f64 {
    (seconds - 1e-6).max(0.0)
}

/// Phase offset of a fixture for a spread of 0 (all the same) to 1 (evenly spread over one cycle).
fn spread_offset(spread: f64, index: usize, count: usize) -> f64 {
    if count == 0 { 0.0 } else { spread * index as f64 / count as f64 }
}

pub(crate) fn clamp01(value: f64) -> f64 {
    value.clamp(0.0, 1.0)
}

pub(crate) fn intensity(value: f64) -> FixtureValues {
    FixtureValues::of([(Attribute::dimmer(), clamp01(value))])
}

pub(crate) fn color_values(color: Color) -> FixtureValues {
    use crate::library::ChannelFunction::{Blue, Green, Red};
    FixtureValues::of([
        (Attribute::of(Red), clamp01(color.red)),
        (Attribute::of(Green), clamp01(color.green)),
        (Attribute::of(Blue), clamp01(color.blue)),
    ])
}

/// Pseudo random number 0 ≤ result < 1, always the same for the same inputs (SplitMix64, as in the Java version).
pub(crate) fn random(seed: i64, a: i64, b: i64) -> f64 {
    let mut z = (seed as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((a as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9))
        .wrapping_add((b as u64).wrapping_mul(0x94D0_49BB_1331_11EB));
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChaseDirection {
    Forward,
    Backward,
    PingPong,
    Random,
}

/// A light running along the target: `width` fixtures are on at a time, the head moves one fixture per step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chase {
    /// time per step
    pub step_seconds: f64,
    /// fixtures on at the same time (at least 1)
    pub width: u32,
    pub direction: ChaseDirection,
    /// 0 = hard on/off, 1 = fixtures fade in and out around the head
    pub softness: f64,
    /// intensity of the fixtures that are off
    pub min: f64,
    /// intensity of the fixtures that are on
    pub max: f64,
}

impl Chase {
    pub fn new(step_seconds: f64, width: i64, direction: ChaseDirection, softness: f64, min: f64, max: f64) -> DomainResult<Self> {
        Validation::new()
            .require((0.02..=3600.0).contains(&step_seconds), "stepSeconds must be between 0.02 and 3600")
            .require(width >= 1, "width must be at least 1")
            .require((0.0..=1.0).contains(&softness), "softness must be between 0 and 1")
            .require(
                (0.0..=1.0).contains(&min) && (0.0..=1.0).contains(&max),
                "min and max must be between 0 and 1",
            )
            .finish()?;
        Ok(Self { step_seconds, width: width as u32, direction, softness, min, max })
    }

    fn values_at(&self, seconds: f64, index: usize, count: usize) -> FixtureValues {
        if count == 0 {
            return FixtureValues::default();
        }
        let steps = seconds.max(0.0) / self.step_seconds;
        let step = steps.floor() as i64;
        let head = self.head_at(step, count);
        let hard = self.on_level(index, head, count);
        let mut level = hard;
        if self.softness > 0.0 && self.direction != ChaseDirection::Random {
            // continuous head position: fixtures brighten as the head approaches and fade after it passed
            let next = self.head_at(step + 1, count);
            let progress = steps - step as f64;
            let soft = (self.on_level(index, head, count) * (1.0 - progress))
                .max(self.on_level(index, next, count) * progress);
            level = hard * (1.0 - self.softness) + soft * self.softness;
        }
        intensity(self.min + (self.max - self.min) * level)
    }

    /// Forward/backward: until the head reaches the last fixture; ping-pong: there and back.
    fn once_seconds(&self, count: usize) -> Option<f64> {
        let count = count as f64;
        match self.direction {
            ChaseDirection::Forward | ChaseDirection::Backward => Some((count - 1.0).max(0.0) * self.step_seconds),
            ChaseDirection::PingPong => Some((2.0 * count - 2.0).max(0.0) * self.step_seconds),
            ChaseDirection::Random => None,
        }
    }

    /// Index of the first fixture that is on in the given step.
    fn head_at(&self, step: i64, count: usize) -> usize {
        let n = count as i64;
        match self.direction {
            ChaseDirection::Forward => step.rem_euclid(n) as usize,
            ChaseDirection::Backward => (-step).rem_euclid(n) as usize,
            ChaseDirection::PingPong => {
                if count == 1 {
                    return 0;
                }
                let period = 2 * (n - 1);
                let position = step.rem_euclid(period);
                (if position < n { position } else { period - position }) as usize
            }
            ChaseDirection::Random => (random(17, step, n) * count as f64).floor() as usize,
        }
    }

    /// 1 if the fixture is within `width` fixtures after the head (wrapping around), else 0.
    fn on_level(&self, index: usize, head: usize, count: usize) -> f64 {
        let distance = (index as i64 - head as i64).rem_euclid(count as i64);
        if distance < self.width as i64 { 1.0 } else { 0.0 }
    }
}

/// Steps through colors: each color is held, then fades into the next one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ColorCycle {
    pub colors: Vec<Color>,
    pub hold_seconds: f64,
    pub fade_seconds: f64,
    /// 0 = all fixtures show the same color, 1 = the fixtures are spread over one full cycle
    pub spread: f64,
    /// used for fixtures without a base intensity
    pub intensity: f64,
}

impl ColorCycle {
    pub fn new(colors: Vec<Color>, hold_seconds: f64, fade_seconds: f64, spread: f64, intensity: f64) -> DomainResult<Self> {
        Validation::new()
            .require(colors.len() >= 2, "a color cycle needs at least 2 colors")
            .require(
                hold_seconds >= 0.0 && fade_seconds >= 0.0 && hold_seconds + fade_seconds >= 0.05,
                "hold and fade must not be negative and together at least 0.05 s",
            )
            .require((0.0..=1.0).contains(&spread), "spread must be between 0 and 1")
            .require((0.0..=1.0).contains(&intensity), "intensity must be between 0 and 1")
            .finish()?;
        Ok(Self { colors, hold_seconds, fade_seconds, spread, intensity })
    }

    fn values_at(&self, seconds: f64, index: usize, count: usize) -> FixtureValues {
        let period = self.hold_seconds + self.fade_seconds;
        let cycle_length = period * self.colors.len() as f64;
        let t = seconds.max(0.0) + spread_offset(self.spread, index, count) * cycle_length;
        let position = t / period;
        let current = (position.floor() as i64).rem_euclid(self.colors.len() as i64) as usize;
        let within = (position - position.floor()) * period;
        let mut color = self.colors[current];
        if within > self.hold_seconds && self.fade_seconds > 0.0 {
            color = color.blend(self.colors[(current + 1) % self.colors.len()], (within - self.hold_seconds) / self.fade_seconds);
        }
        color_values(color)
    }
}

/// Runs through all hues.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Rainbow {
    /// time for one round through the color circle
    pub cycle_seconds: f64,
    pub saturation: f64,
    /// 0 = all fixtures show the same hue, 1 = the fixtures show the whole color circle
    pub spread: f64,
    /// used for fixtures without a base intensity
    pub intensity: f64,
}

impl Rainbow {
    pub fn new(cycle_seconds: f64, saturation: f64, spread: f64, intensity: f64) -> DomainResult<Self> {
        Validation::new()
            .require((0.1..=3600.0).contains(&cycle_seconds), "cycleSeconds must be between 0.1 and 3600")
            .require((0.0..=1.0).contains(&saturation), "saturation must be between 0 and 1")
            .require((0.0..=1.0).contains(&spread), "spread must be between 0 and 1")
            .require((0.0..=1.0).contains(&intensity), "intensity must be between 0 and 1")
            .finish()?;
        Ok(Self { cycle_seconds, saturation, spread, intensity })
    }

    fn values_at(&self, seconds: f64, index: usize, count: usize) -> FixtureValues {
        let hue = cycle(seconds.max(0.0) / self.cycle_seconds + spread_offset(self.spread, index, count));
        color_values(Color::hsv(hue, self.saturation, 1.0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaveShape {
    Sine,
    Triangle,
    Sawtooth,
    Square,
}

/// Intensity rising and falling periodically. Every shape starts at `min`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Wave {
    pub shape: WaveShape,
    pub period_seconds: f64,
    pub min: f64,
    pub max: f64,
    /// 0 = all fixtures in sync, 1 = spread over one period (a wave running along the target)
    pub spread: f64,
}

impl Wave {
    pub fn new(shape: WaveShape, period_seconds: f64, min: f64, max: f64, spread: f64) -> DomainResult<Self> {
        Validation::new()
            .require((0.05..=3600.0).contains(&period_seconds), "periodSeconds must be between 0.05 and 3600")
            .require(
                (0.0..=1.0).contains(&min) && (0.0..=1.0).contains(&max),
                "min and max must be between 0 and 1",
            )
            .require((0.0..=1.0).contains(&spread), "spread must be between 0 and 1")
            .finish()?;
        Ok(Self { shape, period_seconds, min, max, spread })
    }

    fn values_at(&self, seconds: f64, index: usize, count: usize) -> FixtureValues {
        // later fixtures lag behind, so the wave runs along the target
        let phase = cycle(seconds.max(0.0) / self.period_seconds - spread_offset(self.spread, index, count));
        let level = match self.shape {
            WaveShape::Sine => 0.5 - 0.5 * (2.0 * PI * phase).cos(),
            WaveShape::Triangle => {
                if phase < 0.5 { 2.0 * phase } else { 2.0 - 2.0 * phase }
            }
            WaveShape::Sawtooth => phase,
            WaveShape::Square => {
                if phase < 0.5 { 0.0 } else { 1.0 }
            }
        };
        intensity(self.min + (self.max - self.min) * level)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlickerCharacter {
    /// gentle, slow movement
    Candle,
    /// livelier, deeper dips
    Fire,
    /// mostly on, sometimes drops out
    BrokenTube,
}

impl FlickerCharacter {
    /// Random points per second at speed 1.
    pub fn rate_hz(self) -> f64 {
        match self {
            FlickerCharacter::Candle => 5.0,
            FlickerCharacter::Fire => 11.0,
            FlickerCharacter::BrokenTube => 7.0,
        }
    }

    fn depth(self) -> f64 {
        match self {
            FlickerCharacter::Candle => 0.6,
            FlickerCharacter::Fire | FlickerCharacter::BrokenTube => 1.0,
        }
    }
}

/// Irregular flickering around the base intensity (relative). Random, but with a fixed seed: the same time always
/// gives the same value, so a rehearsal looks like the show.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Flicker {
    pub character: FlickerCharacter,
    /// how far the intensity drops at most (0–1)
    pub strength: f64,
    /// 1 = natural speed of the character
    pub speed: f64,
    pub seed: i64,
}

impl Flicker {
    pub fn new(character: FlickerCharacter, strength: f64, speed: f64, seed: i64) -> DomainResult<Self> {
        Validation::new()
            .require((0.0..=1.0).contains(&strength), "strength must be between 0 and 1")
            .require((0.1..=10.0).contains(&speed), "speed must be between 0.1 and 10")
            .finish()?;
        Ok(Self { character, strength, speed, seed })
    }

    /// The intensity factor (1 = base intensity).
    fn values_at(&self, seconds: f64, index: usize) -> FixtureValues {
        let t = seconds.max(0.0) * self.character.rate_hz() * self.speed;
        let index = index as i64;
        let drop = match self.character {
            FlickerCharacter::Candle => self.noise(t, index, 0),
            FlickerCharacter::Fire => 0.65 * self.noise(t, index, 0) + 0.35 * self.noise(t * 2.3, index, 1),
            FlickerCharacter::BrokenTube => {
                if random(self.seed, index, t.floor() as i64) < 0.12 { 1.0 } else { 0.05 * self.noise(t, index, 0) }
            }
        };
        intensity(1.0 - self.strength * self.character.depth() * drop)
    }

    /// Smooth random value 0–1: random points per time unit, eased in between.
    fn noise(&self, t: f64, index: i64, octave: i64) -> f64 {
        let step = t.floor() as i64;
        let a = random(self.seed.wrapping_add(octave), index, step);
        let b = random(self.seed.wrapping_add(octave), index, step + 1);
        let f = t - step as f64;
        let eased = f * f * (3.0 - 2.0 * f);
        a + (b - a) * eased
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SequenceMode {
    #[default]
    Loop,
    PingPong,
}

/// A step of a sequence with its times resolved.
#[derive(Debug, Clone, PartialEq)]
pub struct SequenceStep {
    pub hold_seconds: f64,
    pub fade_seconds: f64,
    /// normalized values per fixture
    pub values: ValueMap,
}

impl SequenceStep {
    fn duration(&self) -> f64 {
        self.fade_seconds + self.hold_seconds
    }
}

/// A free sequence of looks (steps), like a chaser. Each step first fades in from the previous step, then holds. A
/// fixture that is not in a step is dark in that step; its other attributes keep their last value.
#[derive(Debug, Clone, PartialEq)]
pub struct StepSequence {
    pub steps: Vec<SequenceStep>,
    pub play_mode: SequenceMode,
    pub intensity_mode: IntensityMode,
}

impl StepSequence {
    fn own_fixtures(&self) -> Vec<FixtureId> {
        let ids: BTreeSet<FixtureId> = self.steps.iter().flat_map(|s| s.values.keys().copied()).collect();
        ids.into_iter().collect()
    }

    /// Once through all steps; the last step stays (ping-pong: without going back).
    fn once_seconds(&self) -> Option<f64> {
        if self.steps.is_empty() {
            return None;
        }
        Some(just_before(self.steps.iter().map(SequenceStep::duration).sum()))
    }

    fn values_at(&self, seconds: f64, fixture_id: FixtureId) -> FixtureValues {
        if self.steps.is_empty() {
            return FixtureValues::default();
        }
        let order = self.order();
        let total: f64 = order.iter().map(|i| self.steps[*i].duration()).sum();
        let mut t = cycle(seconds.max(0.0) / total) * total;
        for (position, index) in order.iter().enumerate() {
            let step = &self.steps[*index];
            if t < step.duration() || position == order.len() - 1 {
                let previous = &self.steps[order[(position + order.len() - 1) % order.len()]];
                let progress = if step.fade_seconds <= 0.0 { 1.0 } else { (t / step.fade_seconds).min(1.0) };
                return blend(&look(previous, fixture_id), &look(step, fixture_id), progress);
            }
            t -= step.duration();
        }
        unreachable!("the last step always matches")
    }

    /// Step indexes in playing order: 0..n-1, or 0..n-1..1 for ping-pong.
    fn order(&self) -> Vec<usize> {
        let mut result: Vec<usize> = (0..self.steps.len()).collect();
        if self.play_mode == SequenceMode::PingPong && self.steps.len() > 2 {
            result.extend((1..self.steps.len() - 1).rev());
        }
        result
    }
}

/// Values of a fixture in a step: not in the step = dark.
fn look(step: &SequenceStep, fixture_id: FixtureId) -> FixtureValues {
    match step.values.get(&fixture_id) {
        None => intensity(0.0),
        Some(values) if values.get(&Attribute::dimmer()).is_some() => values.clone(),
        Some(values) => values.with(&intensity(0.0)),
    }
}

/// Linear blend; attributes only one side has keep that side's value.
fn blend(from: &FixtureValues, to: &FixtureValues, progress: f64) -> FixtureValues {
    let attributes: HashSet<&Attribute> = from.attributes().chain(to.attributes()).collect();
    let mut result = HashMap::with_capacity(attributes.len());
    for attribute in attributes {
        let value = match (from.get(attribute), to.get(attribute)) {
            (Some(a), Some(b)) => a + (b - a) * progress,
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => continue,
        };
        result.insert(attribute.clone(), value);
    }
    FixtureValues::clamped(result)
}

/// A move: its fixtures follow a figure, each from its own starting point, at an even speed along the way. Sets
/// only pan and tilt.
///
/// 1. progress of fixture `i`: loop `frac(t / duration + share(i × offset))`, ping-pong the same with every second
///    round backwards, once from the start to the end of the way (see [`OnceStart`]); reverse `1 − p`
/// 2. point on the way at that share of its length
/// 3. mirrored around the middle of the figure (the middle of its bounding box)
/// 4. `middle + shift + own shift + rotation(size ⊙ (point − middle))`, limited to 0–255
#[derive(Debug, Clone, PartialEq)]
pub struct MovePattern {
    spec: MoveSpec,
    path: FigurePath,
    indexes: HashMap<FixtureId, usize>,
}

impl MovePattern {
    pub fn new(spec: MoveSpec, path: FigurePath) -> Self {
        let indexes = spec.fixtures.iter().enumerate().map(|(i, f)| (f.fixture_id, i)).collect();
        Self { spec, path, indexes }
    }

    pub fn spec(&self) -> &MoveSpec {
        &self.spec
    }

    pub fn path(&self) -> &FigurePath {
        &self.path
    }

    /// Once: when the last fixture has reached the end of its way.
    fn once_seconds(&self) -> Option<f64> {
        if self.spec.repeat != MoveRepeat::Once {
            return None;
        }
        let rounds = if self.spec.once_start == OnceStart::Together {
            1.0
        } else {
            let last = self.spec.fixtures.len().saturating_sub(1) as i64 * i64::from(self.spec.step_offset);
            self.delay_rounds(last) + 1.0
        };
        Some(rounds * self.spec.duration_seconds)
    }

    fn values_at(&self, seconds: f64, fixture_id: FixtureId) -> FixtureValues {
        let Some(own) = self.indexes.get(&fixture_id) else {
            return FixtureValues::default();
        };
        let point = self.position(seconds, *own);
        FixtureValues::of([
            (Attribute::of(crate::library::ChannelFunction::Pan), point.x),
            (Attribute::of(crate::library::ChannelFunction::Tilt), point.y),
        ])
    }

    /// Where the fixture at `index` of the move points, `seconds` after the move started.
    pub fn position(&self, seconds: f64, index: usize) -> FigurePoint {
        let fixture = &self.spec.fixtures[index];
        let mut share = self.share(seconds.max(0.0) / self.spec.duration_seconds, index as i64 * i64::from(self.spec.step_offset));
        if fixture.reverse {
            share = 1.0 - share;
        }
        self.place(self.path.at(share), fixture)
    }

    /// Progress along the way for a fixture starting `start_step` points later than the first.
    fn share(&self, rounds: f64, start_step: i64) -> f64 {
        let start_share = self.path.share_at(start_step.rem_euclid(self.path.point_count() as i64));
        match self.spec.repeat {
            MoveRepeat::Loop => cycle(rounds + start_share),
            MoveRepeat::PingPong => {
                let progress = rounds + start_share;
                let round = progress.floor() as i64;
                let within = progress - round as f64;
                if round % 2 == 0 { within } else { 1.0 - within }
            }
            MoveRepeat::Once => match self.spec.once_start {
                OnceStart::Sequential => (rounds - self.delay_rounds(start_step)).clamp(0.0, 1.0),
                // a closed figure: one round back to the own starting point; an open one: to its end
                OnceStart::Together => {
                    if self.path.closed() { start_share + rounds.min(1.0) } else { (start_share + rounds).min(1.0) }
                }
            },
        }
    }

    /// Rounds it takes from the first point to the point `start_step` steps later (past the end: more rounds).
    fn delay_rounds(&self, start_step: i64) -> f64 {
        let n = self.path.point_count() as i64;
        start_step.div_euclid(n) as f64 + self.path.share_at(start_step.rem_euclid(n))
    }

    /// Mirror, size, rotation and shift, limited to the DMX range.
    fn place(&self, point: FigurePoint, fixture: &MoveFixture) -> FigurePoint {
        let center = self.path.center();
        let x = if fixture.mirror_x { 2.0 * center.x - point.x } else { point.x };
        let y = if fixture.mirror_y { 2.0 * center.y - point.y } else { point.y };
        let dx = (x - center.x) * self.spec.size_x;
        let dy = (y - center.y) * self.spec.size_y;
        let angle = self.spec.rotation_degrees.to_radians();
        let (sin, cos) = angle.sin_cos();
        let rx = dx * cos - dy * sin;
        let ry = dx * sin + dy * cos;
        FigurePoint::raw(
            clamp01(center.x + self.spec.shift_x + fixture.shift_x + rx),
            clamp01(center.y + self.spec.shift_y + fixture.shift_y + ry),
        )
    }
}

/// An effect a generator turns into steps; also kept with a composition to generate them again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Effect {
    Chase(Chase),
    ColorCycle(ColorCycle),
    Rainbow(Rainbow),
    Wave(Wave),
    Flicker(Flicker),
}

impl Effect {
    pub fn kind(&self) -> PatternKind {
        match self {
            Effect::Chase(_) => PatternKind::Chase,
            Effect::ColorCycle(_) => PatternKind::ColorCycle,
            Effect::Rainbow(_) => PatternKind::Rainbow,
            Effect::Wave(_) => PatternKind::Wave,
            Effect::Flicker(_) => PatternKind::Flicker,
        }
    }

    pub fn into_pattern(self) -> Pattern {
        match self {
            Effect::Chase(p) => Pattern::Chase(p),
            Effect::ColorCycle(p) => Pattern::ColorCycle(p),
            Effect::Rainbow(p) => Pattern::Rainbow(p),
            Effect::Wave(p) => Pattern::Wave(p),
            Effect::Flicker(p) => Pattern::Flicker(p),
        }
    }
}

/// What a composition plays: an effect, a sequence of steps or a move.
#[derive(Debug, Clone, PartialEq)]
pub enum Pattern {
    Chase(Chase),
    ColorCycle(ColorCycle),
    Rainbow(Rainbow),
    Wave(Wave),
    Flicker(Flicker),
    Steps(StepSequence),
    Move(MovePattern),
}

impl Pattern {
    pub fn kind(&self) -> PatternKind {
        match self {
            Pattern::Chase(_) => PatternKind::Chase,
            Pattern::ColorCycle(_) => PatternKind::ColorCycle,
            Pattern::Rainbow(_) => PatternKind::Rainbow,
            Pattern::Wave(_) => PatternKind::Wave,
            Pattern::Flicker(_) => PatternKind::Flicker,
            Pattern::Steps(_) => PatternKind::Steps,
            Pattern::Move(_) => PatternKind::Move,
        }
    }

    /// Values for one fixture of the target: `seconds` since the composition started, `index` the position of the
    /// fixture in the target order of `count` fixtures; `fixture_id` for patterns that store values per fixture.
    pub fn values_at(&self, seconds: f64, index: usize, count: usize, fixture_id: FixtureId) -> FixtureValues {
        match self {
            Pattern::Chase(p) => p.values_at(seconds, index, count),
            Pattern::ColorCycle(p) => p.values_at(seconds, index, count),
            Pattern::Rainbow(p) => p.values_at(seconds, index, count),
            Pattern::Wave(p) => p.values_at(seconds, index, count),
            Pattern::Flicker(p) => p.values_at(seconds, index),
            Pattern::Steps(p) => p.values_at(seconds, fixture_id),
            Pattern::Move(p) => p.values_at(seconds, fixture_id),
        }
    }

    /// How the intensity of the pattern combines with the intensity of the scene base.
    pub fn intensity_mode(&self) -> IntensityMode {
        match self {
            Pattern::Flicker(_) => IntensityMode::Relative,
            Pattern::Steps(p) => p.intensity_mode,
            _ => IntensityMode::Absolute,
        }
    }

    /// Intensity for fixtures without a base intensity, for patterns that only set the color.
    pub fn fallback_intensity(&self) -> Option<f64> {
        match self {
            Pattern::ColorCycle(p) => Some(p.intensity),
            Pattern::Rainbow(p) => Some(p.intensity),
            _ => None,
        }
    }

    /// Time after which a composition that runs only once stands still at its end, e.g. a sunrise that stays up.
    /// None for patterns without an end (random chase, flicker).
    pub fn once_seconds(&self, count: usize) -> Option<f64> {
        match self {
            Pattern::Chase(p) => p.once_seconds(count),
            Pattern::ColorCycle(p) => Some((p.colors.len() as f64 - 1.0) * (p.hold_seconds + p.fade_seconds)),
            Pattern::Rainbow(p) => Some(just_before(p.cycle_seconds)),
            Pattern::Wave(p) => Some(just_before(p.period_seconds)),
            Pattern::Flicker(_) => None,
            Pattern::Steps(p) => p.once_seconds(),
            Pattern::Move(p) => p.once_seconds(),
        }
    }

    /// Fixtures the pattern itself defines (step sequences, moves); otherwise the composition target is used.
    pub fn own_fixtures(&self) -> Option<Vec<FixtureId>> {
        match self {
            Pattern::Steps(p) => Some(p.own_fixtures()),
            Pattern::Move(p) => Some(p.spec.fixture_ids()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dimmer(values: &FixtureValues) -> f64 {
        values.get(&Attribute::dimmer()).unwrap()
    }

    #[test]
    fn random_matches_java_splitmix() {
        // the same formula as the Java version; values are stable across runs
        let a = random(17, 3, 4);
        assert!((0.0..1.0).contains(&a));
        assert_eq!(a, random(17, 3, 4));
        assert_ne!(a, random(17, 4, 4));
    }

    #[test]
    fn forward_chase_runs_along() {
        let chase = Pattern::Chase(Chase::new(1.0, 1, ChaseDirection::Forward, 0.0, 0.0, 1.0).unwrap());
        assert_eq!(dimmer(&chase.values_at(0.5, 0, 3, 1)), 1.0);
        assert_eq!(dimmer(&chase.values_at(1.5, 0, 3, 1)), 0.0);
        assert_eq!(dimmer(&chase.values_at(1.5, 1, 3, 1)), 1.0);
        assert_eq!(chase.once_seconds(3), Some(2.0));
    }

    #[test]
    fn ping_pong_chase_turns() {
        let chase = Chase::new(1.0, 1, ChaseDirection::PingPong, 0.0, 0.0, 1.0).unwrap();
        let heads: Vec<_> = (0..6).map(|s| chase.head_at(s, 3)).collect();
        assert_eq!(heads, vec![0, 1, 2, 1, 0, 1]);
    }

    #[test]
    fn wave_starts_at_min() {
        let wave = Pattern::Wave(Wave::new(WaveShape::Sine, 2.0, 0.2, 0.8, 0.0).unwrap());
        assert!((dimmer(&wave.values_at(0.0, 0, 1, 1)) - 0.2).abs() < 1e-9);
        assert!((dimmer(&wave.values_at(1.0, 0, 1, 1)) - 0.8).abs() < 1e-9);
    }

    #[test]
    fn step_sequence_fades_between_steps() {
        let step = |level: f64| SequenceStep {
            hold_seconds: 1.0,
            fade_seconds: 1.0,
            values: [(1, intensity(level))].into(),
        };
        let sequence = Pattern::Steps(StepSequence {
            steps: vec![step(0.0), step(1.0)],
            play_mode: SequenceMode::Loop,
            intensity_mode: IntensityMode::Absolute,
        });
        assert!((dimmer(&sequence.values_at(0.5, 0, 1, 1)) - 0.5).abs() < 1e-9);
        assert_eq!(dimmer(&sequence.values_at(1.5, 0, 1, 1)), 0.0);
        assert_eq!(dimmer(&sequence.values_at(3.5, 0, 1, 1)), 1.0);
        assert!((dimmer(&sequence.values_at(2.5, 0, 1, 1)) - 0.5).abs() < 1e-9);
        // a fixture not in the sequence is dark
        assert_eq!(dimmer(&sequence.values_at(3.5, 0, 1, 2)), 0.0);
    }
}
