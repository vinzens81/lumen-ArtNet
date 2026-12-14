//! Looks: fixed values recorded from the programmer – everything except pan and tilt, which come only from moves.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use lumen_domain::library::AttributeGroup;
use lumen_domain::look::{Look, LookRevision, LookSpec, NamedLook};
use lumen_domain::scene::Scene;
use lumen_domain::time::Clock;

use crate::events::{StateEvents, StateTopic};
use crate::output::OutputEngine;
use crate::project::Projects;
use crate::{AppError, AppResult};

/// What recording takes from the programmer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordOptions {
    /// false: the programmer replaces the whole look; true: only the attributes the programmer sets are taken
    pub merge: bool,
    /// merge only these fixtures, `None` = all fixtures in the programmer
    pub fixture_ids: Option<HashSet<i64>>,
    /// merge only attributes of these groups, empty = all
    pub groups: BTreeSet<AttributeGroup>,
}

impl RecordOptions {
    pub fn new(merge: bool, fixture_ids: Option<HashSet<i64>>, groups: BTreeSet<AttributeGroup>) -> AppResult<Self> {
        if !merge && (fixture_ids.is_some() || !groups.is_empty()) {
            return Err(AppError::invalid(
                "fixtureIds and groups only apply when merging – replacing takes the whole programmer",
            ));
        }
        Ok(Self { merge, fixture_ids, groups })
    }
}

/// Looks of a project. Recording and loading work with the programmer and therefore only for the active project.
pub struct LookService {
    projects: Projects,
    output: Arc<OutputEngine>,
    events: Arc<StateEvents>,
    clock: Arc<dyn Clock>,
}

impl LookService {
    pub fn new(projects: Projects, output: Arc<OutputEngine>, events: Arc<StateEvents>, clock: Arc<dyn Clock>) -> Self {
        Self { projects, output, events, clock }
    }

    fn published<T>(&self, value: T) -> AppResult<T> {
        self.events.publish(StateTopic::Looks);
        Ok(value)
    }

    /// Shared looks and those of compositions, by name.
    pub fn looks(&self, project_id: i64) -> AppResult<Vec<NamedLook>> {
        self.projects.require(project_id)?;
        self.projects.looks(project_id)
    }

    pub fn look(&self, project_id: i64, look_id: i64) -> AppResult<NamedLook> {
        self.projects.require(project_id)?;
        self.projects.db().require(project_id, look_id)
    }

    /// Creates a shared look, from the programmer or empty (dark).
    pub fn create(&self, project_id: i64, name: &str, record_from_programmer: bool) -> AppResult<NamedLook> {
        if record_from_programmer {
            self.projects.require_active(project_id)?;
        } else {
            self.projects.require(project_id)?;
        }
        let content =
            if record_from_programmer { self.output.programmer_look().without_positions() } else { Look::default() };
        let created =
            self.projects.db().create(NamedLook { id: 0, project_id, spec: LookSpec::shared(name)?, look: content })?;
        self.published(created)
    }

    /// Renames the look, makes it shared, and moves it to a folder (`None` = the folder it is in). A shared look
    /// cannot be given back to a composition.
    pub fn update(
        &self,
        project_id: i64,
        look_id: i64,
        name: &str,
        shared: bool,
        folder: Option<&str>,
    ) -> AppResult<NamedLook> {
        let mut look = self.look(project_id, look_id)?;
        if !shared && look.spec.is_shared() {
            return Err(AppError::conflict("A shared look cannot be given back to a composition"));
        }
        let spec = LookSpec::new(
            name,
            if shared { None } else { look.spec.owner },
            Some(folder.unwrap_or(&look.spec.folder)),
        )?;
        if spec == look.spec {
            return Ok(look);
        }
        look.spec = spec;
        self.projects.db().save(&look)?;
        self.published(look)
    }

    /// A shared copy of the look.
    pub fn duplicate(&self, project_id: i64, look_id: i64) -> AppResult<NamedLook> {
        let original = self.look(project_id, look_id)?;
        let spec = LookSpec::new(&format!("{} (copy)", original.spec.name), None, Some(&original.spec.folder))?;
        let copy = self.projects.db().create(NamedLook { id: 0, project_id, spec, look: original.look })?;
        self.published(copy)
    }

    /// Takes the current programmer into the look. The content before is kept as a revision.
    pub fn record(&self, project_id: i64, look_id: i64, options: &RecordOptions) -> AppResult<NamedLook> {
        self.projects.require_active(project_id)?;
        let look = self.look(project_id, look_id)?;
        let programmer = self.output.programmer_look().without_positions();
        let content = if options.merge {
            look.look.merge(&programmer, options.fixture_ids.as_ref(), &options.groups)
        } else {
            programmer
        };
        self.replace(look, content, if options.merge { "Merge from programmer" } else { "Update from programmer" })
    }

    /// Earlier contents of the look, newest first.
    pub fn revisions(&self, project_id: i64, look_id: i64) -> AppResult<Vec<LookRevision>> {
        self.look(project_id, look_id)?;
        self.projects.revisions(look_id)
    }

    /// Puts an earlier content back; the current one becomes a revision, so the restore can be undone as well.
    pub fn restore(&self, project_id: i64, look_id: i64, revision_id: i64) -> AppResult<NamedLook> {
        let look = self.look(project_id, look_id)?;
        let revision = match self.projects.db().find::<LookRevision>(revision_id)? {
            Some(r) if r.look_id == look_id => r,
            _ => {
                return Err(AppError::not_found(format!(
                    "Revision {revision_id} does not exist for look {look_id}"
                )));
            }
        };
        self.replace(look, revision.look, "Restore")
    }

    /// Replaces the content of a look, keeping the old content as a revision.
    fn replace(&self, mut look: NamedLook, content: Look, reason: &str) -> AppResult<NamedLook> {
        if look.look == content {
            return Ok(look);
        }
        save_revision(&self.projects, look.id, self.clock.now(), reason, &look.look)?;
        look.look = content;
        self.projects.db().save(&look)?;
        self.published(look)
    }

    /// Replaces the programmer with the values of the look, to preview and edit it.
    pub fn load_into_programmer(&self, project_id: i64, look_id: i64) -> AppResult<()> {
        self.projects.require_active(project_id)?;
        self.output.load_look(&self.look(project_id, look_id)?.look)
    }

    /// Deletes a look that nothing plays; otherwise a conflict names what plays it.
    pub fn delete(&self, project_id: i64, look_id: i64) -> AppResult<()> {
        self.look(project_id, look_id)?;
        let mut users: Vec<String> = self
            .projects
            .compositions(project_id)?
            .iter()
            .filter(|c| c.look_ids().contains(&look_id))
            .map(|c| format!("\"{}\"", c.spec.name))
            .collect();
        users.extend(
            self.projects
                .scenes(project_id)?
                .iter()
                .filter(|s| uses_look(s, look_id))
                .map(|s| format!("scene {}", s.spec.number)),
        );
        if !users.is_empty() {
            return Err(AppError::conflict(format!(
                "The look is played by {} – remove it from there first",
                users.join(", ")
            )));
        }
        self.projects.delete_look(look_id)?;
        self.published(())
    }
}

fn uses_look(scene: &Scene, look_id: i64) -> bool {
    scene.looks.iter().any(|l| l.look_id == look_id)
        || scene.sections.iter().any(|s| s.looks.iter().any(|l| l.look_id == look_id))
}

/// Saves an earlier content of a look and drops all but the newest revisions.
pub(crate) fn save_revision(
    projects: &Projects,
    look_id: i64,
    created_at: lumen_domain::time::Instant,
    reason: &str,
    look: &Look,
) -> AppResult<()> {
    projects.db().create(LookRevision { id: 0, look_id, created_at, reason: reason.to_string(), look: look.clone() })?;
    for old in projects.revisions(look_id)?.into_iter().skip(LookRevision::KEEP) {
        projects.db().delete::<LookRevision>(old.id)?;
    }
    Ok(())
}
