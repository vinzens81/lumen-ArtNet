use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use super::patterns::clamp01;
use super::{Composition, IntensityMode, Pattern, PlayMode, SequenceMode, SequenceStep, StepSequence};
use crate::library::{Attribute, Mode};
use crate::look::{Look, LookId};
use crate::movement::{Figure, Move, MoveRepeat};
use crate::output::ValueMap;
use crate::project::FixtureId;

/// Moves play with ids from here on, so they never meet a composition or look id.
pub const MOVE_IDS: i64 = 1 << 40;

/// Which attributes a fixture has: compositions only set what a fixture can do.
pub trait FixtureAttributes {
    fn has(&self, fixture_id: FixtureId, attribute: &Attribute) -> bool;

    /// Number of heads of a multi-pixel fixture, 0 for other fixtures.
    fn heads(&self, _fixture_id: FixtureId) -> u32 {
        0
    }
}

/// Every fixture has every attribute (for tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct AllAttributes;

impl FixtureAttributes for AllAttributes {
    fn has(&self, _: FixtureId, _: &Attribute) -> bool {
        true
    }
}

/// The attributes of the patched fixtures, from their modes.
#[derive(Debug, Clone, Default)]
pub struct ModeAttributes {
    fixtures: HashMap<FixtureId, (HashSet<Attribute>, u32)>,
}

impl ModeAttributes {
    pub fn new<'a>(modes: impl IntoIterator<Item = (FixtureId, &'a Mode)>) -> Self {
        let fixtures = modes
            .into_iter()
            .map(|(id, mode)| (id, (mode.attributes().into_iter().collect(), mode.heads())))
            .collect();
        Self { fixtures }
    }
}

impl FixtureAttributes for ModeAttributes {
    fn has(&self, fixture_id: FixtureId, attribute: &Attribute) -> bool {
        self.fixtures.get(&fixture_id).is_some_and(|(attributes, _)| attributes.contains(attribute))
    }

    fn heads(&self, fixture_id: FixtureId) -> u32 {
        self.fixtures.get(&fixture_id).map_or(0, |(_, heads)| *heads)
    }
}

/// A composition ready to play: its target resolved to an ordered list of fixtures.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveComposition {
    /// the composition, to keep its phase when the scene is edited during the show
    pub id: i64,
    /// what decides whether it continues seamlessly from scene to scene: the same composition
    pub source_id: Option<i64>,
    pub pattern: Arc<Pattern>,
    pub fixture_ids: Vec<FixtureId>,
    pub level: f64,
    pub speed_factor: f64,
    pub restart: bool,
    /// stands still at the end of its first run
    pub once: bool,
    /// every head of a multi-pixel fixture is an element of its own
    pub per_head: bool,
    /// its own fade-in time at GO, none = the one of the transition
    pub fade_in: Option<Duration>,
    /// its own fade-out time when it leaves the stage, none = the one of the transition
    pub fade_out: Option<Duration>,
}

impl ActiveComposition {
    /// A repeating pattern on whole fixtures (previews, tests).
    pub fn simple(id: i64, source_id: Option<i64>, pattern: Pattern, fixture_ids: Vec<FixtureId>, level: f64, speed_factor: f64, restart: bool) -> Self {
        Self {
            id,
            source_id,
            pattern: Arc::new(pattern),
            fixture_ids,
            level,
            speed_factor,
            restart,
            once: false,
            per_head: false,
            fade_in: None,
            fade_out: None,
        }
    }

    /// A composition ready to play with the given settings of its use (in a scene, on a key, on its own). It
    /// continues from scene to scene as long as it is the same composition.
    pub fn of(composition: &Composition, looks: &HashMap<LookId, Look>, level: f64, speed_factor: f64, restart: bool) -> Self {
        let sequence = Pattern::Steps(composition.sequence(looks));
        let fixture_ids = sequence.own_fixtures().unwrap_or_default();
        Self {
            once: composition.spec.play_mode == PlayMode::Once,
            ..Self::simple(composition.id, Some(composition.id), sequence, fixture_ids, level, speed_factor, restart)
        }
    }

    /// A composition on its own at full level and speed (previews, keys).
    pub fn of_full(composition: &Composition, looks: &HashMap<LookId, Look>) -> Self {
        Self::of(composition, looks, 1.0, 1.0, false)
    }

    /// A look used directly in a scene: it stays as it is. Its id is the negative look id, so it never meets a
    /// composition id, and the same look continues from one part of a scene to the next without moving.
    pub fn of_look(look_id: LookId, look: &Look, level: f64) -> Self {
        let sequence = Pattern::Steps(StepSequence {
            steps: vec![SequenceStep { hold_seconds: 1.0, fade_seconds: 0.0, values: look.values.clone() }],
            play_mode: SequenceMode::Loop,
            intensity_mode: IntensityMode::Absolute,
        });
        let fixture_ids = sequence.own_fixtures().unwrap_or_default();
        Self::simple(-look_id, Some(-look_id), sequence, fixture_ids, level, 1.0, false)
    }

    /// A move: its fixtures follow the figure. It continues from scene to scene and from one part of a scene to the
    /// next as long as it is the same move.
    pub fn of_move(movement: &Move, figure: &Figure) -> Self {
        let id = MOVE_IDS + movement.id;
        let pattern = Pattern::Move(super::MovePattern::new(movement.spec.clone(), figure.path()));
        Self {
            once: movement.spec.repeat == MoveRepeat::Once,
            ..Self::simple(id, Some(id), pattern, movement.spec.fixture_ids(), 1.0, 1.0, false)
        }
    }

    /// The same composition with its own fade times (none = the ones of the transition).
    pub fn with_fades(mut self, fade_in: Option<Duration>, fade_out: Option<Duration>) -> Self {
        self.fade_in = fade_in;
        self.fade_out = fade_out;
        self
    }

    /// Pattern time for the given time since the start: scaled by the speed, held at the end when running once.
    pub fn pattern_seconds(&self, seconds: f64) -> f64 {
        self.pattern_seconds_for(seconds, self.fixture_ids.len())
    }

    /// Like [`pattern_seconds`](Self::pattern_seconds) for a run over `count` elements (fixtures or heads).
    pub fn pattern_seconds_for(&self, seconds: f64, count: usize) -> f64 {
        let scaled = seconds * self.speed_factor;
        if self.once {
            if let Some(end) = self.pattern.once_seconds(count) {
                return scaled.min(end);
            }
        }
        scaled
    }

    /// Whether this copy continues the given running composition at GO instead of starting anew.
    pub fn continues(&self, running: &ActiveComposition) -> bool {
        !self.restart
            && self.source_id.is_some()
            && self.source_id == running.source_id
            && self.pattern.kind() == running.pattern.kind()
    }
}

/// One fixture or head the pattern runs along.
struct Element {
    fixture_id: FixtureId,
    head: u32,
}

fn elements(composition: &ActiveComposition, attributes: &dyn FixtureAttributes) -> Vec<Element> {
    let mut result = Vec::new();
    for &fixture_id in &composition.fixture_ids {
        let heads = if composition.per_head { attributes.heads(fixture_id) } else { 0 };
        if heads == 0 {
            result.push(Element { fixture_id, head: 0 });
        }
        for head in 1..=heads {
            result.push(Element { fixture_id, head });
        }
    }
    result
}

/// Values of the composition per target fixture at the given time since its start (before the speed factor). With
/// `per_head` every head of a multi-pixel fixture is an element of its own and gets its values as head attributes
/// (`red@3`).
pub fn contribution(composition: &ActiveComposition, seconds: f64, attributes: &dyn FixtureAttributes) -> ValueMap {
    let elements = elements(composition, attributes);
    let scaled = composition.pattern_seconds_for(seconds, elements.len());
    let mut result: ValueMap = HashMap::new();
    for (i, element) in elements.iter().enumerate() {
        let values = composition.pattern.values_at(scaled, i, elements.len(), element.fixture_id);
        let supported = result.entry(element.fixture_id).or_default();
        for (attribute, value) in values.iter() {
            // running along heads, the pattern's values go to the head; on a whole fixture a value keeps its own head
            // (a look can set head 1 of a dimmer pack only)
            let target = if element.head == 0 { attribute.clone() } else { attribute.with_head(element.head) };
            if attributes.has(element.fixture_id, &target) {
                supported.set(target, value);
            }
        }
    }
    result
}

/// Lays compositions over a static look:
/// - intensity, absolute: `max(base, composition × level)` (HTP)
/// - intensity, relative: `base × (1 − level + factor × level)`
/// - other attributes: `base + (composition − base) × level`; without base the composition value
/// - a color composition on a fixture without base intensity lights it with its fallback intensity × level
///
/// Compositions are applied in order, so a later one wins on the same attribute.
pub fn mix(look: &mut ValueMap, contribution: &ValueMap, pattern: &Pattern, level: f64, attributes: &dyn FixtureAttributes) {
    let dimmer = Attribute::dimmer();
    for (fixture_id, values) in contribution {
        let base = look.get(fixture_id).cloned().unwrap_or_default();
        let mut mixed = base.clone();
        for (attribute, value) in values.iter() {
            // a head without a value of its own shows the value of the whole fixture
            let base_value = base.get(attribute).or_else(|| base.get(&attribute.without_head()));
            let result = if attribute.without_head() == dimmer {
                match pattern.intensity_mode() {
                    IntensityMode::Absolute => base_value.unwrap_or(0.0).max(value * level),
                    IntensityMode::Relative => base_value.unwrap_or(0.0) * (1.0 - level + value * level),
                }
            } else {
                base_value.map_or(value, |b| b + (value - b) * level)
            };
            mixed.set(attribute.clone(), clamp01(result));
        }
        if let Some(fallback) = pattern.fallback_intensity() {
            if base.get(&dimmer).is_none() && !values.is_empty() && attributes.has(*fixture_id, &dimmer) {
                mixed.set(dimmer.clone(), clamp01(fallback * level));
            }
        }
        look.insert(*fixture_id, mixed);
    }
}

impl ActiveComposition {
    /// Applies the composition to the look at the given time since its start.
    pub fn apply(&self, look: &mut ValueMap, seconds: f64, attributes: &dyn FixtureAttributes) {
        let values = contribution(self, seconds, attributes);
        mix(look, &values, &self.pattern, self.level, attributes);
    }
}

/// Lays a whole look over another one, e.g. a scene on an extra key: intensity HTP (`max(look, value × level)`),
/// other attributes faded in by the level. Fixtures the overlay does not contain keep their values.
pub fn overlay(look: &mut ValueMap, overlay: &ValueMap, level: f64) {
    let dimmer = Attribute::dimmer();
    for (fixture_id, values) in overlay {
        let base = look.get(fixture_id).cloned().unwrap_or_default();
        let mut mixed = base.clone();
        for (attribute, value) in values.iter() {
            let base_value = base.get(attribute);
            let result = if attribute.without_head() == dimmer {
                base_value.unwrap_or(0.0).max(value * level)
            } else {
                base_value.map_or(value, |b| b + (value - b) * level)
            };
            mixed.set(attribute.clone(), clamp01(result));
        }
        look.insert(*fixture_id, mixed);
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::{Chase, ChaseDirection, Rainbow};
    use crate::output::FixtureValues;

    #[test]
    fn absolute_intensity_is_htp_with_the_base() {
        let chase = Pattern::Chase(Chase::new(1.0, 1, ChaseDirection::Forward, 0.0, 0.0, 1.0).unwrap());
        let active = ActiveComposition::simple(1, Some(1), chase, vec![1, 2], 0.5, 1.0, false);
        let mut look: ValueMap = [(2, FixtureValues::of([(Attribute::dimmer(), 0.3)]))].into();
        active.apply(&mut look, 0.5, &AllAttributes);
        assert_eq!(look[&1].get(&Attribute::dimmer()), Some(0.5));
        assert_eq!(look[&2].get(&Attribute::dimmer()), Some(0.3));
    }

    #[test]
    fn color_effects_light_dark_fixtures_with_their_fallback() {
        let rainbow = Pattern::Rainbow(Rainbow::new(10.0, 1.0, 0.0, 0.8).unwrap());
        let active = ActiveComposition::simple(1, Some(1), rainbow, vec![1], 1.0, 1.0, false);
        let mut look = ValueMap::new();
        active.apply(&mut look, 0.0, &AllAttributes);
        assert_eq!(look[&1].get(&Attribute::dimmer()), Some(0.8));
        assert_eq!(look[&1].get(&Attribute::parse("red").unwrap()), Some(1.0));
    }

    #[test]
    fn per_head_runs_along_the_heads() {
        struct Bar;
        impl FixtureAttributes for Bar {
            fn has(&self, _: FixtureId, _: &Attribute) -> bool {
                true
            }
            fn heads(&self, _: FixtureId) -> u32 {
                3
            }
        }
        let chase = Pattern::Chase(Chase::new(1.0, 1, ChaseDirection::Forward, 0.0, 0.0, 1.0).unwrap());
        let mut active = ActiveComposition::simple(1, Some(1), chase, vec![9], 1.0, 1.0, false);
        active.per_head = true;
        let values = contribution(&active, 1.5, &Bar);
        assert_eq!(values[&9].get(&Attribute::parse("dimmer@2").unwrap()), Some(1.0));
        assert_eq!(values[&9].get(&Attribute::parse("dimmer@1").unwrap()), Some(0.0));
    }
}
