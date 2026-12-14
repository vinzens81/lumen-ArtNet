//! The DMX engine's pure part: fixture values, layers, the programmer, master and rendering into DMX frames.

mod frame;
mod presets;
mod values;

use std::collections::{BTreeSet, HashMap};

use serde::{Deserialize, Serialize};

pub use frame::{render, DmxFrame, RenderFixture};
pub use presets::PresetRefs;
pub use values::{merge_layers, spread_head_dimmers, FixtureValues, LayerOutput};

use crate::library::AttributeGroup;
use crate::project::FixtureId;
use crate::{DomainResult, Validation};

/// Values per fixture, the currency of all layers.
pub type ValueMap = HashMap<FixtureId, FixtureValues>;

/// Grand master and blackout. Both scale all intensities as the very last step before the output.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MasterState {
    /// grand master level (0.0–1.0)
    pub level: f64,
    /// everything dark while active, the level is kept for when it is released
    pub blackout: bool,
}

impl MasterState {
    pub const FULL: MasterState = MasterState { level: 1.0, blackout: false };

    pub fn new(level: f64, blackout: bool) -> DomainResult<Self> {
        Validation::new()
            .require((0.0..=1.0).contains(&level), format!("level must be between 0 and 1, was {level}"))
            .finish()?;
        Ok(Self { level, blackout })
    }

    /// The factor applied to all intensities.
    pub fn effective_level(&self) -> f64 {
        if self.blackout { 0.0 } else { self.level }
    }
}

impl Default for MasterState {
    fn default() -> Self {
        Self::FULL
    }
}

/// Setup: building the show, the programmer is available. Show: the performance, only playback runs and the
/// programmer is locked so nothing can be changed by accident. Party: live control instead of a cue list; the
/// programmer is locked as in show mode and the playback gives no output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OperatingMode {
    #[default]
    Setup,
    Show,
    Party,
}

impl OperatingMode {
    pub fn id(self) -> &'static str {
        match self {
            OperatingMode::Setup => "setup",
            OperatingMode::Show => "show",
            OperatingMode::Party => "party",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "setup" => Some(OperatingMode::Setup),
            "show" => Some(OperatingMode::Show),
            "party" => Some(OperatingMode::Party),
            _ => None,
        }
    }
}

/// Live values set by the operator in setup mode, with the presets they come from. Every change returns a new
/// programmer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Programmer {
    fixtures: ValueMap,
    presets: PresetRefs,
}

impl Programmer {
    pub fn new(fixtures: ValueMap, presets: PresetRefs) -> Self {
        let presets = presets.only(fixtures.keys().copied());
        Self { fixtures, presets }
    }

    pub fn fixtures(&self) -> &ValueMap {
        &self.fixtures
    }

    pub fn presets(&self) -> &PresetRefs {
        &self.presets
    }

    /// Sets values for a fixture; other attributes of the fixture keep their programmer values. The fixture no
    /// longer refers to presets of the groups the values belong to.
    pub fn with(&self, fixture_id: FixtureId, values: &FixtureValues) -> Programmer {
        let mut updated = self.fixtures.clone();
        let merged = match updated.get(&fixture_id) {
            Some(existing) => existing.with(values),
            None => values.clone(),
        };
        updated.insert(fixture_id, merged);
        let touched: BTreeSet<AttributeGroup> = values.attributes().map(|a| a.group()).collect();
        Programmer::new(updated, self.presets.without(fixture_id, &touched))
    }

    /// Sets the values of a preset for a fixture and remembers that they come from it.
    pub fn with_preset(
        &self,
        fixture_id: FixtureId,
        values: &FixtureValues,
        group: AttributeGroup,
        preset_id: i64,
    ) -> Programmer {
        let programmer = self.with(fixture_id, values);
        let presets = programmer.presets.with(fixture_id, group, preset_id);
        Programmer::new(programmer.fixtures, presets)
    }

    pub fn without(&self, fixture_id: FixtureId) -> Programmer {
        let mut updated = self.fixtures.clone();
        updated.remove(&fixture_id);
        Programmer::new(updated, self.presets.without_fixture(fixture_id))
    }

    pub fn values(&self, fixture_id: FixtureId) -> FixtureValues {
        self.fixtures.get(&fixture_id).cloned().unwrap_or_default()
    }

    /// The programmer as an output layer.
    pub fn as_layer(&self, priority: i32) -> LayerOutput {
        LayerOutput { priority, fixtures: self.fixtures.clone() }
    }
}
