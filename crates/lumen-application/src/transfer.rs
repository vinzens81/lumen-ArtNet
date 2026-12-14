//! Exports a project with everything in it, e.g. as a backup or to take a show to another computer, and imports it
//! again as a new project.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use lumen_domain::composition::{Composition, CompositionStep, Fader, Target};
use lumen_domain::library::AttributeGroup;
use lumen_domain::look::{Look, NamedLook};
use lumen_domain::movement::{Figure, Move, MoveFixture};
use lumen_domain::output::{PresetRefs, ValueMap};
use lumen_domain::party::{PartyCell, PartyMatrix, PartyPage};
use lumen_domain::preset::Preset;
use lumen_domain::project::{Group, PatchedFixture, Project, ProjectSpec, StagePlan, Universe};
use lumen_domain::scene::{Scene, SceneComposition, SceneKey, SceneLook, SceneMove, SceneSection};
use lumen_domain::time::Clock;

use crate::events::PatchListeners;
use crate::project::{delete_project_content, project_not_found, stage_plan_key, Projects};
use crate::store::{Blob, Kind};
use crate::{AppError, AppResult};

/// Everything that belongs to a project, connected by the ids in this export: fixtures refer to universes, groups
/// and looks to fixtures, looks to presets and their composition, compositions to looks (and generator targets to
/// groups and fixtures), moves to figures and fixtures, scenes, faders and the fields of the party matrix to
/// compositions and moves (fields also to scenes).
#[derive(Debug, Clone)]
pub struct ProjectExport {
    pub project: ProjectSpec,
    pub universes: Vec<Universe>,
    pub fixtures: Vec<PatchedFixture>,
    pub groups: Vec<Group>,
    pub looks: Vec<NamedLook>,
    pub compositions: Vec<Composition>,
    pub scenes: Vec<Scene>,
    pub stage_plan: Option<StagePlan>,
    pub party_matrix: PartyMatrix,
    pub presets: Vec<Preset>,
    pub faders: Vec<Fader>,
    pub figures: Vec<Figure>,
    pub moves: Vec<Move>,
}

pub struct TransferService {
    projects: Projects,
    clock: Arc<dyn Clock>,
    listeners: Arc<PatchListeners>,
}

/// Ids of the export → ids in the new project.
#[derive(Default)]
struct Ids {
    universes: HashMap<i64, i64>,
    fixtures: HashMap<i64, i64>,
    groups: HashMap<i64, i64>,
    presets: HashMap<i64, i64>,
    figures: HashMap<i64, i64>,
    moves: HashMap<i64, i64>,
    compositions: HashMap<i64, i64>,
    looks: HashMap<i64, i64>,
    scenes: HashMap<i64, i64>,
}

impl Ids {
    fn values(&self, values: &ValueMap) -> ValueMap {
        values.iter().filter_map(|(id, v)| self.fixtures.get(id).map(|new| (*new, v.clone()))).collect()
    }

    fn look(&self, look: &Look) -> Look {
        let mut refs: BTreeMap<i64, BTreeMap<AttributeGroup, i64>> = BTreeMap::new();
        for (fixture_id, by_group) in look.presets.refs() {
            let Some(fixture) = self.fixtures.get(fixture_id) else { continue };
            let mapped: BTreeMap<AttributeGroup, i64> = by_group
                .iter()
                .filter_map(|(group, preset)| self.presets.get(preset).map(|new| (*group, *new)))
                .collect();
            refs.insert(*fixture, mapped);
        }
        Look::new(self.values(&look.values), PresetRefs::new(refs))
    }

    fn target(&self, target: &Target) -> Target {
        match target {
            Target::Group { group_id } => Target::Group { group_id: *self.groups.get(group_id).unwrap_or(&-1) },
            Target::Fixtures { fixture_ids } => Target::Fixtures {
                fixture_ids: fixture_ids.iter().filter_map(|id| self.fixtures.get(id).copied()).collect(),
            },
        }
    }

    fn uses(&self, uses: &[SceneComposition]) -> Vec<SceneComposition> {
        uses.iter()
            .filter_map(|u| self.compositions.get(&u.composition_id).map(|id| SceneComposition { composition_id: *id, ..u.clone() }))
            .collect()
    }

    fn scene_looks(&self, uses: &[SceneLook]) -> Vec<SceneLook> {
        uses.iter().filter_map(|u| self.looks.get(&u.look_id).map(|id| SceneLook { look_id: *id, level: u.level })).collect()
    }

    fn scene_moves(&self, uses: &[SceneMove]) -> Vec<SceneMove> {
        uses.iter().filter_map(|u| self.moves.get(&u.move_id).map(|id| SceneMove { move_id: *id })).collect()
    }

    /// The key with the new ids; none if what it plays is not in the export.
    fn key(&self, key: &SceneKey) -> Option<SceneKey> {
        let composition_id = key.composition_id.and_then(|id| self.compositions.get(&id).copied());
        let move_id = key.move_id.and_then(|id| self.moves.get(&id).copied());
        if composition_id.is_none() && move_id.is_none() {
            return None;
        }
        Some(SceneKey { composition_id, move_id, ..key.clone() })
    }

    /// A field whose scene, composition or move is not in the export shows only its text, and so does a gradient
    /// none of whose fixtures is in it.
    fn party_cell(&self, cell: &PartyCell) -> PartyCell {
        let fader = cell.fader.as_ref().and_then(|gradient| {
            let mapped: Vec<i64> = gradient.fixture_ids.iter().filter_map(|id| self.fixtures.get(id).copied()).collect();
            if mapped.is_empty() {
                None
            } else {
                let mut copy = gradient.clone();
                copy.fixture_ids = mapped;
                Some(copy)
            }
        });
        PartyCell {
            scene_id: cell.scene_id.and_then(|id| self.scenes.get(&id).copied()),
            composition_id: cell.composition_id.and_then(|id| self.compositions.get(&id).copied()),
            move_id: cell.move_id.and_then(|id| self.moves.get(&id).copied()),
            fader,
            ..cell.clone()
        }
    }
}

impl TransferService {
    pub fn new(projects: Projects, clock: Arc<dyn Clock>, listeners: Arc<PatchListeners>) -> Self {
        Self { projects, clock, listeners }
    }

    pub fn export(&self, project_id: i64) -> AppResult<ProjectExport> {
        let project = self.projects.db().find::<Project>(project_id)?.ok_or_else(|| project_not_found(project_id))?;
        let stage_plan = match self.projects.db().store().blob(&stage_plan_key(project_id))? {
            Some(blob) => Some(StagePlan::new(&blob.content_type, blob.data)?),
            None => None,
        };
        let mut faders: Vec<Fader> = self.projects.db().doc(Kind::Faders, project_id)?.unwrap_or_default();
        faders.sort_by_key(|f| f.slot);
        Ok(ProjectExport {
            project: project.spec,
            universes: self.projects.universes(project_id)?,
            fixtures: self.projects.fixtures(project_id)?,
            groups: self.projects.groups(project_id)?,
            looks: self.projects.looks(project_id)?,
            compositions: self.projects.compositions(project_id)?,
            scenes: self.projects.scenes(project_id)?,
            stage_plan,
            party_matrix: self.projects.db().doc(Kind::PartyMatrix, project_id)?.unwrap_or_default(),
            presets: self.projects.presets(project_id)?,
            faders,
            figures: self.projects.figures(project_id)?,
            moves: self.projects.moves(project_id)?,
        })
    }

    /// Creates a new project from an export; ids in the export are only used to connect its parts.
    pub fn import(&self, export: ProjectExport) -> AppResult<Project> {
        validate_references(&export)?;
        let now = self.clock.now();
        let spec = self.with_unique_name(export.project.clone())?;
        let created =
            self.projects.db().create(Project { id: 0, spec, active: false, created_at: now, updated_at: now })?;
        if let Err(e) = self.copy_contents(created.id, &export) {
            // no half-imported project
            let _ = delete_project_content(&self.projects, created.id);
            let _ = self.projects.db().delete::<Project>(created.id);
            return Err(e);
        }
        if self.projects.active()?.is_none() {
            let mut project = created.clone();
            project.active = true;
            self.projects.db().save(&project)?;
        }
        self.listeners.patch_changed();
        self.projects.require(created.id)
    }

    fn copy_contents(&self, project_id: i64, export: &ProjectExport) -> AppResult<()> {
        let db = self.projects.db();
        let mut ids = Ids::default();
        for universe in &export.universes {
            let created = db.create(Universe { id: 0, project_id, spec: universe.spec.clone() })?;
            ids.universes.insert(universe.id, created.id);
        }
        for fixture in &export.fixtures {
            let mut spec = fixture.spec.clone();
            spec.universe_id = ids.universes[&spec.universe_id];
            ids.fixtures.insert(fixture.id, db.create(PatchedFixture { id: 0, project_id, spec })?.id);
        }
        for group in &export.groups {
            let mut spec = group.spec.clone();
            spec.fixture_ids = spec.fixture_ids.iter().map(|id| ids.fixtures[id]).collect();
            ids.groups.insert(group.id, db.create(Group { id: 0, project_id, spec })?.id);
        }
        for preset in &export.presets {
            let created = db.create(Preset::new(0, project_id, preset.spec.clone(), ids.values(&preset.values))?)?;
            ids.presets.insert(preset.id, created.id);
        }
        for figure in &export.figures {
            ids.figures.insert(figure.id, db.create(Figure { id: 0, project_id, spec: figure.spec.clone() })?.id);
        }
        for movement in &export.moves {
            let mut spec = movement.spec.clone();
            spec.figure_id = ids.figures[&spec.figure_id];
            spec.fixtures = spec
                .fixtures
                .iter()
                .filter_map(|f| ids.fixtures.get(&f.fixture_id).map(|id| MoveFixture { fixture_id: *id, ..f.clone() }))
                .collect();
            ids.moves.insert(movement.id, db.create(Move { id: 0, project_id, spec })?.id);
        }
        if let Some(plan) = &export.stage_plan {
            let blob = Blob { content_type: plan.content_type().to_string(), data: plan.data().to_vec() };
            db.store().put_blob(&stage_plan_key(project_id), Some(&blob))?;
        }
        // compositions first without steps, then their looks (own looks stay with their composition), then the steps
        for composition in &export.compositions {
            let mut spec = composition.spec.clone();
            if let Some(generator) = &mut spec.generator {
                generator.target = ids.target(&generator.target);
            }
            let created = db.create(Composition { id: 0, project_id, spec, steps: vec![] })?;
            ids.compositions.insert(composition.id, created.id);
        }
        for look in &export.looks {
            if look.look.has_positions() {
                log::warn!(
                    "Import of \"{}\": pan and tilt of look \"{}\" left out – positions are moves now",
                    export.project.name,
                    look.spec.name
                );
            }
            let mut spec = look.spec.clone();
            spec.owner = spec.owner.and_then(|owner| ids.compositions.get(&owner).copied());
            let content = ids.look(&look.look).without_positions();
            ids.looks.insert(look.id, db.create(NamedLook { id: 0, project_id, spec, look: content })?.id);
        }
        for composition in &export.compositions {
            let mut stored: Composition = db.require(project_id, ids.compositions[&composition.id])?;
            stored.steps = composition
                .steps
                .iter()
                .filter_map(|s| ids.looks.get(&s.look_id).map(|id| CompositionStep { look_id: *id, ..s.clone() }))
                .collect();
            db.save(&stored)?;
        }
        for scene in &export.scenes {
            let created = db.create(Scene::bare(0, project_id, scene.spec.clone()))?;
            ids.scenes.insert(scene.id, created.id);
        }
        for scene in &export.scenes {
            let mut stored: Scene = db.require(project_id, ids.scenes[&scene.id])?;
            stored.compositions = ids.uses(&scene.compositions);
            stored.keys = scene.keys.iter().filter_map(|k| ids.key(k)).collect();
            stored.looks = ids.scene_looks(&scene.looks);
            stored.moves = ids.scene_moves(&scene.moves);
            stored.sections = scene
                .sections
                .iter()
                .map(|s| SceneSection {
                    marker: s.marker.clone(),
                    compositions: ids.uses(&s.compositions),
                    looks: ids.scene_looks(&s.looks),
                    moves: ids.scene_moves(&s.moves),
                    timing: s.timing,
                })
                .filter(|s| !s.is_empty())
                .collect();
            db.save(&stored)?;
        }
        let faders: Vec<Fader> = export
            .faders
            .iter()
            .filter_map(|f| ids.compositions.get(&f.composition_id).map(|id| Fader { composition_id: *id, ..f.clone() }))
            .collect();
        if !faders.is_empty() {
            db.put_doc(Kind::Faders, project_id, &faders)?;
        }
        let matrix = PartyMatrix::new(
            export
                .party_matrix
                .pages
                .iter()
                .map(|page| PartyPage { cells: page.cells.iter().map(|c| ids.party_cell(c)).collect(), ..page.clone() })
                .collect(),
        )?;
        db.put_doc(Kind::PartyMatrix, project_id, &matrix)?;
        Ok(())
    }

    /// Appends "(imported)", "(imported 2)", … if a project with the same name exists.
    fn with_unique_name(&self, mut spec: ProjectSpec) -> AppResult<ProjectSpec> {
        let names: HashSet<String> = self.projects.all()?.iter().map(|p| p.spec.name.to_lowercase()).collect();
        let base = spec.name.clone();
        let mut i = 1;
        while names.contains(&spec.name.to_lowercase()) {
            spec.name = if i == 1 { format!("{base} (imported)") } else { format!("{base} (imported {i})") };
            i += 1;
        }
        Ok(spec)
    }
}

fn validate_references(export: &ProjectExport) -> AppResult<()> {
    let mut errors = Vec::new();
    let mut universe_ids = HashSet::new();
    for u in &export.universes {
        if !universe_ids.insert(u.id) {
            errors.push(format!("Universe id {} is used twice", u.id));
        }
    }
    let mut fixture_ids = HashSet::new();
    for fixture in &export.fixtures {
        if !fixture_ids.insert(fixture.id) {
            errors.push(format!("Fixture id {} is used twice", fixture.id));
        }
        if !universe_ids.contains(&fixture.spec.universe_id) {
            errors.push(format!("Fixture '{}' refers to unknown universe {}", fixture.spec.name, fixture.spec.universe_id));
        }
    }
    for group in &export.groups {
        for id in group.spec.fixture_ids.iter().filter(|id| !fixture_ids.contains(id)) {
            errors.push(format!("Group '{}' refers to unknown fixture {id}", group.spec.name));
        }
    }
    let group_ids: HashSet<i64> = export.groups.iter().map(|g| g.id).collect();
    let mut preset_ids = HashSet::new();
    for preset in &export.presets {
        if !preset_ids.insert(preset.id) {
            errors.push(format!("Preset id {} is used twice", preset.id));
        }
        for id in preset.values.keys().filter(|id| !fixture_ids.contains(id)) {
            errors.push(format!("Preset '{}' refers to unknown fixture {id}", preset.spec.name));
        }
    }
    let mut composition_ids = HashSet::new();
    for c in &export.compositions {
        if !composition_ids.insert(c.id) {
            errors.push(format!("Composition id {} is used twice", c.id));
        }
    }
    let mut look_ids = HashSet::new();
    for look in &export.looks {
        let name = format!("Look '{}'", look.spec.name);
        if !look_ids.insert(look.id) {
            errors.push(format!("Look id {} is used twice", look.id));
        }
        if let Some(owner) = look.spec.owner.filter(|id| !composition_ids.contains(id)) {
            errors.push(format!("{name} belongs to unknown composition {owner}"));
        }
        validate_look(&name, &look.look, &fixture_ids, &preset_ids, &mut errors);
    }
    for composition in &export.compositions {
        let name = format!("Composition '{}'", composition.spec.name);
        let mut unknown: Vec<i64> = composition.look_ids().into_iter().filter(|id| !look_ids.contains(id)).collect();
        unknown.dedup();
        for id in unknown {
            errors.push(format!("{name} plays unknown look {id}"));
        }
        if let Some(settings) = &composition.spec.generator {
            validate_target(&name, &settings.target, &group_ids, &fixture_ids, &mut errors);
        }
    }
    let mut figure_ids = HashSet::new();
    for f in &export.figures {
        if !figure_ids.insert(f.id) {
            errors.push(format!("Figure id {} is used twice", f.id));
        }
    }
    let mut move_ids = HashSet::new();
    for movement in &export.moves {
        let name = format!("Move '{}'", movement.spec.name);
        if !move_ids.insert(movement.id) {
            errors.push(format!("Move id {} is used twice", movement.id));
        }
        if !figure_ids.contains(&movement.spec.figure_id) {
            errors.push(format!("{name} refers to unknown figure {}", movement.spec.figure_id));
        }
        for id in movement.spec.fixture_ids().into_iter().filter(|id| !fixture_ids.contains(id)) {
            errors.push(format!("{name} refers to unknown fixture {id}"));
        }
    }
    let mut numbers = HashSet::new();
    for scene in &export.scenes {
        let number = scene.spec.number;
        if !numbers.insert(number) {
            errors.push(format!("Scene number {number} is used twice"));
        }
        for use_ in scene.compositions.iter().filter(|u| !composition_ids.contains(&u.composition_id)) {
            errors.push(format!("Scene {number} plays unknown composition {}", use_.composition_id));
        }
        for key in &scene.keys {
            if let Some(id) = key.composition_id.filter(|id| !composition_ids.contains(id)) {
                errors.push(format!("Key {} of scene {number} plays unknown composition {id}", key.slot));
            }
            if let Some(id) = key.move_id.filter(|id| !move_ids.contains(id)) {
                errors.push(format!("Key {} of scene {number} plays unknown move {id}", key.slot));
            }
        }
        for use_ in scene.moves.iter().filter(|u| !move_ids.contains(&u.move_id)) {
            errors.push(format!("Scene {number} plays unknown move {}", use_.move_id));
        }
        for use_ in scene.looks.iter().filter(|u| !look_ids.contains(&u.look_id)) {
            errors.push(format!("Scene {number} plays unknown look {}", use_.look_id));
        }
        for section in &scene.sections {
            let at = format!("Scene {number} at marker \"{}\"", section.marker);
            for use_ in section.compositions.iter().filter(|u| !composition_ids.contains(&u.composition_id)) {
                errors.push(format!("{at} plays unknown composition {}", use_.composition_id));
            }
            for use_ in section.looks.iter().filter(|u| !look_ids.contains(&u.look_id)) {
                errors.push(format!("{at} plays unknown look {}", use_.look_id));
            }
            for use_ in section.moves.iter().filter(|u| !move_ids.contains(&u.move_id)) {
                errors.push(format!("{at} plays unknown move {}", use_.move_id));
            }
        }
    }
    let mut slots = HashSet::new();
    for fader in &export.faders {
        if !slots.insert(fader.slot) {
            errors.push(format!("Fader {} is used twice", fader.slot));
        }
        if !composition_ids.contains(&fader.composition_id) {
            errors.push(format!("Fader {} plays unknown composition {}", fader.slot, fader.composition_id));
        }
    }
    if !errors.is_empty() {
        return Err(AppError::Invalid(errors));
    }
    Ok(())
}

fn validate_look(name: &str, look: &Look, fixture_ids: &HashSet<i64>, preset_ids: &HashSet<i64>, errors: &mut Vec<String>) {
    for id in look.values.keys().filter(|id| !fixture_ids.contains(id)) {
        errors.push(format!("{name} refers to unknown fixture {id}"));
    }
    for by_group in look.presets.refs().values() {
        for id in by_group.values().filter(|id| !preset_ids.contains(id)) {
            errors.push(format!("{name} refers to unknown preset {id}"));
        }
    }
}

fn validate_target(
    name: &str,
    target: &Target,
    group_ids: &HashSet<i64>,
    fixture_ids: &HashSet<i64>,
    errors: &mut Vec<String>,
) {
    match target {
        Target::Group { group_id } => {
            if !group_ids.contains(group_id) {
                errors.push(format!("{name} refers to unknown group {group_id}"));
            }
        }
        Target::Fixtures { fixture_ids: ids } => {
            for id in ids.iter().filter(|id| !fixture_ids.contains(id)) {
                errors.push(format!("{name} refers to unknown fixture {id}"));
            }
        }
    }
}
