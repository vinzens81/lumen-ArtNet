//! The scene list (cue list) of a project.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use lumen_domain::composition::{Composition, CompositionSpec, CompositionStep};
use lumen_domain::look::{Look, LookSpec, NamedLook};
use lumen_domain::movement::Move;
use lumen_domain::scene::{
    Scene, SceneComposition, SceneKey, SceneLook, SceneMove, SceneNumber, SceneSection, SceneSpec, SceneTiming,
    SectionTiming,
};

use crate::composition::ProjectShow;
use crate::events::{StateEvents, StateTopic};
use crate::look::{LookService, RecordOptions};
use crate::output::OutputEngine;
use crate::project::Projects;
use crate::store::Entity;
use crate::{AppError, AppResult};

/// What a new or changed scene is called and how it fades.
#[derive(Debug, Clone)]
pub struct SceneInput {
    /// `None` when creating: the next whole number after the last scene
    pub number: Option<SceneNumber>,
    pub name: String,
    pub cue_note: Option<String>,
    pub auto_follow: Option<Duration>,
    pub timing: SceneTiming,
    pub script: String,
}

/// Scenes of a project: sets of compositions plus the extra keys usable while a scene is on stage.
pub struct SceneService {
    projects: Projects,
    looks: Arc<LookService>,
    output: Arc<OutputEngine>,
    events: Arc<StateEvents>,
}

impl SceneService {
    pub fn new(projects: Projects, looks: Arc<LookService>, output: Arc<OutputEngine>, events: Arc<StateEvents>) -> Self {
        Self { projects, looks, output, events }
    }

    fn published(&self, scene: Scene) -> AppResult<Scene> {
        self.events.publish(StateTopic::Scenes);
        Ok(scene)
    }

    /// Scenes ordered by number.
    pub fn scenes(&self, project_id: i64) -> AppResult<Vec<Scene>> {
        self.projects.require(project_id)?;
        self.projects.scenes(project_id)
    }

    pub fn scene(&self, project_id: i64, scene_id: i64) -> AppResult<Scene> {
        self.projects.require(project_id)?;
        self.projects.db().require(project_id, scene_id)
    }

    /// Creates a scene. It takes over the keys of the scene before it in the cue list. With `record_from_programmer`
    /// the programmer becomes a look and a composition with one step, the scene's first composition (active
    /// project only).
    pub fn create(&self, project_id: i64, input: SceneInput, record_from_programmer: bool) -> AppResult<Scene> {
        if record_from_programmer {
            self.projects.require_active(project_id)?;
        } else {
            self.projects.require(project_id)?;
        }
        let existing = self.projects.scenes(project_id)?;
        let number = input
            .number
            .unwrap_or_else(|| existing.last().map_or(SceneNumber::of(1), |s| s.spec.number.next_whole()));
        require_free_number(&existing, number, None)?;
        let spec = SceneSpec::new(
            number,
            &input.name,
            input.cue_note.as_deref(),
            input.auto_follow,
            input.timing,
            &input.script,
        )?;
        let keys = existing.iter().filter(|s| s.spec.number < number).last().map(|s| s.keys.clone()).unwrap_or_default();
        let mut scene = Scene::bare(0, project_id, spec);
        scene.keys = keys;
        if record_from_programmer {
            scene.compositions = vec![SceneComposition::of(self.recorded_composition(project_id, &scene.spec.name)?)];
        }
        let created = self.projects.db().create(scene)?;
        self.published(created)
    }

    /// The quick way: the programmer as a composition with one step that plays its own look.
    fn recorded_composition(&self, project_id: i64, name: &str) -> AppResult<i64> {
        let db = self.projects.db();
        let mut composition =
            db.create(Composition { id: 0, project_id, spec: CompositionSpec::of(name)?, steps: vec![] })?;
        let look = db.create(NamedLook {
            id: 0,
            project_id,
            spec: LookSpec::new(name, Some(composition.id), None)?,
            look: self.output.programmer_look().without_positions(),
        })?;
        composition.steps = vec![CompositionStep::of(look.id)];
        db.save(&composition)?;
        self.events.publish(StateTopic::Looks);
        self.events.publish(StateTopic::Compositions);
        Ok(composition.id)
    }

    pub fn update(&self, project_id: i64, scene_id: i64, number: SceneNumber, input: SceneInput) -> AppResult<Scene> {
        let mut scene = self.scene(project_id, scene_id)?;
        require_free_number(&self.projects.scenes(project_id)?, number, Some(scene_id))?;
        scene.spec = SceneSpec::new(
            number,
            &input.name,
            input.cue_note.as_deref(),
            input.auto_follow,
            input.timing,
            &input.script,
        )?;
        self.projects.db().save(&scene)?;
        self.published(scene)
    }

    /// Copies a scene: the copy uses the same compositions (so they continue seamlessly) and the same keys.
    pub fn duplicate(&self, project_id: i64, scene_id: i64, number: Option<SceneNumber>) -> AppResult<Scene> {
        let original = self.scene(project_id, scene_id)?;
        let existing = self.projects.scenes(project_id)?;
        let number = number.unwrap_or_else(|| existing.last().map_or(SceneNumber::of(1), |s| s.spec.number.next_whole()));
        require_free_number(&existing, number, None)?;
        let mut copy = original.clone();
        copy.spec.number = number;
        copy.spec.name = format!("{} (copy)", original.spec.name);
        let created = self.projects.db().create(copy)?;
        self.published(created)
    }

    /// The compositions at the start of the scene in their order, with level, speed and restart per use.
    pub fn set_compositions(&self, project_id: i64, scene_id: i64, compositions: Vec<SceneComposition>) -> AppResult<Scene> {
        let scene = self.scene(project_id, scene_id)?;
        self.require_all::<Composition>(project_id, compositions.iter().map(|c| c.composition_id), "composition")?;
        let updated = scene.with_start(compositions, scene.looks.clone(), scene.moves.clone())?;
        self.projects.db().save(&updated)?;
        self.published(updated)
    }

    /// The light of a part of the scene: after the light marker of the script, or the start of the scene for an
    /// empty marker (whose fade times are those of the scene).
    pub fn set_section(
        &self,
        project_id: i64,
        scene_id: i64,
        marker: &str,
        compositions: Vec<SceneComposition>,
        looks: Vec<SceneLook>,
        moves: Vec<SceneMove>,
        timing: SectionTiming,
    ) -> AppResult<Scene> {
        let scene = self.scene(project_id, scene_id)?;
        let name = marker.trim();
        self.require_all::<Composition>(project_id, compositions.iter().map(|c| c.composition_id), "composition")?;
        self.require_all::<NamedLook>(project_id, looks.iter().map(|l| l.look_id), "look")?;
        self.require_all::<Move>(project_id, moves.iter().map(|m| m.move_id), "move")?;
        let updated = if name.is_empty() {
            scene.with_start(compositions, looks, moves)?
        } else {
            scene.with_section(SceneSection::new(name, compositions, looks, moves, timing)?)
        };
        self.projects.db().save(&updated)?;
        self.published(updated)
    }

    /// The extra keys of the scene; each plays a composition or a move of the project.
    pub fn set_keys(&self, project_id: i64, scene_id: i64, keys: Vec<SceneKey>) -> AppResult<Scene> {
        let scene = self.scene(project_id, scene_id)?;
        self.require_all::<Composition>(project_id, keys.iter().filter_map(|k| k.composition_id), "composition")?;
        self.require_all::<Move>(project_id, keys.iter().filter_map(|k| k.move_id), "move")?;
        let updated = Scene::new(
            scene.id,
            project_id,
            scene.spec.clone(),
            scene.compositions.clone(),
            keys,
            scene.looks.clone(),
            scene.moves.clone(),
            scene.sections.clone(),
        )?;
        self.projects.db().save(&updated)?;
        self.published(updated)
    }

    /// The quick way to change a simple scene: takes the programmer into the look of its first composition if that
    /// has one step. A scene without compositions gets a new one. Active project only.
    pub fn record(&self, project_id: i64, scene_id: i64, options: &RecordOptions) -> AppResult<Scene> {
        self.projects.require_active(project_id)?;
        let mut scene = self.scene(project_id, scene_id)?;
        let Some(first) = scene.compositions.first() else {
            if options.merge {
                return Err(AppError::conflict("The scene has nothing to merge into yet – record it first"));
            }
            let created = self.recorded_composition(project_id, &scene.spec.name)?;
            scene.compositions = vec![SceneComposition::of(created)];
            self.projects.db().save(&scene)?;
            return self.published(scene);
        };
        let composition: Composition = self
            .projects
            .db()
            .find(first.composition_id)?
            .ok_or_else(|| AppError::not_found(format!("Composition {} does not exist", first.composition_id)))?;
        if composition.steps.len() != 1 {
            return Err(AppError::conflict(format!(
                "\"{}\" has {} steps – record its looks in the composition",
                composition.spec.name,
                composition.steps.len()
            )));
        }
        self.looks.record(project_id, composition.steps[0].look_id, options)?;
        Ok(scene)
    }

    /// Replaces the programmer with the scene as it shows right after GO (every composition at its start).
    pub fn load_into_programmer(&self, project_id: i64, scene_id: i64) -> AppResult<()> {
        self.projects.require_active(project_id)?;
        self.scene(project_id, scene_id)?;
        let show = ProjectShow::load(&self.projects, project_id)?;
        self.output.load_look(&Look::of(show.scene_at_start(scene_id)))
    }

    /// Deletes the scene; its compositions stay.
    pub fn delete(&self, project_id: i64, scene_id: i64) -> AppResult<()> {
        self.scene(project_id, scene_id)?;
        self.projects.db().delete::<Scene>(scene_id)?;
        self.events.publish(StateTopic::Scenes);
        Ok(())
    }

    fn require_all<T: Entity>(&self, project_id: i64, ids: impl Iterator<Item = i64>, what: &str) -> AppResult<()> {
        let mut problems = Vec::new();
        for id in ids.collect::<BTreeSet<_>>() {
            match self.projects.db().find::<T>(id)? {
                Some(entity) if entity.owner() == project_id => {}
                _ => problems.push(format!("{what} {id} does not exist in this project")),
            }
        }
        if !problems.is_empty() {
            return Err(AppError::Invalid(problems));
        }
        Ok(())
    }
}

fn require_free_number(existing: &[Scene], number: SceneNumber, own_id: Option<i64>) -> AppResult<()> {
    if let Some(scene) = existing.iter().find(|s| s.spec.number == number && Some(s.id) != own_id) {
        return Err(AppError::conflict(format!("Scene {number} already exists (\"{}\")", scene.spec.name)));
    }
    Ok(())
}
