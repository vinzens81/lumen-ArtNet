//! Playing the cue list: GO, fades, auto-follow, light markers and moving in the dark.

mod crossfade;
mod engine;

use std::collections::HashMap;

pub use crossfade::{intensity as crossfade_intensity, is_dark, mix_simple, progress, Fade};
pub use engine::{FadeStatus, Playback, READY};

use crate::library::{Attribute, FadeBehavior, Mode};
use crate::project::FixtureId;

/// Tells how an attribute of a fixture behaves in a crossfade, honoring `fade` overrides in the profile.
pub trait FadeBehaviors {
    fn of(&self, fixture_id: FixtureId, attribute: &Attribute) -> FadeBehavior;
}

/// Uses the default of each channel function, ignoring profile overrides.
#[derive(Debug, Clone, Copy, Default)]
pub struct DefaultBehaviors;

impl FadeBehaviors for DefaultBehaviors {
    fn of(&self, _: FixtureId, attribute: &Attribute) -> FadeBehavior {
        attribute.function().default_fade()
    }
}

/// Behaviors from the modes of the patched fixtures.
#[derive(Debug, Clone, Default)]
pub struct ModeBehaviors {
    overrides: HashMap<(FixtureId, Attribute), FadeBehavior>,
}

impl ModeBehaviors {
    pub fn new<'a>(modes: impl IntoIterator<Item = (FixtureId, &'a Mode)>) -> Self {
        let mut overrides = HashMap::new();
        for (fixture_id, mode) in modes {
            for channel in &mode.channels {
                // the first channel with the attribute decides, as in the Java version
                overrides.entry((fixture_id, channel.attribute())).or_insert(channel.effective_fade_behavior());
            }
        }
        Self { overrides }
    }
}

impl FadeBehaviors for ModeBehaviors {
    fn of(&self, fixture_id: FixtureId, attribute: &Attribute) -> FadeBehavior {
        // the lookup clones the attribute key only when the fixture has overrides at all
        self.overrides
            .get(&(fixture_id, attribute.clone()))
            .copied()
            .unwrap_or_else(|| attribute.function().default_fade())
    }
}
