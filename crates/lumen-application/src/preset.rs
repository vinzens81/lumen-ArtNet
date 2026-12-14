//! Presets: named colors or beam settings per fixture that looks refer to.

use std::collections::HashSet;
use std::sync::Arc;

use lumen_domain::library::AttributeGroup;
use lumen_domain::output::ValueMap;
use lumen_domain::preset::{Preset, PresetSpec};

use crate::events::{StateEvents, StateTopic};
use crate::output::OutputEngine;
use crate::project::Projects;
use crate::{AppError, AppResult};

/// Presets of a project. Recording and applying work with the programmer and therefore only for the active project.
pub struct PresetService {
    projects: Projects,
    output: Arc<OutputEngine>,
    events: Arc<StateEvents>,
}

impl PresetService {
    pub fn new(projects: Projects, output: Arc<OutputEngine>, events: Arc<StateEvents>) -> Self {
        Self { projects, output, events }
    }

    pub fn presets(&self, project_id: i64) -> AppResult<Vec<Preset>> {
        self.projects.require(project_id)?;
        self.projects.presets(project_id)
    }

    /// Records a preset from the programmer values of the given fixtures (only the attributes of the group). The
    /// programmer then refers to the new preset, so a look recorded next uses it.
    pub fn create(&self, project_id: i64, name: &str, group: AttributeGroup, fixture_ids: &[i64]) -> AppResult<Preset> {
        self.projects.require_active(project_id)?;
        let spec = PresetSpec::new(name, group)?;
        if self.projects.presets(project_id)?.len() >= Preset::MAX_PER_PROJECT {
            return Err(AppError::conflict(format!("A project has at most {} presets", Preset::MAX_PER_PROJECT)));
        }
        let values = self.programmer_values(&spec, fixture_ids)?;
        let created = self.projects.db().create(Preset::new(0, project_id, spec, values)?)?;
        let ids: Vec<i64> = created.values.keys().copied().collect();
        self.output.apply_preset(&ids, &created)?;
        self.events.publish(StateTopic::Presets);
        Ok(created)
    }

    /// Takes the programmer values of the given fixtures into the preset; its other fixtures keep their values. All
    /// looks that refer to the preset change with it.
    pub fn record(&self, project_id: i64, preset_id: i64, fixture_ids: &[i64]) -> AppResult<Preset> {
        self.projects.require_active(project_id)?;
        let mut preset = self.require_preset(project_id, preset_id)?;
        let recorded = self.programmer_values(&preset.spec, fixture_ids)?;
        preset.values.extend(recorded);
        self.projects.db().save(&preset)?;
        let applied: Vec<i64> = fixture_ids.iter().copied().filter(|id| preset.values.contains_key(id)).collect();
        self.output.apply_preset(&applied, &preset)?;
        self.propagate(project_id, &preset)?;
        Ok(preset)
    }

    pub fn rename(&self, project_id: i64, preset_id: i64, name: &str) -> AppResult<Preset> {
        let mut preset = self.require_preset(project_id, preset_id)?;
        preset.spec = PresetSpec::new(name, preset.spec.group)?;
        self.projects.db().save(&preset)?;
        self.events.publish(StateTopic::Presets);
        Ok(preset)
    }

    /// Sets the preset's values on the given fixtures in the programmer; fixtures it has no values for are skipped.
    pub fn apply(&self, project_id: i64, preset_id: i64, fixture_ids: &[i64]) -> AppResult<()> {
        self.projects.require_active(project_id)?;
        let preset = self.require_preset(project_id, preset_id)?;
        self.output.apply_preset(fixture_ids, &preset)
    }

    /// Deletes the preset; looks keep the values they have but no longer change with it.
    pub fn delete(&self, project_id: i64, preset_id: i64) -> AppResult<()> {
        self.require_preset(project_id, preset_id)?;
        self.projects.db().delete::<Preset>(preset_id)?;
        for mut look in self.projects.looks(project_id)? {
            if look.look.uses(preset_id) {
                look.look.presets = look.look.presets.without_preset(preset_id);
                self.projects.db().save(&look)?;
            }
        }
        self.output.preset_deleted(preset_id);
        self.events.publish(StateTopic::Presets);
        self.events.publish(StateTopic::Looks);
        Ok(())
    }

    /// Every look that refers to the preset and the programmer take its new values.
    fn propagate(&self, project_id: i64, preset: &Preset) -> AppResult<()> {
        for mut named in self.projects.looks(project_id)? {
            if named.look.uses(preset.id) {
                let updated = named.look.with_preset(preset);
                if updated != named.look {
                    named.look = updated;
                    self.projects.db().save(&named)?;
                }
            }
        }
        self.output.preset_changed(preset);
        self.events.publish(StateTopic::Presets);
        self.events.publish(StateTopic::Looks);
        Ok(())
    }

    /// Programmer values of the given fixtures for the preset's group; an error if there are none.
    fn programmer_values(&self, spec: &PresetSpec, fixture_ids: &[i64]) -> AppResult<ValueMap> {
        let selected: HashSet<i64> = fixture_ids.iter().copied().collect();
        let mut from_programmer = self.output.programmer_values();
        from_programmer.retain(|id, _| selected.contains(id));
        let values = Preset::values_of(spec, &from_programmer);
        if values.is_empty() {
            return Err(AppError::invalid(format!(
                "The selected fixtures have no {} values in the programmer – set some first",
                spec.group.id()
            )));
        }
        Ok(values)
    }

    fn require_preset(&self, project_id: i64, preset_id: i64) -> AppResult<Preset> {
        self.projects.require(project_id)?;
        self.projects.db().require(project_id, preset_id)
    }
}
