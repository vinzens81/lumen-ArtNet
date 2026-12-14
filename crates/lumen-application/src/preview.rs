//! Runs compositions for the editor. The on-screen preview runs on its own clock and never reaches the stage; the
//! stage preview (one composition, one move, a scene or one part of it, or a fade into one of them) is an output
//! layer between playback and programmer and stops when show mode starts.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock, Weak};

use lumen_domain::composition::{ActiveComposition, Composition, FixtureAttributes, IntensityMode, ModeAttributes};
use lumen_domain::library::{Attribute, Mode};
use lumen_domain::movement::Move;
use lumen_domain::output::{FixtureValues, LayerOutput, OperatingMode, ValueMap};
use lumen_domain::playback::{FadeStatus, ModeBehaviors, Playback};
use lumen_domain::project::FixtureId;
use lumen_domain::scene::{parse_markers, Scene};
use lumen_domain::time::{Clock, Instant};

use crate::composition::{attributes_of, ProjectShow};
use crate::events::{StateEvents, StateTopic};
use crate::output::OutputLayerSource;
use crate::party::ModeSource;
use crate::project::Projects;
use crate::{AppError, AppResult};

pub const PREVIEW_PRIORITY: i32 = 75;

/// What runs on stage for the editor, since `started_at`.
enum OnStage {
    Composition { composition_id: i64, composition: ActiveComposition, started_at: Instant },
    Move { move_id: i64, movement: ActiveComposition, started_at: Instant },
    /// `marker`: the light marker of the part shown, none for the start of the scene
    Scene { project_id: i64, scene_id: i64, marker: Option<String>, compositions: Vec<ActiveComposition>, started_at: Instant },
    /// A fade from the light that was on stage into a scene (or a part after a marker), which stays on stage.
    Fade { project_id: i64, scene_id: i64, marker: Option<String>, playback: Box<Playback>, started_at: Instant },
}

impl OnStage {
    fn started_at(&self) -> Instant {
        match self {
            OnStage::Composition { started_at, .. }
            | OnStage::Move { started_at, .. }
            | OnStage::Scene { started_at, .. }
            | OnStage::Fade { started_at, .. } => *started_at,
        }
    }
}

/// The stage preview as clients see it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StagePreviewStatus {
    pub composition_id: Option<i64>,
    pub move_id: Option<i64>,
    pub scene_id: Option<i64>,
    pub marker: Option<String>,
    pub fade: Option<FadeStatus>,
}

pub struct PreviewService {
    projects: Projects,
    mode: ModeSource,
    clock: Arc<dyn Clock>,
    events: Arc<StateEvents>,
    origin: Instant,
    /// resolved compositions by id, dropped whenever compositions or the patch change
    resolved: Mutex<HashMap<i64, ActiveComposition>>,
    modes: RwLock<Arc<HashMap<FixtureId, Mode>>>,
    on_stage: Mutex<Option<OnStage>>,
}

impl PreviewService {
    pub fn new(projects: Projects, mode: ModeSource, clock: Arc<dyn Clock>, events: Arc<StateEvents>) -> Arc<Self> {
        let origin = clock.now();
        let service = Arc::new(Self {
            projects,
            mode,
            clock,
            events: events.clone(),
            origin,
            resolved: Mutex::new(HashMap::new()),
            modes: RwLock::new(Arc::new(HashMap::new())),
            on_stage: Mutex::new(None),
        });
        let weak: Weak<Self> = Arc::downgrade(&service);
        events.subscribe(move |topic| {
            if let Some(service) = weak.upgrade() {
                service.changed(topic);
            }
        });
        service
    }

    fn on_stage(&self) -> std::sync::MutexGuard<'_, Option<OnStage>> {
        self.on_stage.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn modes(&self) -> Arc<HashMap<FixtureId, Mode>> {
        self.modes.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn changed(&self, topic: StateTopic) {
        match topic {
            StateTopic::Compositions | StateTopic::Looks | StateTopic::Patch | StateTopic::Scenes | StateTopic::Moves => {
                self.resolved.lock().unwrap_or_else(|e| e.into_inner()).clear();
                self.refresh_stage();
            }
            StateTopic::Mode => {
                if (self.mode)() != OperatingMode::Setup {
                    self.stop_on_stage();
                }
            }
            StateTopic::Projects => self.resolved.lock().unwrap_or_else(|e| e.into_inner()).clear(),
            _ => {}
        }
    }

    fn resolve(&self, composition: &Composition) -> AppResult<ActiveComposition> {
        let looks = self.projects.looks(composition.project_id)?.into_iter().map(|l| (l.id, l.look)).collect();
        Ok(ActiveComposition::of_full(composition, &looks))
    }

    fn resolve_move(&self, movement: &Move) -> AppResult<Option<ActiveComposition>> {
        Ok(self
            .projects
            .db()
            .find::<lumen_domain::movement::Figure>(movement.spec.figure_id)?
            .map(|figure| ActiveComposition::of_move(movement, &figure)))
    }

    /// Values of the composition now, per target fixture, as they would show over an empty stage (relative
    /// compositions such as flicker over full intensity). Only attributes the fixtures have.
    pub fn preview_values(&self, composition_id: i64) -> AppResult<ValueMap> {
        let cached = self.resolved.lock().unwrap_or_else(|e| e.into_inner()).get(&composition_id).cloned();
        let composition = match cached {
            Some(c) => c,
            None => {
                let stored: Composition = self
                    .projects
                    .db()
                    .find(composition_id)?
                    .ok_or_else(|| AppError::not_found(format!("Composition {composition_id} does not exist")))?;
                let resolved = self.resolve(&stored)?;
                self.resolved.lock().unwrap_or_else(|e| e.into_inner()).insert(composition_id, resolved.clone());
                resolved
            }
        };
        let seconds = self.clock.now().seconds_since(self.origin);
        let look = look(&composition, seconds, &attributes_of(&self.modes()));
        Ok(composition.fixture_ids.iter().map(|id| (*id, look.get(id).cloned().unwrap_or_default())).collect())
    }

    fn require_setup_mode(&self) -> AppResult<()> {
        if (self.mode)() != OperatingMode::Setup {
            return Err(AppError::conflict("The stage preview is only available in setup mode"));
        }
        Ok(())
    }

    fn put(&self, preview: OnStage) {
        *self.on_stage() = Some(preview);
        self.events.publish(StateTopic::StagePreview);
    }

    /// Plays the composition on stage above the playback (setup mode only).
    pub fn show_on_stage(&self, project_id: i64, composition_id: i64) -> AppResult<()> {
        self.require_setup_mode()?;
        let composition: Composition = self.projects.db().require(project_id, composition_id)?;
        let active = self.resolve(&composition)?;
        self.put(OnStage::Composition { composition_id, composition: active, started_at: self.clock.now() });
        Ok(())
    }

    /// Plays a move on stage above the playback (setup mode only): its heads follow the figure.
    pub fn show_move_on_stage(&self, project_id: i64, move_id: i64) -> AppResult<()> {
        self.require_setup_mode()?;
        let movement: Move = self.projects.db().require(project_id, move_id)?;
        let active =
            self.resolve_move(&movement)?.ok_or_else(|| AppError::conflict("The figure of the move does not exist"))?;
        self.put(OnStage::Move { move_id, movement: active, started_at: self.clock.now() });
        Ok(())
    }

    /// Plays the compositions of a scene (or of the part after a light marker) on stage above the playback.
    pub fn show_scene_on_stage(&self, project_id: i64, scene_id: i64, marker: Option<String>) -> AppResult<()> {
        self.require_setup_mode()?;
        let scene: Scene = self.projects.db().require(project_id, scene_id)?;
        let part = part_of(&scene, marker.as_deref())?;
        let compositions = self.light_of(project_id, scene_id, part)?;
        self.put(OnStage::Scene { project_id, scene_id, marker, compositions, started_at: self.clock.now() });
        Ok(())
    }

    /// Fades on stage from the light there – whatever the stage preview shows, or the dark stage – into a scene or
    /// a part of it, which stays on stage afterwards (setup mode only).
    pub fn fade_in(&self, project_id: i64, scene_id: i64, marker: Option<String>) -> AppResult<()> {
        self.require_setup_mode()?;
        let project = self.projects.require(project_id)?;
        let scene: Scene = self.projects.db().require(project_id, scene_id)?;
        let part = part_of(&scene, marker.as_deref())?;
        let now = self.clock.now();
        let modes = self.modes();
        let behaviors = ModeBehaviors::new(modes.iter().map(|(id, m)| (*id, m)));
        let show = ProjectShow::load(&self.projects, project_id)?;
        {
            let mut on_stage = self.on_stage();
            // the fade starts from the light on stage, whatever it is: a running fade goes on from where it stands
            let mut playback = match on_stage.take() {
                Some(OnStage::Fade { project_id: p, playback, .. }) if p == project_id => playback,
                other => {
                    let mut playback = Box::new(Playback::new(
                        show.scenes.clone(),
                        show.scene_lights(),
                        project.spec.fade_in,
                        project.spec.fade_out,
                    ));
                    playback.use_sections(show.sections());
                    playback.use_fixtures(Arc::new(attributes_of(&modes)));
                    playback.use_fade_curve(project.spec.fade_curve);
                    playback.use_move_in_dark(project.spec.dim_out, project.spec.travel);
                    let started = other.as_ref().map_or(now, OnStage::started_at);
                    playback.restore_light(light_on_stage(other.as_ref()), started);
                    playback
                }
            };
            playback.go_to(scene_id, part, now, &behaviors).map_err(AppError::not_found)?;
            *on_stage = Some(OnStage::Fade { project_id, scene_id, marker, playback, started_at: now });
        }
        self.events.publish(StateTopic::StagePreview);
        Ok(())
    }

    /// The compositions of a part of the scene: 0 = its start, n = after the n-th light marker.
    fn light_of(&self, project_id: i64, scene_id: i64, part: usize) -> AppResult<Vec<ActiveComposition>> {
        let show = ProjectShow::load(&self.projects, project_id)?;
        if part == 0 {
            return Ok(show.scene_lights().remove(&scene_id).unwrap_or_default());
        }
        let parts = show.sections().remove(&scene_id).unwrap_or_default();
        Ok(parts.into_iter().nth(part - 1).unwrap_or_default())
    }

    /// Takes over changes of what is on stage (edited scene or composition); its time keeps running.
    fn refresh_stage(&self) {
        if let Err(e) = self.try_refresh_stage() {
            log::warn!("The stage preview could not be refreshed: {e}");
        }
    }

    fn try_refresh_stage(&self) -> AppResult<()> {
        let mut on_stage = self.on_stage();
        let Some(current) = on_stage.take() else { return Ok(()) };
        let next = match current {
            OnStage::Composition { composition_id, started_at, .. } => {
                match self.projects.db().find::<Composition>(composition_id)? {
                    Some(c) => Some(OnStage::Composition { composition_id, composition: self.resolve(&c)?, started_at }),
                    None => None,
                }
            }
            OnStage::Move { move_id, started_at, .. } => match self.projects.db().find::<Move>(move_id)? {
                Some(m) => self.resolve_move(&m)?.map(|movement| OnStage::Move { move_id, movement, started_at }),
                None => None,
            },
            OnStage::Scene { project_id, scene_id, marker, started_at, .. } => {
                // a part whose marker left the script is no longer there to show
                match self.projects.db().find::<Scene>(scene_id)?.and_then(|s| part_in(&s, marker.as_deref())) {
                    Some(part) => Some(OnStage::Scene {
                        project_id,
                        scene_id,
                        compositions: self.light_of(project_id, scene_id, part)?,
                        marker,
                        started_at,
                    }),
                    None => None,
                }
            }
            OnStage::Fade { project_id, scene_id, marker, mut playback, started_at } => {
                let target = self.projects.db().find::<Scene>(scene_id)?;
                let project = self.projects.db().find::<lumen_domain::project::Project>(project_id)?;
                match (target, project) {
                    (Some(_), Some(project)) => {
                        let show = ProjectShow::load(&self.projects, project_id)?;
                        playback.use_sections(show.sections());
                        playback.reload(
                            show.scenes.clone(),
                            show.scene_lights(),
                            project.spec.fade_in,
                            project.spec.fade_out,
                            self.clock.now(),
                        );
                        playback.use_fade_curve(project.spec.fade_curve);
                        playback.use_move_in_dark(project.spec.dim_out, project.spec.travel);
                        Some(OnStage::Fade { project_id, scene_id, marker, playback, started_at })
                    }
                    _ => None,
                }
            }
        };
        let stopped = next.is_none();
        *on_stage = next;
        drop(on_stage);
        if stopped {
            self.events.publish(StateTopic::StagePreview);
        }
        Ok(())
    }

    pub fn stop_on_stage(&self) {
        if self.on_stage().take().is_some() {
            self.events.publish(StateTopic::StagePreview);
        }
    }

    pub fn status(&self) -> StagePreviewStatus {
        let now = self.clock.now();
        let modes = self.modes();
        let mut on_stage = self.on_stage();
        match on_stage.as_mut() {
            None => StagePreviewStatus::default(),
            Some(OnStage::Composition { composition_id, .. }) => {
                StagePreviewStatus { composition_id: Some(*composition_id), ..Default::default() }
            }
            Some(OnStage::Move { move_id, .. }) => StagePreviewStatus { move_id: Some(*move_id), ..Default::default() },
            Some(OnStage::Scene { scene_id, marker, .. }) => {
                StagePreviewStatus { scene_id: Some(*scene_id), marker: marker.clone(), ..Default::default() }
            }
            Some(OnStage::Fade { scene_id, marker, playback, .. }) => {
                let behaviors = ModeBehaviors::new(modes.iter().map(|(id, m)| (*id, m)));
                playback.tick(now, &behaviors);
                StagePreviewStatus {
                    scene_id: Some(*scene_id),
                    marker: marker.clone(),
                    fade: playback.fade(now),
                    ..Default::default()
                }
            }
        }
    }
}

/// The compositions of the stage preview, as they run since its start.
fn light_on_stage(on_stage: Option<&OnStage>) -> Vec<ActiveComposition> {
    match on_stage {
        None => vec![],
        Some(OnStage::Composition { composition, .. }) => vec![composition.clone()],
        Some(OnStage::Move { movement, .. }) => vec![movement.clone()],
        Some(OnStage::Scene { compositions, .. }) => compositions.clone(),
        Some(OnStage::Fade { playback, .. }) => playback.running_compositions().into_iter().cloned().collect(),
    }
}

/// The part of the scene a marker starts: 0 for its start, n after the n-th marker of the saved script.
fn part_of(scene: &Scene, marker: Option<&str>) -> AppResult<usize> {
    part_in(scene, marker).ok_or_else(|| {
        AppError::not_found(format!(
            "Scene {} has no light marker \"{}\" – save the script first",
            scene.spec.number,
            marker.unwrap_or_default()
        ))
    })
}

fn part_in(scene: &Scene, marker: Option<&str>) -> Option<usize> {
    let Some(marker) = marker else { return Some(0) };
    parse_markers(&scene.spec.script).iter().position(|m| m.name == marker).map(|i| i + 1)
}

/// The composition over an empty stage; relative compositions (flicker) over full intensity.
fn look(composition: &ActiveComposition, seconds: f64, attributes: &ModeAttributes) -> ValueMap {
    let dimmer = Attribute::dimmer();
    let mut base = ValueMap::new();
    if composition.pattern.intensity_mode() == IntensityMode::Relative {
        for id in composition.fixture_ids.iter().filter(|id| attributes.has(**id, &dimmer)) {
            base.insert(*id, FixtureValues::of([(dimmer.clone(), 1.0)]));
        }
    }
    composition.apply(&mut base, seconds, attributes);
    base
}

impl OutputLayerSource for PreviewService {
    fn layer(&self, now: Instant, modes: &HashMap<FixtureId, Mode>) -> LayerOutput {
        *self.modes.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(modes.clone());
        let mut on_stage = self.on_stage();
        let Some(preview) = on_stage.as_mut() else {
            return LayerOutput { priority: PREVIEW_PRIORITY, fixtures: ValueMap::new() };
        };
        let seconds = now.seconds_since(preview.started_at());
        let attributes = attributes_of(modes);
        let fixtures = match preview {
            OnStage::Composition { composition, .. } => look(composition, seconds, &attributes),
            OnStage::Move { movement, .. } => {
                let mut look = ValueMap::new();
                movement.apply(&mut look, seconds, &attributes);
                look
            }
            OnStage::Scene { compositions, .. } => {
                // like the playback shows the scene once its fade-in is done
                let mut look = ValueMap::new();
                for composition in compositions.iter() {
                    composition.apply(&mut look, seconds, &attributes);
                }
                look
            }
            OnStage::Fade { playback, .. } => {
                let behaviors = ModeBehaviors::new(modes.iter().map(|(id, m)| (*id, m)));
                playback.use_fixtures(Arc::new(attributes));
                playback.tick(now, &behaviors);
                playback.output(now, &behaviors)
            }
        };
        LayerOutput { priority: PREVIEW_PRIORITY, fixtures }
    }
}
