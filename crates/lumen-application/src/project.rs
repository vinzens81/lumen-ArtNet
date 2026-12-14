//! Projects, their patch (universes, fixtures, groups) and the stage view.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lumen_domain::composition::Composition;
use lumen_domain::look::{LookRevision, NamedLook};
use lumen_domain::movement::{Figure, Move};
use lumen_domain::preset::Preset;
use lumen_domain::project::{
    validate_patch, FixtureSpec, Group, GroupSpec, PatchIssue, PatchedFixture, Position, Project, ProjectSpec,
    StagePlan, StageShape, Universe, UniverseSpec,
};
use lumen_domain::scene::Scene;
use lumen_domain::time::Clock;

use crate::events::{PatchListeners, StateEvents, StateTopic};
use crate::library::FixtureLibrary;
use crate::store::{Blob, Db, Kind};
use crate::{AppError, AppResult};

/// Sorting of the lists the clients show.
pub(crate) fn by_name(a: &str, b: &str) -> std::cmp::Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

pub(crate) fn project_not_found(id: i64) -> AppError {
    AppError::not_found(format!("Project {id} does not exist"))
}

/// Queries shared by the services.
#[derive(Clone)]
pub struct Projects {
    db: Db,
}

impl Projects {
    pub fn new(db: Db) -> Self {
        Self { db }
    }

    pub fn db(&self) -> &Db {
        &self.db
    }

    /// All projects, by name.
    pub fn all(&self) -> AppResult<Vec<Project>> {
        let mut projects: Vec<Project> = self.db.every()?;
        projects.sort_by(|a, b| by_name(&a.spec.name, &b.spec.name).then(a.id.cmp(&b.id)));
        Ok(projects)
    }

    pub fn require(&self, id: i64) -> AppResult<Project> {
        self.db.find::<Project>(id)?.ok_or_else(|| project_not_found(id))
    }

    pub fn active(&self) -> AppResult<Option<Project>> {
        Ok(self.db.every::<Project>()?.into_iter().find(|p| p.active))
    }

    /// The project, if it is the active one: the programmer belongs to the active project.
    pub fn require_active(&self, id: i64) -> AppResult<Project> {
        let project = self.require(id)?;
        if !project.active {
            return Err(AppError::conflict(format!(
                "The programmer belongs to the active project – activate project {id} first"
            )));
        }
        Ok(project)
    }

    /// Universes of the project, by number.
    pub fn universes(&self, project_id: i64) -> AppResult<Vec<Universe>> {
        let mut universes: Vec<Universe> = self.db.all(project_id)?;
        universes.sort_by_key(|u| (u.spec.number, u.id));
        Ok(universes)
    }

    /// Fixtures of the project, by sort order and name.
    pub fn fixtures(&self, project_id: i64) -> AppResult<Vec<PatchedFixture>> {
        let mut fixtures: Vec<PatchedFixture> = self.db.all(project_id)?;
        fixtures.sort_by(|a, b| {
            a.spec.sort_order.cmp(&b.spec.sort_order).then_with(|| by_name(&a.spec.name, &b.spec.name)).then(a.id.cmp(&b.id))
        });
        Ok(fixtures)
    }

    /// Groups of the project, by sort order and name.
    pub fn groups(&self, project_id: i64) -> AppResult<Vec<Group>> {
        let mut groups: Vec<Group> = self.db.all(project_id)?;
        groups.sort_by(|a, b| {
            a.spec.sort_order.cmp(&b.spec.sort_order).then_with(|| by_name(&a.spec.name, &b.spec.name)).then(a.id.cmp(&b.id))
        });
        Ok(groups)
    }

    /// Shared looks and those of compositions, by name.
    pub fn looks(&self, project_id: i64) -> AppResult<Vec<NamedLook>> {
        let mut looks: Vec<NamedLook> = self.db.all(project_id)?;
        looks.sort_by(|a, b| by_name(&a.spec.name, &b.spec.name).then(a.id.cmp(&b.id)));
        Ok(looks)
    }

    /// Compositions of the project, by name.
    pub fn compositions(&self, project_id: i64) -> AppResult<Vec<Composition>> {
        let mut compositions: Vec<Composition> = self.db.all(project_id)?;
        compositions.sort_by(|a, b| by_name(&a.spec.name, &b.spec.name).then(a.id.cmp(&b.id)));
        Ok(compositions)
    }

    /// Scenes of the project, by number.
    pub fn scenes(&self, project_id: i64) -> AppResult<Vec<Scene>> {
        let mut scenes: Vec<Scene> = self.db.all(project_id)?;
        scenes.sort_by_key(|s| (s.spec.number, s.id));
        Ok(scenes)
    }

    /// Presets of the project in the order they were made.
    pub fn presets(&self, project_id: i64) -> AppResult<Vec<Preset>> {
        self.db.all(project_id)
    }

    /// Figures of the project, by name.
    pub fn figures(&self, project_id: i64) -> AppResult<Vec<Figure>> {
        let mut figures: Vec<Figure> = self.db.all(project_id)?;
        figures.sort_by(|a, b| by_name(&a.spec.name, &b.spec.name).then(a.id.cmp(&b.id)));
        Ok(figures)
    }

    /// Moves of the project, by name.
    pub fn moves(&self, project_id: i64) -> AppResult<Vec<Move>> {
        let mut moves: Vec<Move> = self.db.all(project_id)?;
        moves.sort_by(|a, b| by_name(&a.spec.name, &b.spec.name).then(a.id.cmp(&b.id)));
        Ok(moves)
    }

    /// Revisions of a look, newest first.
    pub fn revisions(&self, look_id: i64) -> AppResult<Vec<LookRevision>> {
        let mut revisions: Vec<LookRevision> = self.db.all(look_id)?;
        revisions.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));
        Ok(revisions)
    }

    /// Deletes a look with its revisions.
    pub fn delete_look(&self, look_id: i64) -> AppResult<()> {
        self.db.store().delete_owned(Kind::LookRevision, look_id)?;
        self.db.delete::<NamedLook>(look_id)
    }
}

/// Creates, changes, deletes and activates projects.
pub struct ProjectService {
    projects: Projects,
    clock: Arc<dyn Clock>,
    listeners: Arc<PatchListeners>,
}

impl ProjectService {
    pub fn new(projects: Projects, clock: Arc<dyn Clock>, listeners: Arc<PatchListeners>) -> Self {
        Self { projects, clock, listeners }
    }

    pub fn projects(&self) -> AppResult<Vec<Project>> {
        self.projects.all()
    }

    pub fn project(&self, id: i64) -> AppResult<Project> {
        self.projects.require(id)
    }

    pub fn active_project(&self) -> AppResult<Option<Project>> {
        self.projects.active()
    }

    /// Creates a project. If there is no active project yet, the new one becomes active.
    pub fn create(&self, spec: ProjectSpec) -> AppResult<Project> {
        let now = self.clock.now();
        let created =
            self.projects.db.create(Project { id: 0, spec, active: false, created_at: now, updated_at: now })?;
        if self.projects.active()?.is_none() {
            return self.activate(created.id);
        }
        self.listeners.patch_changed();
        Ok(created)
    }

    pub fn update(&self, id: i64, spec: ProjectSpec) -> AppResult<Project> {
        let mut project = self.projects.require(id)?;
        project.spec = spec;
        project.updated_at = self.clock.now();
        self.projects.db.save(&project)?;
        self.listeners.patch_changed();
        Ok(project)
    }

    /// Deletes the project with everything in it.
    pub fn delete(&self, id: i64) -> AppResult<()> {
        self.projects.require(id)?;
        delete_project_content(&self.projects, id)?;
        self.projects.db.delete::<Project>(id)?;
        self.listeners.patch_changed();
        Ok(())
    }

    /// Makes the project the only active project.
    pub fn activate(&self, id: i64) -> AppResult<Project> {
        self.projects.require(id)?;
        for mut project in self.projects.db.every::<Project>()? {
            let active = project.id == id;
            if project.active != active {
                project.active = active;
                self.projects.db.save(&project)?;
            }
        }
        self.listeners.patch_changed();
        self.projects.require(id)
    }
}

/// Removes all documents of a project, but not the project itself.
pub(crate) fn delete_project_content(projects: &Projects, id: i64) -> AppResult<()> {
    let store = projects.db.store();
    for look in projects.db.all::<NamedLook>(id)? {
        store.delete_owned(Kind::LookRevision, look.id)?;
    }
    for kind in Kind::ALL {
        match kind {
            Kind::Project | Kind::LookRevision => {}
            Kind::Faders | Kind::ExpectedNodes | Kind::PartyMatrix | Kind::PlaybackState => store.delete(kind, id)?,
            _ => store.delete_owned(kind, id)?,
        }
    }
    store.put_blob(&stage_plan_key(id), None)
}

/// Universes, fixtures and groups of a project. All methods check that the objects belong to the project.
pub struct PatchService {
    projects: Projects,
    library: Arc<FixtureLibrary>,
    listeners: Arc<PatchListeners>,
}

impl PatchService {
    pub fn new(projects: Projects, library: Arc<FixtureLibrary>, listeners: Arc<PatchListeners>) -> Self {
        Self { projects, library, listeners }
    }

    fn db(&self) -> &Db {
        &self.projects.db
    }

    fn notify<T>(&self, result: T) -> AppResult<T> {
        self.listeners.patch_changed();
        Ok(result)
    }

    // --- Universes -------------------------------------------------------------------------------------------

    pub fn universes(&self, project_id: i64) -> AppResult<Vec<Universe>> {
        self.projects.require(project_id)?;
        self.projects.universes(project_id)
    }

    pub fn create_universe(&self, project_id: i64, spec: UniverseSpec) -> AppResult<Universe> {
        self.projects.require(project_id)?;
        self.require_unique_number(project_id, spec.number, None)?;
        let created = self.db().create(Universe { id: 0, project_id, spec })?;
        self.notify(created)
    }

    pub fn update_universe(&self, project_id: i64, universe_id: i64, spec: UniverseSpec) -> AppResult<Universe> {
        let mut universe = self.require_universe(project_id, universe_id)?;
        self.require_unique_number(project_id, spec.number, Some(universe_id))?;
        universe.spec = spec;
        self.db().save(&universe)?;
        self.notify(universe)
    }

    /// Fails as long as fixtures are still patched in the universe.
    pub fn delete_universe(&self, project_id: i64, universe_id: i64) -> AppResult<()> {
        let universe = self.require_universe(project_id, universe_id)?;
        let in_use = self.projects.fixtures(project_id)?.iter().filter(|f| f.spec.universe_id == universe_id).count();
        if in_use > 0 {
            return Err(AppError::conflict(format!(
                "{} is still used by {in_use} {}",
                universe.display_name(),
                if in_use == 1 { "fixture" } else { "fixtures" }
            )));
        }
        self.db().delete::<Universe>(universe_id)?;
        self.notify(())
    }

    fn require_unique_number(&self, project_id: i64, number: u32, own_id: Option<i64>) -> AppResult<()> {
        let taken =
            self.projects.universes(project_id)?.iter().any(|u| u.spec.number == number && Some(u.id) != own_id);
        if taken {
            return Err(AppError::conflict(format!("Universe {number} already exists in this project")));
        }
        Ok(())
    }

    fn require_universe(&self, project_id: i64, universe_id: i64) -> AppResult<Universe> {
        self.db().require(project_id, universe_id)
    }

    // --- Fixtures --------------------------------------------------------------------------------------------

    pub fn fixtures(&self, project_id: i64) -> AppResult<Vec<PatchedFixture>> {
        self.projects.require(project_id)?;
        self.projects.fixtures(project_id)
    }

    pub fn create_fixture(&self, project_id: i64, spec: FixtureSpec) -> AppResult<PatchedFixture> {
        self.projects.require(project_id)?;
        self.require_universe_reference(project_id, &spec)?;
        let created = self.db().create(PatchedFixture { id: 0, project_id, spec })?;
        self.notify(created)
    }

    pub fn update_fixture(&self, project_id: i64, fixture_id: i64, spec: FixtureSpec) -> AppResult<PatchedFixture> {
        let mut fixture = self.db().require::<PatchedFixture>(project_id, fixture_id)?;
        self.require_universe_reference(project_id, &spec)?;
        fixture.spec = spec;
        self.db().save(&fixture)?;
        self.notify(fixture)
    }

    /// Deletes the fixture and removes it from all groups.
    pub fn delete_fixture(&self, project_id: i64, fixture_id: i64) -> AppResult<()> {
        self.db().require::<PatchedFixture>(project_id, fixture_id)?;
        self.db().delete::<PatchedFixture>(fixture_id)?;
        for mut group in self.projects.groups(project_id)? {
            if group.spec.fixture_ids.contains(&fixture_id) {
                group.spec.fixture_ids.retain(|id| *id != fixture_id);
                self.db().save(&group)?;
            }
        }
        self.notify(())
    }

    /// A fixture must reference a universe of the same project; type and mode may be missing (temporarily).
    fn require_universe_reference(&self, project_id: i64, spec: &FixtureSpec) -> AppResult<()> {
        match self.db().find::<Universe>(spec.universe_id)? {
            Some(u) if u.project_id == project_id => Ok(()),
            _ => Err(AppError::invalid(format!("universeId {} does not exist in this project", spec.universe_id))),
        }
    }

    // --- Groups ----------------------------------------------------------------------------------------------

    pub fn groups(&self, project_id: i64) -> AppResult<Vec<Group>> {
        self.projects.require(project_id)?;
        self.projects.groups(project_id)
    }

    pub fn create_group(&self, project_id: i64, spec: GroupSpec) -> AppResult<Group> {
        self.projects.require(project_id)?;
        self.require_members_in_project(project_id, &spec)?;
        let created = self.db().create(Group { id: 0, project_id, spec })?;
        self.notify(created)
    }

    pub fn update_group(&self, project_id: i64, group_id: i64, spec: GroupSpec) -> AppResult<Group> {
        let mut group = self.db().require::<Group>(project_id, group_id)?;
        self.require_members_in_project(project_id, &spec)?;
        group.spec = spec;
        self.db().save(&group)?;
        self.notify(group)
    }

    pub fn delete_group(&self, project_id: i64, group_id: i64) -> AppResult<()> {
        self.db().require::<Group>(project_id, group_id)?;
        self.db().delete::<Group>(group_id)?;
        self.notify(())
    }

    fn require_members_in_project(&self, project_id: i64, spec: &GroupSpec) -> AppResult<()> {
        let known: HashSet<i64> = self.projects.fixtures(project_id)?.iter().map(|f| f.id).collect();
        let unknown: Vec<i64> = spec.fixture_ids.iter().copied().filter(|id| !known.contains(id)).collect();
        if !unknown.is_empty() {
            return Err(AppError::invalid(format!("Fixtures {unknown:?} do not exist in this project")));
        }
        Ok(())
    }

    // --- Issues ----------------------------------------------------------------------------------------------

    /// Validates the patch against the current fixture library.
    pub fn issues(&self, project_id: i64) -> AppResult<Vec<PatchIssue>> {
        self.projects.require(project_id)?;
        let fixtures = self.projects.fixtures(project_id)?;
        let types: HashMap<String, _> = fixtures
            .iter()
            .filter_map(|f| self.library.fixture_type(&f.spec.fixture_type_id).map(|t| (t.id.clone(), t)))
            .collect();
        Ok(validate_patch(&self.projects.universes(project_id)?, &fixtures, |id| types.get(id).map(|t| t.as_ref())))
    }
}

pub(crate) fn stage_plan_key(project_id: i64) -> String {
    format!("stage-plan/{project_id}")
}

/// Stage view: where fixtures hang, how they are drawn and an optional floor plan image behind them.
pub struct StageService {
    projects: Projects,
    listeners: Arc<PatchListeners>,
    events: Arc<StateEvents>,
}

impl StageService {
    pub fn new(projects: Projects, listeners: Arc<PatchListeners>, events: Arc<StateEvents>) -> Self {
        Self { projects, listeners, events }
    }

    /// Moves fixtures on the stage in one step; `None` takes a fixture off the stage. Returns the changed fixtures.
    pub fn place_fixtures(
        &self,
        project_id: i64,
        positions: &HashMap<i64, Option<Position>>,
    ) -> AppResult<Vec<PatchedFixture>> {
        self.projects.require(project_id)?;
        let mut targets = Vec::new();
        for id in positions.keys() {
            targets.push(self.projects.db.require::<PatchedFixture>(project_id, *id)?);
        }
        let mut changed = Vec::new();
        for mut fixture in targets {
            let position = positions[&fixture.id];
            if position == fixture.spec.position {
                continue;
            }
            fixture.spec.position = position;
            self.projects.db.save(&fixture)?;
            changed.push(fixture);
        }
        if !changed.is_empty() {
            self.listeners.patch_changed();
        }
        Ok(changed)
    }

    /// Sets how a fixture is drawn on the stage (spot, bar, strip, rotation, length).
    pub fn shape_fixture(&self, project_id: i64, fixture_id: i64, shape: StageShape) -> AppResult<PatchedFixture> {
        self.projects.require(project_id)?;
        let mut fixture = self.projects.db.require::<PatchedFixture>(project_id, fixture_id)?;
        if fixture.spec.stage_shape == shape {
            return Ok(fixture);
        }
        fixture.spec.stage_shape = shape;
        self.projects.db.save(&fixture)?;
        self.listeners.patch_changed();
        Ok(fixture)
    }

    pub fn stage_plan(&self, project_id: i64) -> AppResult<Option<StagePlan>> {
        self.projects.require(project_id)?;
        match self.projects.db.store().blob(&stage_plan_key(project_id))? {
            Some(blob) => Ok(Some(StagePlan::new(&blob.content_type, blob.data)?)),
            None => Ok(None),
        }
    }

    pub fn set_stage_plan(&self, project_id: i64, plan: &StagePlan) -> AppResult<()> {
        self.projects.require(project_id)?;
        let blob = Blob { content_type: plan.content_type().to_string(), data: plan.data().to_vec() };
        self.projects.db.store().put_blob(&stage_plan_key(project_id), Some(&blob))?;
        self.events.publish(StateTopic::Patch);
        Ok(())
    }

    pub fn remove_stage_plan(&self, project_id: i64) -> AppResult<()> {
        self.projects.require(project_id)?;
        self.projects.db.store().put_blob(&stage_plan_key(project_id), None)?;
        self.events.publish(StateTopic::Patch);
        Ok(())
    }
}
