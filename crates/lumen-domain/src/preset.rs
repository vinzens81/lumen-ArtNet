//! Presets: named values for one attribute group, per fixture, that scenes and the programmer refer to.

use serde::{Deserialize, Serialize};

use crate::library::AttributeGroup;
use crate::output::ValueMap;
use crate::project::ProjectId;
use crate::{DomainError, DomainResult, Validation};

pub type PresetId = i64;

/// Editable properties of a preset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PresetSpec {
    pub name: String,
    /// what the preset stores: colors or beam settings (a stored position is a move with one point)
    pub group: AttributeGroup,
}

impl PresetSpec {
    /// Groups a preset can be made for.
    pub const GROUPS: [AttributeGroup; 2] = [AttributeGroup::Color, AttributeGroup::Beam];

    pub fn new(name: &str, group: AttributeGroup) -> DomainResult<Self> {
        Validation::new()
            .require_text(name, "name")
            .require(Self::GROUPS.contains(&group), "group must be color or beam – positions are moves")
            .finish()?;
        Ok(Self { name: name.trim().to_string(), group })
    }
}

/// Named values for one attribute group, per fixture – e.g. the color "Warm" for each front light. Scenes and the
/// programmer refer to a preset, so changing it changes them all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub id: PresetId,
    pub project_id: ProjectId,
    pub spec: PresetSpec,
    /// only attributes of the preset's group, per fixture id
    pub values: ValueMap,
}

impl Preset {
    pub const MAX_PER_PROJECT: usize = 200;

    pub fn new(id: PresetId, project_id: ProjectId, spec: PresetSpec, values: ValueMap) -> DomainResult<Self> {
        for fixture_values in values.values() {
            if let Some(attribute) = fixture_values.attributes().find(|a| !spec.group.contains(a)) {
                return Err(DomainError::single(format!(
                    "A {} preset cannot hold {}",
                    spec.group.id(),
                    attribute.id()
                )));
            }
        }
        Ok(Self { id, project_id, spec, values })
    }

    /// Takes the values of the preset's group from a look, e.g. the programmer. Fixtures without any are left out.
    pub fn values_of(spec: &PresetSpec, look: &ValueMap) -> ValueMap {
        look.iter()
            .map(|(id, values)| (*id, values.filter(|a| spec.group.contains(a))))
            .filter(|(_, values)| !values.is_empty())
            .collect()
    }
}
