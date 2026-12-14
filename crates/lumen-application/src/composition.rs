//! Compositions: steps that play looks. A composition can be part of any number of scenes; a change applies to all.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lumen_domain::composition::{
    generate, ActiveComposition, AllAttributes, Composition, CompositionSpec, CompositionStep, Fader,
    FixtureAttributes, GeneratorSettings, ModeAttributes, Pattern, PlayMode, PlayableFader, PlayableKey,
    SequenceMode, Target,
};
use lumen_domain::look::{Look, LookId, LookSpec, NamedLook};
use lumen_domain::movement::{Figure, Move};
use lumen_domain::output::ValueMap;
use lumen_domain::project::PatchedFixture;
use lumen_domain::scene::{parse_markers, Scene, SceneComposition, SceneLook, SceneMove};

use crate::events::{StateEvents, StateTopic};
use crate::library::FixtureLibrary;
use crate::output::OutputEngine;
use crate::project::Projects;
use crate::{AppError, AppResult};

/// What the patched fixtures of a project can do, from the fixture library.
pub fn patch_attributes(fixtures: &[PatchedFixture], library: &FixtureLibrary) -> ModeAttributes {
    let types: Vec<_> = fixtures
        .iter()
        .filter_map(|f| {
            let fixture_type = library.fixture_type(&f.spec.fixture_type_id)?;
            fixture_type.mode(&f.spec.mode_name).map(|m| (f.id, m.clone()))
        })
        .collect();
    ModeAttributes::new(types.iter().map(|(id, mode)| (*id, mode)))
}

/// Looks, compositions, moves and figures of a project, read once per resolution.
pub struct ProjectShow {
    pub looks: HashMap<LookId, Look>,
    pub compositions: HashMap<i64, Composition>,
    pub moves: HashMap<i64, Move>,
    pub figures: HashMap<i64, Figure>,
    pub scenes: Vec<Scene>,
}

impl ProjectShow {
    pub fn load(projects: &Projects, project_id: i64) -> AppResult<Self> {
        Ok(Self {
            looks: projects.looks(project_id)?.into_iter().map(|l| (l.id, l.look)).collect(),
            compositions: projects.compositions(project_id)?.into_iter().map(|c| (c.id, c)).collect(),
            moves: projects.moves(project_id)?.into_iter().map(|m| (m.id, m)).collect(),
            figures: projects.figures(project_id)?.into_iter().map(|f| (f.id, f)).collect(),
            scenes: projects.scenes(project_id)?,
        })
    }

    /// A move whose figure exists, with its name.
    pub fn movement(&self, move_id: i64) -> Option<(String, ActiveComposition)> {
        let movement = self.moves.get(&move_id)?;
        let figure = self.figures.get(&movement.spec.figure_id)?;
        Some((movement.spec.name.clone(), ActiveComposition::of_move(movement, figure)))
    }

    /// The light of a part: its looks, then its compositions, then its moves; missing ones are left out.
    pub fn light_of(
        &self,
        looks: &[SceneLook],
        uses: &[SceneComposition],
        moves: &[SceneMove],
    ) -> Vec<ActiveComposition> {
        let mut result = Vec::new();
        for use_ in looks {
            if let Some(look) = self.looks.get(&use_.look_id) {
                result.push(ActiveComposition::of_look(use_.look_id, look, use_.level));
            }
        }
        for use_ in uses {
            if let Some(composition) = self.compositions.get(&use_.composition_id) {
                result.push(
                    ActiveComposition::of(composition, &self.looks, use_.level, use_.speed_factor, use_.restart)
                        .with_fades(use_.fade_in, use_.fade_out),
                );
            }
        }
        for use_ in moves {
            if let Some((_, active)) = self.movement(use_.move_id) {
                result.push(active);
            }
        }
        result
    }

    /// Compositions of every scene, by scene id, in their order within the scene.
    pub fn scene_lights(&self) -> HashMap<i64, Vec<ActiveComposition>> {
        self.scenes.iter().map(|s| (s.id, self.light_of(&s.looks, &s.compositions, &s.moves))).collect()
    }

    /// The light of the parts after the light markers of every scene, by scene id: one list per marker in the
    /// order of the script. A marker without light chosen is dark.
    pub fn sections(&self) -> HashMap<i64, Vec<Vec<ActiveComposition>>> {
        let mut result = HashMap::new();
        for scene in &self.scenes {
            let markers = parse_markers(&scene.spec.script);
            if !markers.is_empty() {
                let parts = markers
                    .iter()
                    .map(|marker| {
                        let section = scene.section(&marker.name);
                        self.light_of(&section.looks, &section.compositions, &section.moves)
                    })
                    .collect();
                result.insert(scene.id, parts);
            }
        }
        result
    }

    /// The extra keys of every scene, by scene id. A key whose composition or move is gone is left out.
    pub fn keys(&self) -> HashMap<i64, Vec<PlayableKey>> {
        let mut result = HashMap::new();
        for scene in &self.scenes {
            let mut keys = Vec::new();
            for key in &scene.keys {
                if let Some(composition) = key.composition_id.and_then(|id| self.compositions.get(&id)) {
                    keys.push(PlayableKey {
                        slot: key.slot,
                        mode: key.mode,
                        fade: key.fade,
                        name: composition.spec.name.clone(),
                        composition: ActiveComposition::of_full(composition, &self.looks),
                    });
                }
                if let Some((name, active)) = key.move_id.and_then(|id| self.movement(id)) {
                    keys.push(PlayableKey { slot: key.slot, mode: key.mode, fade: key.fade, name, composition: active });
                }
            }
            result.insert(scene.id, keys);
        }
        result
    }

    /// Every move that can play (its figure exists), by move id.
    pub fn playable_moves(&self) -> HashMap<i64, ActiveComposition> {
        self.moves.keys().filter_map(|id| self.movement(*id).map(|(_, active)| (*id, active))).collect()
    }

    /// Faders ready to play; a fader whose composition no longer exists is left out.
    pub fn faders(&self, faders: &[Fader]) -> Vec<PlayableFader> {
        faders
            .iter()
            .filter_map(|fader| {
                let composition = self.compositions.get(&fader.composition_id)?;
                Some(PlayableFader {
                    slot: fader.slot,
                    name: fader.name.clone().unwrap_or_else(|| composition.spec.name.clone()),
                    composition: ActiveComposition::of_full(composition, &self.looks),
                })
            })
            .collect()
    }

    /// Every composition on its own, at full level and speed, by id.
    pub fn playable_compositions(&self) -> HashMap<i64, ActiveComposition> {
        self.compositions.iter().map(|(id, c)| (*id, ActiveComposition::of_full(c, &self.looks))).collect()
    }

    /// The scene as it shows once every composition has faded into its first step – e.g. to load it into the
    /// programmer.
    pub fn scene_at_start(&self, scene_id: i64) -> ValueMap {
        let Some(scene) = self.scenes.iter().find(|s| s.id == scene_id) else { return ValueMap::new() };
        let mut result = ValueMap::new();
        for composition in self.light_of(&scene.looks, &scene.compositions, &scene.moves) {
            let first_fade = match composition.pattern.as_ref() {
                Pattern::Steps(sequence) => sequence.steps.first().map_or(0.0, |s| s.fade_seconds),
                _ => 0.0,
            };
            composition.apply(&mut result, first_fade / composition.speed_factor, &AllAttributes);
        }
        result
    }
}

/// Compositions of a project.
pub struct CompositionService {
    projects: Projects,
    library: Arc<FixtureLibrary>,
    output: Arc<OutputEngine>,
    events: Arc<StateEvents>,
}

impl CompositionService {
    pub fn new(
        projects: Projects,
        library: Arc<FixtureLibrary>,
        output: Arc<OutputEngine>,
        events: Arc<StateEvents>,
    ) -> Self {
        Self { projects, library, output, events }
    }

    fn published(&self, composition: Composition) -> AppResult<Composition> {
        self.events.publish(StateTopic::Compositions);
        Ok(composition)
    }

    /// By name.
    pub fn compositions(&self, project_id: i64) -> AppResult<Vec<Composition>> {
        self.projects.require(project_id)?;
        self.projects.compositions(project_id)
    }

    pub fn composition(&self, project_id: i64, composition_id: i64) -> AppResult<Composition> {
        self.projects.require(project_id)?;
        self.projects.db().require(project_id, composition_id)
    }

    /// Steps may play shared looks; own looks come from recording a step or generating.
    pub fn create(&self, project_id: i64, spec: CompositionSpec, steps: Vec<CompositionStep>) -> AppResult<Composition> {
        self.projects.require(project_id)?;
        Composition::validate_steps(&spec, &steps)?;
        self.require_playable(project_id, None, &steps)?;
        let created = self.projects.db().create(Composition { id: 0, project_id, spec, steps })?;
        self.published(created)
    }

    /// Replaces properties and steps; own looks that no step plays any more are deleted.
    pub fn update(
        &self,
        project_id: i64,
        composition_id: i64,
        spec: CompositionSpec,
        steps: Vec<CompositionStep>,
    ) -> AppResult<Composition> {
        let before = self.composition(project_id, composition_id)?;
        Composition::validate_steps(&spec, &steps)?;
        self.require_playable(project_id, Some(composition_id), &steps)?;
        let updated = Composition { spec, steps, ..before.clone() };
        self.projects.db().save(&updated)?;
        self.drop_unused_own_looks(&before, &updated)?;
        self.published(updated)
    }

    /// A copy with copies of its own looks; it is in no scene.
    pub fn duplicate(&self, project_id: i64, composition_id: i64) -> AppResult<Composition> {
        let original = self.composition(project_id, composition_id)?;
        let mut spec = original.spec.clone();
        spec.name = format!("{} (copy)", original.spec.name);
        let mut copy = self.projects.db().create(Composition { id: 0, project_id, spec, steps: vec![] })?;
        // own looks are copied, shared looks stay shared
        let mut copied = HashMap::new();
        for look in self.projects.looks(project_id)? {
            if look.spec.owner == Some(composition_id) {
                let spec = LookSpec::new(&look.spec.name, Some(copy.id), Some(&look.spec.folder))?;
                let created = self.projects.db().create(NamedLook { id: 0, project_id, spec, look: look.look })?;
                copied.insert(look.id, created.id);
            }
        }
        copy.steps = original
            .steps
            .iter()
            .map(|step| CompositionStep { look_id: *copied.get(&step.look_id).unwrap_or(&step.look_id), ..step.clone() })
            .collect();
        self.projects.db().save(&copy)?;
        self.events.publish(StateTopic::Looks);
        self.published(copy)
    }

    /// Deletes a composition that is in no scene; otherwise a conflict names the scenes.
    pub fn delete(&self, project_id: i64, composition_id: i64) -> AppResult<()> {
        self.composition(project_id, composition_id)?;
        let users: Vec<String> = self
            .projects
            .scenes(project_id)?
            .iter()
            .filter(|s| s.contains(composition_id) || s.keys.iter().any(|k| k.plays(composition_id)))
            .map(|s| s.spec.number.to_string())
            .collect();
        if !users.is_empty() {
            return Err(AppError::conflict(format!(
                "The composition is used in scene {} – remove it from there first",
                users.join(", ")
            )));
        }
        for look in self.projects.looks(project_id)? {
            if look.spec.owner == Some(composition_id) {
                self.projects.delete_look(look.id)?;
            }
        }
        self.projects.db().delete::<Composition>(composition_id)?;
        self.events.publish(StateTopic::Looks);
        self.events.publish(StateTopic::Compositions);
        Ok(())
    }

    /// Records the programmer as a new own look and adds it as the last step. Active project only.
    pub fn record_step(&self, project_id: i64, composition_id: i64) -> AppResult<Composition> {
        self.projects.require_active(project_id)?;
        let mut composition = self.composition(project_id, composition_id)?;
        let spec = own_look_spec(&composition, composition.steps.len() + 1)?;
        let look = self.projects.db().create(NamedLook {
            id: 0,
            project_id,
            spec,
            look: self.output.programmer_look().without_positions(),
        })?;
        composition.steps.push(CompositionStep::of(look.id));
        self.projects.db().save(&composition)?;
        self.events.publish(StateTopic::Looks);
        self.published(composition)
    }

    /// Replaces the steps with steps generated from an effect, each with an own look. Default times, play mode
    /// and intensity mode come from the effect; the settings are kept for generating again.
    pub fn generate(&self, project_id: i64, composition_id: i64, settings: GeneratorSettings) -> AppResult<Composition> {
        let before = self.composition(project_id, composition_id)?;
        let target = self.target_fixtures(project_id, &settings.target)?;
        if target.is_empty() {
            return Err(AppError::invalid("the target has no fixtures"));
        }
        let fixtures = self.projects.fixtures(project_id)?;
        let attributes = patch_attributes(&fixtures, &self.library);
        let generated = generate(&settings.effect, &target, settings.per_head, &attributes);
        let mut steps = Vec::new();
        for step in &generated.steps {
            let spec = own_look_spec(&before, steps.len() + 1)?;
            let look = self.projects.db().create(NamedLook { id: 0, project_id, spec, look: Look::of(step.values.clone()) })?;
            steps.push(CompositionStep::new(look.id, step.fade_seconds, step.hold_seconds, false)?);
        }
        let old = &before.spec;
        let play_mode = if generated.play_mode == SequenceMode::PingPong {
            PlayMode::PingPong
        } else if old.play_mode == PlayMode::Once {
            PlayMode::Once
        } else {
            PlayMode::Loop
        };
        let spec = CompositionSpec::new(
            &old.name,
            generated.fade_seconds,
            generated.hold_seconds,
            play_mode,
            generated.intensity_mode,
            Some(settings),
            Some(&old.folder),
        )?;
        let updated = Composition { spec, steps, ..before.clone() };
        self.projects.db().save(&updated)?;
        self.drop_unused_own_looks(&before, &updated)?;
        self.events.publish(StateTopic::Looks);
        self.published(updated)
    }

    /// Own looks that no step plays any more are deleted.
    fn drop_unused_own_looks(&self, before: &Composition, after: &Composition) -> AppResult<()> {
        let used: HashSet<LookId> = after.look_ids().into_iter().collect();
        let mut dropped = false;
        for look_id in before.look_ids().into_iter().collect::<HashSet<_>>() {
            if used.contains(&look_id) {
                continue;
            }
            if let Some(look) = self.projects.db().find::<NamedLook>(look_id)?
                && look.spec.owner == Some(before.id)
            {
                self.projects.delete_look(look_id)?;
                dropped = true;
            }
        }
        if dropped {
            self.events.publish(StateTopic::Looks);
        }
        Ok(())
    }

    /// Steps may play shared looks of the project and the composition's own looks.
    fn require_playable(&self, project_id: i64, composition_id: Option<i64>, steps: &[CompositionStep]) -> AppResult<()> {
        let mut problems = Vec::new();
        for (i, step) in steps.iter().enumerate() {
            match self.projects.db().find::<NamedLook>(step.look_id)? {
                Some(look) if look.project_id == project_id => {
                    if look.spec.owner.is_some() && look.spec.owner != composition_id {
                        problems.push(format!(
                            "step {}: \"{}\" belongs to another composition – make it shared first",
                            i + 1,
                            look.spec.name
                        ));
                    }
                }
                _ => problems.push(format!("step {}: look {} does not exist in this project", i + 1, step.look_id)),
            }
        }
        if !problems.is_empty() {
            return Err(AppError::Invalid(problems));
        }
        Ok(())
    }

    fn target_fixtures(&self, project_id: i64, target: &Target) -> AppResult<Vec<i64>> {
        match target {
            Target::Group { group_id } => match self.projects.db().find::<lumen_domain::project::Group>(*group_id)? {
                Some(group) if group.project_id == project_id => Ok(group.spec.fixture_ids),
                _ => Err(AppError::invalid(format!("group {group_id} does not exist in this project"))),
            },
            Target::Fixtures { fixture_ids } => {
                let patched: HashSet<i64> = self.projects.fixtures(project_id)?.iter().map(|f| f.id).collect();
                let unknown: Vec<i64> = fixture_ids.iter().copied().filter(|id| !patched.contains(id)).collect();
                if !unknown.is_empty() {
                    return Err(AppError::invalid(format!("fixtures {unknown:?} do not exist in this project")));
                }
                Ok(fixture_ids.clone())
            }
        }
    }
}

fn own_look_spec(composition: &Composition, step_number: usize) -> AppResult<LookSpec> {
    Ok(LookSpec::new(
        &format!("{} – Step {step_number}", composition.spec.name),
        Some(composition.id),
        None,
    )?)
}

/// Attributes of the fixtures with a mode, as the render loop knows them.
pub fn attributes_of(modes: &HashMap<i64, lumen_domain::library::Mode>) -> ModeAttributes {
    ModeAttributes::new(modes.iter().map(|(id, mode)| (*id, mode)))
}

