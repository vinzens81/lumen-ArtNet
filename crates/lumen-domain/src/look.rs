//! Looks: the first level of the show – fixed values per fixture, and the presets they come from.

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

use crate::folders;
use crate::library::AttributeGroup;
use crate::output::{FixtureValues, PresetRefs, ValueMap};
use crate::preset::Preset;
use crate::project::{FixtureId, ProjectId};
use crate::time::Instant;
use crate::{DomainResult, Validation};

pub type LookId = i64;

/// Values per fixture id together with the presets they come from: what a look or the programmer holds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Look {
    pub values: ValueMap,
    pub presets: PresetRefs,
}

impl Look {
    pub fn new(values: ValueMap, presets: PresetRefs) -> Self {
        let presets = presets.only(values.keys().copied());
        Self { values, presets }
    }

    pub fn of(values: ValueMap) -> Self {
        Self { values, presets: PresetRefs::default() }
    }

    /// Takes values from `changes` attribute by attribute, so everything the changes do not set stays as it is.
    /// Where values are taken, the preset references of the changes come along: a group taken without a reference
    /// no longer refers to a preset.
    ///
    /// `fixture_ids`: only these fixtures, none = all fixtures of the changes; `groups`: only attributes of these
    /// groups, empty = all attributes.
    pub fn merge(&self, changes: &Look, fixture_ids: Option<&HashSet<FixtureId>>, groups: &BTreeSet<AttributeGroup>) -> Look {
        let mut values = self.values.clone();
        let mut presets = self.presets.clone();
        for (fixture_id, change) in &changes.values {
            if fixture_ids.is_some_and(|ids| !ids.contains(fixture_id)) {
                continue;
            }
            let taken = change.filter(|a| groups.is_empty() || groups.contains(&a.group()));
            if taken.is_empty() {
                continue;
            }
            let merged = match values.get(fixture_id) {
                Some(existing) => existing.with(&taken),
                None => taken.clone(),
            };
            values.insert(*fixture_id, merged);
            let touched: BTreeSet<AttributeGroup> = taken.attributes().map(|a| a.group()).collect();
            presets = presets.without(*fixture_id, &touched);
            for group in touched {
                if let Some(preset) = changes.presets.preset_of(*fixture_id, group) {
                    presets = presets.with(*fixture_id, group, preset);
                }
            }
        }
        Look::new(values, presets)
    }

    /// Takes the current values of a preset for every fixture that refers to it. A fixture the preset has no values
    /// for keeps its values.
    pub fn with_preset(&self, preset: &Preset) -> Look {
        let group = preset.spec.group;
        let mut updated = self.values.clone();
        for fixture_id in self.presets.fixtures_using(preset.id) {
            let Some(preset_values) = preset.values.get(&fixture_id) else { continue };
            if self.presets.preset_of(fixture_id, group) != Some(preset.id) {
                continue;
            }
            let own = self.values.get(&fixture_id).cloned().unwrap_or_default();
            let kept = own.filter(|a| !group.contains(a));
            updated.insert(fixture_id, kept.with(preset_values));
        }
        Look::new(updated, self.presets.clone())
    }

    /// The look without pan and tilt: positions come only from moves. Fixtures left without values drop out, and so
    /// do references to position presets.
    pub fn without_positions(&self) -> Look {
        let mut result = ValueMap::new();
        for (fixture_id, values) in &self.values {
            let kept = values.filter(|a| a.group() != AttributeGroup::Position);
            if !kept.is_empty() {
                result.insert(*fixture_id, kept);
            }
        }
        let position: BTreeSet<AttributeGroup> = [AttributeGroup::Position].into();
        let mut refs = self.presets.clone();
        for fixture_id in self.values.keys() {
            refs = refs.without(*fixture_id, &position);
        }
        Look::new(result, refs)
    }

    /// Whether the look sets pan or tilt of any fixture.
    pub fn has_positions(&self) -> bool {
        self.values.values().any(|v| v.attributes().any(|a| a.group() == AttributeGroup::Position))
    }

    /// Whether any fixture refers to the preset.
    pub fn uses(&self, preset_id: i64) -> bool {
        !self.presets.fixtures_using(preset_id).is_empty()
    }

    pub fn fixture_values(&self, fixture_id: FixtureId) -> FixtureValues {
        self.values.get(&fixture_id).cloned().unwrap_or_default()
    }
}

/// Editable properties of a look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookSpec {
    pub name: String,
    /// the composition the look belongs to (recorded as a step or made by a generator); none = a shared look of the
    /// project that any composition can use
    pub owner: Option<i64>,
    /// the folder the look is listed in, e.g. "Manual" or "Auto generated"
    pub folder: String,
}

impl LookSpec {
    pub fn new(name: &str, owner: Option<i64>, folder: Option<&str>) -> DomainResult<Self> {
        let folder = folders::normalize(folder);
        Validation::new()
            .require_text(name, "name")
            .require(
                folder.chars().count() <= folders::MAX_LENGTH,
                format!("folder must have at most {} characters", folders::MAX_LENGTH),
            )
            .finish()?;
        Ok(Self { name: name.trim().to_string(), owner, folder })
    }

    /// A shared look in the default folder.
    pub fn shared(name: &str) -> DomainResult<Self> {
        Self::new(name, None, None)
    }

    pub fn is_shared(&self) -> bool {
        self.owner.is_none()
    }
}

/// The first level of the show: a look of the project with a name. Compositions play looks as their steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NamedLook {
    pub id: LookId,
    pub project_id: ProjectId,
    pub spec: LookSpec,
    pub look: Look,
}

/// An earlier content of a look, saved before its values were replaced, so the change can be undone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LookRevision {
    pub id: i64,
    pub look_id: LookId,
    pub created_at: Instant,
    /// what replaced this content, e.g. "Update from programmer"
    pub reason: String,
    pub look: Look,
}

impl LookRevision {
    /// Revisions kept per look; older ones are dropped.
    pub const KEEP: usize = 20;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Attribute;

    fn attr(id: &str) -> Attribute {
        Attribute::parse(id).unwrap()
    }

    #[test]
    fn merge_takes_only_chosen_groups_and_their_presets() {
        let base = Look::new(
            [(1, FixtureValues::of([(attr("dimmer"), 1.0), (attr("red"), 1.0)]))].into(),
            PresetRefs::default().with(1, AttributeGroup::Color, 7),
        );
        let changes = Look::of([(1, FixtureValues::of([(attr("dimmer"), 0.2), (attr("red"), 0.0)]))].into());
        let merged = base.merge(&changes, None, &[AttributeGroup::Color].into());
        assert_eq!(merged.values[&1].get(&attr("dimmer")), Some(1.0));
        assert_eq!(merged.values[&1].get(&attr("red")), Some(0.0));
        assert!(merged.presets.is_empty());
    }

    #[test]
    fn without_positions_drops_empty_fixtures() {
        let look = Look::of(
            [(1, FixtureValues::of([(attr("pan"), 0.5)])), (2, FixtureValues::of([(attr("dimmer"), 1.0), (attr("tilt"), 0.1)]))]
                .into(),
        );
        assert!(look.has_positions());
        let cleaned = look.without_positions();
        assert!(!cleaned.values.contains_key(&1));
        assert_eq!(cleaned.values[&2].len(), 1);
        assert!(!cleaned.has_positions());
    }
}
