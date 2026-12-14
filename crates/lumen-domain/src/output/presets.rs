use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::library::AttributeGroup;
use crate::project::FixtureId;

/// Which preset the values of a fixture come from, per attribute group: e.g. fixture 3 takes its color from preset
/// "Warm". A scene that refers to a preset changes with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PresetRefs(BTreeMap<FixtureId, BTreeMap<AttributeGroup, i64>>);

impl PresetRefs {
    pub fn new(refs: BTreeMap<FixtureId, BTreeMap<AttributeGroup, i64>>) -> Self {
        Self(refs.into_iter().filter(|(_, groups)| !groups.is_empty()).collect())
    }

    pub fn refs(&self) -> &BTreeMap<FixtureId, BTreeMap<AttributeGroup, i64>> {
        &self.0
    }

    pub fn preset_of(&self, fixture_id: FixtureId, group: AttributeGroup) -> Option<i64> {
        self.0.get(&fixture_id).and_then(|groups| groups.get(&group)).copied()
    }

    pub fn with(&self, fixture_id: FixtureId, group: AttributeGroup, preset_id: i64) -> Self {
        let mut updated = self.0.clone();
        updated.entry(fixture_id).or_default().insert(group, preset_id);
        Self::new(updated)
    }

    /// Drops the references of a fixture for the given groups.
    pub fn without(&self, fixture_id: FixtureId, groups: &BTreeSet<AttributeGroup>) -> Self {
        if !self.0.contains_key(&fixture_id) {
            return self.clone();
        }
        let mut updated = self.0.clone();
        if let Some(refs) = updated.get_mut(&fixture_id) {
            refs.retain(|group, _| !groups.contains(group));
        }
        Self::new(updated)
    }

    pub fn without_fixture(&self, fixture_id: FixtureId) -> Self {
        let mut updated = self.0.clone();
        updated.remove(&fixture_id);
        Self(updated)
    }

    /// Drops every reference to a preset, e.g. when it is deleted.
    pub fn without_preset(&self, preset_id: i64) -> Self {
        let mut updated = self.0.clone();
        for groups in updated.values_mut() {
            groups.retain(|_, id| *id != preset_id);
        }
        Self::new(updated)
    }

    /// Fixtures that take values from the preset.
    pub fn fixtures_using(&self, preset_id: i64) -> BTreeSet<FixtureId> {
        self.0
            .iter()
            .filter(|(_, groups)| groups.values().any(|id| *id == preset_id))
            .map(|(fixture_id, _)| *fixture_id)
            .collect()
    }

    /// Only the references of these fixtures.
    pub fn only(&self, fixture_ids: impl IntoIterator<Item = FixtureId>) -> Self {
        let keep: BTreeSet<FixtureId> = fixture_ids.into_iter().collect();
        Self(self.0.iter().filter(|(id, _)| keep.contains(id)).map(|(id, g)| (*id, g.clone())).collect())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
