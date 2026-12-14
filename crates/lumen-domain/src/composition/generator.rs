//! Turns an effect (chase, color cycle, rainbow, wave, flicker) into the steps of an ordinary composition. The
//! effect is sampled at the points where it changes direction or color, and the steps fade linearly in between –
//! close to the effect, and afterwards every step can be edited like a recorded one.
//!
//! Pure functions: the same input always gives the same steps (flicker uses its seed).

use super::patterns::intensity;
use super::{
    contribution, ActiveComposition, Chase, ChaseDirection, ColorCycle, CompositionSpec, Effect, FixtureAttributes, Flicker,
    FlickerCharacter, IntensityMode, Pattern, Rainbow, SequenceMode, SequenceStep, StepSequence, Wave, WaveShape,
};
use crate::library::Attribute;
use crate::output::ValueMap;
use crate::project::FixtureId;

const RAINBOW_STEPS: usize = 12;
const WAVE_STEPS: usize = 16;
const FLICKER_STEPS: usize = 48;
const SAMPLES_PER_COLOR: usize = 4;
const MIN_RANDOM_STEPS: usize = 16;

/// A generated step: values per fixture (head attributes like `red@3` for multi-pixel fixtures) and optional
/// times of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedStep {
    pub values: ValueMap,
    pub fade_seconds: Option<f64>,
    pub hold_seconds: Option<f64>,
}

impl GeneratedStep {
    fn of(values: ValueMap) -> Self {
        Self { values, fade_seconds: None, hold_seconds: None }
    }
}

/// Steps a generator made from an effect: an ordinary step sequence with default times and per-step overrides,
/// ready to be stored as a composition and edited like any other.
#[derive(Debug, Clone, PartialEq)]
pub struct GeneratedSteps {
    pub steps: Vec<GeneratedStep>,
    pub fade_seconds: f64,
    pub hold_seconds: f64,
    pub play_mode: SequenceMode,
    pub intensity_mode: IntensityMode,
}

impl GeneratedSteps {
    fn new(steps: Vec<GeneratedStep>, fade_seconds: f64, hold_seconds: f64, play_mode: SequenceMode, intensity_mode: IntensityMode) -> Self {
        Self { steps, fade_seconds: fade_seconds.max(0.0), hold_seconds: hold_seconds.max(0.0), play_mode, intensity_mode }
    }

    /// The steps with their times resolved, as the engine plays them.
    pub fn sequence(&self) -> StepSequence {
        StepSequence {
            steps: self
                .steps
                .iter()
                .map(|s| SequenceStep {
                    hold_seconds: s.hold_seconds.unwrap_or(self.hold_seconds),
                    fade_seconds: s.fade_seconds.unwrap_or(self.fade_seconds),
                    values: s.values.clone(),
                })
                .collect(),
            play_mode: self.play_mode,
            intensity_mode: self.intensity_mode,
        }
    }
}

/// As many samples as wanted, but no step shorter than the engine allows (very fast effects get fewer).
fn samples(wanted: usize, seconds: f64) -> usize {
    let fitting = (seconds / CompositionSpec::MIN_STEP_SECONDS).floor() as usize;
    wanted.min(fitting).max(2)
}

/// The target of an effect: samples its values at a point in time, per fixture (and head).
struct Sampler<'a> {
    fixture_ids: &'a [FixtureId],
    per_head: bool,
    attributes: &'a dyn FixtureAttributes,
}

impl Sampler<'_> {
    fn sample(&self, pattern: &Pattern, seconds: f64) -> ValueMap {
        let mut composition = ActiveComposition::simple(0, None, pattern.clone(), self.fixture_ids.to_vec(), 1.0, 1.0, false);
        composition.per_head = self.per_head;
        contribution(&composition, seconds, self.attributes)
    }

    fn element_count(&self) -> usize {
        if !self.per_head {
            return self.fixture_ids.len();
        }
        self.fixture_ids.iter().map(|id| self.attributes.heads(*id).max(1) as usize).sum()
    }

    /// Color effects light their fixtures with their own intensity (0 = leave the intensity to others).
    fn with_intensity(&self, mut values: ValueMap, level: f64) -> ValueMap {
        if level <= 0.0 {
            return values;
        }
        for (fixture_id, fixture_values) in values.iter_mut() {
            if self.attributes.has(*fixture_id, &Attribute::dimmer()) {
                *fixture_values = fixture_values.with(&intensity(level));
            }
        }
        values
    }
}

/// Generates the steps of an effect on the target (`fixture_ids` in order); with `per_head` every head of a
/// multi-pixel fixture is an element of its own.
pub fn generate(effect: &Effect, fixture_ids: &[FixtureId], per_head: bool, attributes: &dyn FixtureAttributes) -> GeneratedSteps {
    let target = Sampler { fixture_ids, per_head, attributes };
    match effect {
        Effect::Chase(chase) => generate_chase(chase, &target),
        Effect::ColorCycle(cycle) => generate_color_cycle(cycle, &target),
        Effect::Rainbow(rainbow) => generate_rainbow(rainbow, &target),
        Effect::Wave(wave) => generate_wave(wave, &target),
        Effect::Flicker(flicker) => generate_flicker(flicker, &target),
    }
}

fn generate_chase(chase: &Chase, target: &Sampler) -> GeneratedSteps {
    let count = target.element_count();
    let step = chase.step_seconds;
    let hard = |direction| Pattern::Chase(Chase { direction, softness: 0.0, ..chase.clone() });
    if chase.direction == ChaseDirection::Random {
        let pattern = hard(ChaseDirection::Random);
        let steps = (0..MIN_RANDOM_STEPS.max(2 * count))
            .map(|i| GeneratedStep::of(target.sample(&pattern, (i as f64 + 0.5) * step)))
            .collect();
        return GeneratedSteps::new(steps, 0.0, step, SequenceMode::Loop, IntensityMode::Absolute);
    }
    // the head runs forward or backward; ping-pong is the forward run played back and forth
    let direction =
        if chase.direction == ChaseDirection::Backward { ChaseDirection::Backward } else { ChaseDirection::Forward };
    let pattern = hard(direction);
    let steps = (0..count).map(|i| GeneratedStep::of(target.sample(&pattern, (i as f64 + 0.5) * step))).collect();
    let play_mode = if chase.direction == ChaseDirection::PingPong { SequenceMode::PingPong } else { SequenceMode::Loop };
    GeneratedSteps::new(steps, chase.softness * step, (1.0 - chase.softness) * step, play_mode, IntensityMode::Absolute)
}

fn generate_color_cycle(cycle: &ColorCycle, target: &Sampler) -> GeneratedSteps {
    let period = cycle.hold_seconds + cycle.fade_seconds;
    let colors = cycle.colors.len();
    let pattern = Pattern::ColorCycle(cycle.clone());
    let sample = |seconds: f64| GeneratedStep::of(target.with_intensity(target.sample(&pattern, seconds), cycle.intensity));
    if cycle.spread == 0.0 {
        // exactly the cycle: each color fades in from the one before, then holds
        let steps = (0..colors).map(|i| sample(i as f64 * period)).collect();
        return GeneratedSteps::new(steps, cycle.fade_seconds, cycle.hold_seconds, SequenceMode::Loop, IntensityMode::Absolute);
    }
    // spread fixtures are at different colors at the same time: sample the cycle evenly
    let count = samples(colors * SAMPLES_PER_COLOR, period * colors as f64);
    let interval = period * colors as f64 / count as f64;
    let steps = (0..count).map(|i| sample(i as f64 * interval)).collect();
    GeneratedSteps::new(steps, interval, 0.0, SequenceMode::Loop, IntensityMode::Absolute)
}

fn generate_rainbow(rainbow: &Rainbow, target: &Sampler) -> GeneratedSteps {
    let count = samples(RAINBOW_STEPS, rainbow.cycle_seconds);
    let interval = rainbow.cycle_seconds / count as f64;
    let pattern = Pattern::Rainbow(rainbow.clone());
    let steps = (0..count)
        .map(|i| GeneratedStep::of(target.with_intensity(target.sample(&pattern, i as f64 * interval), rainbow.intensity)))
        .collect();
    GeneratedSteps::new(steps, interval, 0.0, SequenceMode::Loop, IntensityMode::Absolute)
}

fn generate_wave(wave: &Wave, target: &Sampler) -> GeneratedSteps {
    let period = wave.period_seconds;
    let pattern = Pattern::Wave(wave.clone());
    if wave.spread == 0.0 && wave.shape == WaveShape::Square {
        let steps = vec![
            GeneratedStep::of(target.sample(&pattern, 0.25 * period)),
            GeneratedStep::of(target.sample(&pattern, 0.75 * period)),
        ];
        return GeneratedSteps::new(steps, 0.0, period / 2.0, SequenceMode::Loop, IntensityMode::Absolute);
    }
    if wave.spread == 0.0 && wave.shape == WaveShape::Triangle {
        let steps = vec![
            GeneratedStep::of(target.sample(&pattern, 0.0)),
            GeneratedStep::of(target.sample(&pattern, 0.5 * period)),
        ];
        return GeneratedSteps::new(steps, period / 2.0, 0.0, SequenceMode::Loop, IntensityMode::Absolute);
    }
    let count = samples(WAVE_STEPS, period);
    let interval = period / count as f64;
    let hard = wave.shape == WaveShape::Square;
    let steps = (0..count)
        .map(|i| {
            let values = target.sample(&pattern, (i as f64 + if hard { 0.5 } else { 0.0 }) * interval);
            // a sawtooth drops back to its low at once
            let jump = wave.shape == WaveShape::Sawtooth && wave.spread == 0.0 && i == 0;
            GeneratedStep {
                values,
                fade_seconds: jump.then_some(0.0),
                hold_seconds: jump.then_some(interval),
            }
        })
        .collect();
    if hard {
        GeneratedSteps::new(steps, 0.0, interval, SequenceMode::Loop, IntensityMode::Absolute)
    } else {
        GeneratedSteps::new(steps, interval, 0.0, SequenceMode::Loop, IntensityMode::Absolute)
    }
}

fn generate_flicker(flicker: &Flicker, target: &Sampler) -> GeneratedSteps {
    // one random point per step, as the flicker itself has one per time unit
    let interval = (1.0 / (flicker.character.rate_hz() * flicker.speed)).max(CompositionSpec::MIN_STEP_SECONDS);
    let hard = flicker.character == FlickerCharacter::BrokenTube;
    let pattern = Pattern::Flicker(flicker.clone());
    let steps = (0..FLICKER_STEPS)
        .map(|i| GeneratedStep::of(target.sample(&pattern, (i as f64 + if hard { 0.5 } else { 0.0 }) * interval)))
        .collect();
    if hard {
        GeneratedSteps::new(steps, 0.0, interval, SequenceMode::Loop, IntensityMode::Relative)
    } else {
        GeneratedSteps::new(steps, interval, 0.0, SequenceMode::Loop, IntensityMode::Relative)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::AllAttributes;

    #[test]
    fn chase_gives_one_step_per_fixture() {
        let chase = Effect::Chase(Chase::new(0.5, 1, ChaseDirection::Forward, 0.0, 0.0, 1.0).unwrap());
        let generated = generate(&chase, &[1, 2, 3], false, &AllAttributes);
        assert_eq!(generated.steps.len(), 3);
        assert_eq!(generated.hold_seconds, 0.5);
        let dimmer = Attribute::dimmer();
        assert_eq!(generated.steps[1].values[&2].get(&dimmer), Some(1.0));
        assert_eq!(generated.steps[1].values[&1].get(&dimmer), Some(0.0));
    }

    #[test]
    fn rainbow_is_sampled_in_twelve_steps() {
        let rainbow = Effect::Rainbow(Rainbow::new(12.0, 1.0, 0.0, 1.0).unwrap());
        let generated = generate(&rainbow, &[1], false, &AllAttributes);
        assert_eq!(generated.steps.len(), 12);
        assert_eq!(generated.fade_seconds, 1.0);
    }
}
