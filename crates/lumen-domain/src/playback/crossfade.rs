//! Mixes the outgoing look (a snapshot of the output at GO) with the incoming scene. Fade-out and fade-in run in
//! parallel, each with its own duration:
//! - intensity: straight from the old to the new value, never through a dip – rising with the fade-in (after the
//!   delay), falling with the fade-out. A fixture only one side lights fades in or out alone.
//! - smooth attributes (color, position, …): LTP, faded from the old to the new value with the fade-in; if the
//!   fixture was dark at GO the new value is taken at once (invisible, no color smearing)
//! - snap attributes (gobo, color wheel, …): LTP, jump when the fade-in starts
//! - attributes the new scene does not set keep their old value
//!
//! An optional delay holds back the fade-in while the fade-out starts at GO. A [`FadeCurve`] shapes the levels and
//! the progress of smooth attributes. Single fixtures can have fade times of their own.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::FadeBehaviors;
use crate::library::{Attribute, FadeBehavior};
use crate::output::{FixtureValues, ValueMap};
use crate::project::FixtureId;
use crate::scene::FadeCurve;

const DARK: f64 = 0.001;

/// Signed nanoseconds of a duration.
pub(crate) fn nanos(duration: Duration) -> i64 {
    duration.as_nanos().min(i64::MAX as u128) as i64
}

/// Whether a fixture gives no visible light.
pub fn is_dark(values: &FixtureValues) -> bool {
    values.get(&Attribute::dimmer()).unwrap_or(0.0) < DARK
}

/// 0 → 1 over the duration; a zero duration is complete at once, a negative elapsed time (delay) is 0.
pub fn progress(elapsed_nanos: i64, duration: Duration) -> f64 {
    if elapsed_nanos < 0 {
        return 0.0;
    }
    let total = nanos(duration);
    if total == 0 || elapsed_nanos >= total {
        return 1.0;
    }
    elapsed_nanos as f64 / total as f64
}

/// The parameters of one crossfade.
pub struct Fade<'a> {
    /// time since GO in nanoseconds
    pub elapsed: i64,
    pub fade_in: Duration,
    pub fade_out: Duration,
    /// time after GO before the fade-in starts
    pub delay: Duration,
    pub curve: FadeCurve,
    pub behaviors: &'a dyn FadeBehaviors,
    /// fixtures that were dark at GO; none = decide by the intensity in `from` (needed when `from` keeps moving)
    pub dark_at_go: Option<&'a HashSet<FixtureId>>,
    /// fixtures with a fade-in time of their own (a composition with its own times lights them)
    pub fade_in_of: &'a HashMap<FixtureId, Duration>,
    /// fixtures with a fade-out time of their own
    pub fade_out_of: &'a HashMap<FixtureId, Duration>,
}

impl Fade<'_> {
    pub fn mix(&self, from: &ValueMap, to: &ValueMap) -> ValueMap {
        let since_fade_in = self.elapsed - nanos(self.delay);
        let fade_in_started = since_fade_in >= 0;
        let fixtures: HashSet<FixtureId> = from.keys().chain(to.keys()).copied().collect();
        let empty = FixtureValues::default();
        let mut result = HashMap::with_capacity(fixtures.len());
        for fixture_id in fixtures {
            let linear_in = progress(since_fade_in, *self.fade_in_of.get(&fixture_id).unwrap_or(&self.fade_in));
            let level_in = self.curve.level(linear_in);
            let level_out =
                self.curve.level(1.0 - progress(self.elapsed, *self.fade_out_of.get(&fixture_id).unwrap_or(&self.fade_out)));
            let moved = self.curve.progress(linear_in);
            let old = from.get(&fixture_id).unwrap_or(&empty);
            let target = to.get(&fixture_id).unwrap_or(&empty);
            let was_dark = match self.dark_at_go {
                Some(dark) => dark.contains(&fixture_id),
                None => is_dark(old),
            };
            let values = mix_fixture(
                fixture_id,
                old,
                target,
                was_dark,
                level_in,
                level_out,
                moved,
                fade_in_started,
                self.behaviors,
            );
            result.insert(fixture_id, values);
        }
        result
    }
}

/// A plain crossfade without delay, curve or own times.
pub fn mix_simple(
    from: &ValueMap,
    to: &ValueMap,
    elapsed: Duration,
    fade_in: Duration,
    fade_out: Duration,
    behaviors: &dyn FadeBehaviors,
) -> ValueMap {
    let none = HashMap::new();
    Fade {
        elapsed: nanos(elapsed),
        fade_in,
        fade_out,
        delay: Duration::ZERO,
        curve: FadeCurve::Linear,
        behaviors,
        dark_at_go: None,
        fade_in_of: &none,
        fade_out_of: &none,
    }
    .mix(from, to)
}

#[allow(clippy::too_many_arguments)]
fn mix_fixture(
    fixture_id: FixtureId,
    old: &FixtureValues,
    target: &FixtureValues,
    was_dark: bool,
    level_in: f64,
    level_out: f64,
    moved: f64,
    fade_in_started: bool,
    behaviors: &dyn FadeBehaviors,
) -> FixtureValues {
    let dimmer = Attribute::dimmer();
    let mut attributes: HashSet<&Attribute> = old.attributes().chain(target.attributes()).collect();
    attributes.insert(&dimmer);
    let mut values = HashMap::with_capacity(attributes.len());
    for attribute in attributes {
        let old_value = old.get(attribute);
        let new_value = target.get(attribute);
        let behavior = behaviors.of(fixture_id, attribute);
        let value = if behavior == FadeBehavior::Intensity {
            intensity(old_value.unwrap_or(0.0), new_value.unwrap_or(0.0), level_in, level_out)
        } else {
            match (old_value, new_value) {
                (Some(o), None) => o,
                (None, None) => continue,
                (None, Some(n)) => n,
                (Some(_), Some(n)) if was_dark => n,
                (Some(o), Some(n)) if behavior == FadeBehavior::Snap => {
                    if fade_in_started { n } else { o }
                }
                (Some(o), Some(n)) => o + (n - o) * moved,
            }
        };
        values.insert(attribute.clone(), value);
    }
    FixtureValues::clamped(values)
}

/// A level going up follows the fade-in, one going down the fade-out. Fading the old value out and the new one in
/// at the same time (HTP) would dip a fixture lit on both sides, e.g. 30 % → 23 % → 100 %, with a delay or a short
/// fade-out almost to dark.
pub fn intensity(old: f64, target: f64, level_in: f64, level_out: f64) -> f64 {
    if old <= target { old + (target - old) * level_in } else { target + (old - target) * level_out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::DefaultBehaviors;

    fn attr(id: &str) -> Attribute {
        Attribute::parse(id).unwrap()
    }

    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }

    #[test]
    fn intensity_never_dips() {
        let from: ValueMap = [(1, FixtureValues::of([(attr("dimmer"), 0.3)]))].into();
        let to: ValueMap = [(1, FixtureValues::of([(attr("dimmer"), 1.0)]))].into();
        let mid = mix_simple(&from, &to, ms(500), ms(1000), ms(100), &DefaultBehaviors);
        assert!((mid[&1].get(&attr("dimmer")).unwrap() - 0.65).abs() < 1e-9);
    }

    #[test]
    fn fade_out_and_in_run_with_their_own_times() {
        let from: ValueMap = [(1, FixtureValues::of([(attr("dimmer"), 1.0)]))].into();
        let to: ValueMap = [(2, FixtureValues::of([(attr("dimmer"), 1.0)]))].into();
        let mid = mix_simple(&from, &to, ms(1000), ms(4000), ms(2000), &DefaultBehaviors);
        assert!((mid[&1].get(&attr("dimmer")).unwrap() - 0.5).abs() < 1e-9);
        assert!((mid[&2].get(&attr("dimmer")).unwrap() - 0.25).abs() < 1e-9);
    }

    #[test]
    fn colors_of_dark_fixtures_jump_and_snap_waits_for_the_fade_in() {
        let from: ValueMap = [(1, FixtureValues::of([(attr("red"), 0.0), (attr("gobo"), 0.1)]))].into();
        let to: ValueMap = [(1, FixtureValues::of([(attr("dimmer"), 1.0), (attr("red"), 1.0), (attr("gobo"), 0.9)]))].into();
        let values = mix_simple(&from, &to, ms(100), ms(1000), ms(1000), &DefaultBehaviors);
        assert_eq!(values[&1].get(&attr("red")), Some(1.0));
        assert_eq!(values[&1].get(&attr("gobo")), Some(0.9));
    }

    #[test]
    fn progress_handles_delay_and_zero() {
        assert_eq!(progress(-5, ms(10)), 0.0);
        assert_eq!(progress(0, Duration::ZERO), 1.0);
        assert_eq!(progress(nanos(ms(5)), ms(10)), 0.5);
    }
}
