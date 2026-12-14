//! Plays the scene list of the active project as an output layer below the programmer, with extra keys and faders.

use std::collections::HashMap;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use lumen_domain::composition::{ActiveComposition, ExtraKeys, Fader, FaderStatus, Faders, KeyStatus, PlayableFader, PlayableKey};
use lumen_domain::library::Mode;
use lumen_domain::output::{LayerOutput, OperatingMode, ValueMap};
use lumen_domain::playback::{DefaultBehaviors, FadeBehaviors, FadeStatus, ModeBehaviors, Playback, READY};
use lumen_domain::project::{FixtureId, Project};
use lumen_domain::scene::Scene;
use lumen_domain::time::{Clock, Instant};

use crate::composition::{attributes_of, ProjectShow};
use crate::events::{StateEvents, StateTopic};
use crate::output::OutputLayerSource;
use crate::project::Projects;
use crate::store::{Db, Kind};
use crate::{AppError, AppResult};

pub const PLAYBACK_PRIORITY: i32 = 50;
/// A second GO within this time is treated as an accidental double press.
pub const DOUBLE_GO_GUARD: Duration = Duration::from_millis(200);
pub const MAX_SCRIPT_LINE: u32 = 100_000;

/// What clients show of the playback.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaybackStatus {
    pub available: bool,
    /// -1 before the first scene, `scene_count` at the end of the show
    pub position: i64,
    pub scene_count: usize,
    pub current_scene_id: Option<i64>,
    pub next_scene_id: Option<i64>,
    /// the next GO fades to black (end of the show)
    pub next_is_end: bool,
    pub fade: Option<FadeStatus>,
    pub paused: bool,
    /// time until the next scene starts automatically
    pub auto_follow_in: Option<Duration>,
    /// scene that was on stage before a restart; offered until resumed, dismissed or GO
    pub resume_scene_id: Option<i64>,
    pub keys: Vec<KeyStatus>,
    /// highlighted sentence of the script of the current scene, 0 after every scene change
    pub script_line: u32,
    /// part of the current scene whose light is on stage: 0 = the start, n = after the n-th light marker
    pub section: usize,
    pub faders: Vec<FaderStatus>,
    /// how long the show has been running since the GO into its first scene
    pub show_time: Option<Duration>,
    /// the show time still counts
    pub show_time_running: bool,
}

impl PlaybackStatus {
    pub fn unavailable() -> Self {
        Self {
            available: false,
            position: READY,
            scene_count: 0,
            current_scene_id: None,
            next_scene_id: None,
            next_is_end: false,
            fade: None,
            paused: false,
            auto_follow_in: None,
            resume_scene_id: None,
            keys: vec![],
            script_line: 0,
            section: 0,
            faders: vec![],
            show_time: None,
            show_time_running: false,
        }
    }
}

/// Runs jobs one after the other on a background thread, e.g. saving state so the render loop never waits for the
/// database.
pub struct BackgroundWriter {
    sender: Mutex<Sender<Box<dyn FnOnce() + Send>>>,
}

impl BackgroundWriter {
    pub fn new(name: &str) -> Self {
        let (sender, receiver) = channel::<Box<dyn FnOnce() + Send>>();
        std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                for job in receiver {
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).is_err() {
                        log::warn!("A background job failed");
                    }
                }
            })
            .expect("background thread could not be started");
        Self { sender: Mutex::new(sender) }
    }

    pub fn execute(&self, job: impl FnOnce() + Send + 'static) {
        let _ = self.sender.lock().unwrap_or_else(|e| e.into_inner()).send(Box::new(job));
    }
}

/// A highlighted sentence; reset by every GO, Back and auto-follow, so a scene always starts at its first one.
#[derive(Debug, Clone, Copy)]
struct ScriptLine {
    scene_id: i64,
    line: u32,
}

impl ScriptLine {
    const NONE: ScriptLine = ScriptLine { scene_id: -1, line: 0 };

    fn of(self, on_stage: Option<&Scene>) -> u32 {
        if on_stage.is_some_and(|s| s.id == self.scene_id) { self.line } else { 0 }
    }
}

/// What a reload reads from the database for the active project.
struct Loaded {
    project: Project,
    cue_list: Vec<Scene>,
    running: HashMap<i64, Vec<ActiveComposition>>,
    sections: HashMap<i64, Vec<Vec<ActiveComposition>>>,
    scene_keys: HashMap<i64, Vec<PlayableKey>>,
    faders: Vec<PlayableFader>,
    saved_scene_id: Option<i64>,
}

struct State {
    project_id: Option<i64>,
    playback: Option<Playback>,
    behaviors: Arc<dyn FadeBehaviors + Send + Sync>,
    last_go: Option<Instant>,
    /// the scene as last saved for the active project
    saved_scene_id: Option<i64>,
    resume_scene_id: Option<i64>,
    keys: ExtraKeys,
    scene_keys: HashMap<i64, Vec<PlayableKey>>,
    faders: Faders,
    script_line: ScriptLine,
    applied_reload: u64,
}

/// The playback of the active project. Reloads whenever scenes, compositions, looks, faders, moves or the active
/// project change. The scene on stage is saved after every command; after a restart the playback starts dark and
/// offers to resume at the saved scene.
pub struct PlaybackService {
    projects: Projects,
    clock: Arc<dyn Clock>,
    events: Arc<StateEvents>,
    writer: Arc<BackgroundWriter>,
    reloads: std::sync::atomic::AtomicU64,
    state: Mutex<State>,
}

/// Saved per project: the scene on stage.
#[derive(serde::Serialize, serde::Deserialize)]
struct SavedPlayback {
    scene_id: Option<i64>,
    saved_at: Instant,
}

impl PlaybackService {
    pub fn new(
        projects: Projects,
        clock: Arc<dyn Clock>,
        events: Arc<StateEvents>,
        writer: Arc<BackgroundWriter>,
    ) -> Arc<Self> {
        let service = Arc::new(Self {
            projects,
            clock,
            events: events.clone(),
            writer,
            reloads: std::sync::atomic::AtomicU64::new(0),
            state: Mutex::new(State {
                project_id: None,
                playback: None,
                behaviors: Arc::new(DefaultBehaviors),
                last_go: None,
                saved_scene_id: None,
                resume_scene_id: None,
                keys: ExtraKeys::new(),
                scene_keys: HashMap::new(),
                faders: Faders::new(),
                script_line: ScriptLine::NONE,
                applied_reload: 0,
            }),
        });
        let weak: Weak<Self> = Arc::downgrade(&service);
        events.subscribe(move |topic| {
            if matches!(
                topic,
                StateTopic::Scenes
                    | StateTopic::Projects
                    | StateTopic::Compositions
                    | StateTopic::Looks
                    | StateTopic::Faders
                    | StateTopic::Moves
            ) && let Some(service) = weak.upgrade()
            {
                service.reload();
            }
        });
        service.reload();
        service
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Loads the cue list of the active project; a different project starts from the beginning and offers to
    /// resume where it was last played. The database is read before taking the lock.
    pub fn reload(&self) {
        let sequence = self.reloads.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        let loaded = match self.projects.active() {
            Ok(Some(project)) => match self.load(project) {
                Ok(loaded) => Some(loaded),
                Err(e) => {
                    log::error!("The cue list could not be loaded: {e}");
                    return;
                }
            },
            Ok(None) => None,
            Err(e) => {
                log::error!("The active project could not be loaded: {e}");
                return;
            }
        };
        if self.apply(sequence, loaded) {
            self.events.publish(StateTopic::Playback);
        }
    }

    fn load(&self, project: Project) -> AppResult<Loaded> {
        let show = ProjectShow::load(&self.projects, project.id)?;
        let fader_setup: Vec<Fader> = self.projects.db().doc(Kind::Faders, project.id)?.unwrap_or_default();
        let saved: Option<SavedPlayback> = self.projects.db().doc(Kind::PlaybackState, project.id)?;
        Ok(Loaded {
            running: show.scene_lights(),
            sections: show.sections(),
            scene_keys: show.keys(),
            faders: show.faders(&fader_setup),
            cue_list: show.scenes,
            saved_scene_id: saved.and_then(|s| s.scene_id),
            project,
        })
    }

    fn apply(&self, sequence: u64, loaded: Option<Loaded>) -> bool {
        let now = self.clock.now();
        let mut state = self.state();
        if sequence < state.applied_reload {
            return false; // a reload that started later has already applied newer data
        }
        state.applied_reload = sequence;
        let Some(data) = loaded else {
            state.project_id = None;
            state.playback = None;
            state.saved_scene_id = None;
            state.resume_scene_id = None;
            state.keys = ExtraKeys::new();
            state.faders = Faders::new();
            return true;
        };
        let spec = &data.project.spec;
        let same_project = state.playback.is_some() && state.project_id == Some(data.project.id);
        if same_project {
            let playback = state.playback.as_mut().expect("checked");
            playback.use_sections(data.sections);
            playback.reload(data.cue_list.clone(), data.running, spec.fade_in, spec.fade_out, now);
        } else {
            state.project_id = Some(data.project.id);
            let mut playback = Playback::new(data.cue_list.clone(), data.running, spec.fade_in, spec.fade_out);
            playback.use_sections(data.sections);
            state.playback = Some(playback);
            state.saved_scene_id = data.saved_scene_id;
            state.resume_scene_id = data.saved_scene_id;
            state.keys = ExtraKeys::new();
            state.faders = Faders::new();
        }
        let playback = state.playback.as_mut().expect("set above");
        playback.use_fade_curve(spec.fade_curve);
        playback.use_move_in_dark(spec.dim_out, spec.travel);
        state.resume_scene_id = state.resume_scene_id.filter(|id| data.cue_list.iter().any(|s| s.id == *id));
        state.faders.configure(data.faders);
        state.scene_keys = data.scene_keys;
        update_keys(&mut state, now);
        true
    }

    pub fn status(&self) -> PlaybackStatus {
        let now = self.clock.now();
        status(&self.state(), now)
    }

    /// Runs a command on the playback; `changed` tells whether to publish the new state, `played` whether the
    /// position changed (the resume offer is gone, the new position is saved).
    fn command(
        &self,
        action: impl FnOnce(&mut State, Instant) -> AppResult<Outcome>,
    ) -> AppResult<PlaybackStatus> {
        let now = self.clock.now();
        let (result, publish) = {
            let mut state = self.state();
            if state.playback.is_none() {
                return Err(AppError::conflict("There is no active project to play"));
            }
            let outcome = action(&mut state, now)?;
            match outcome {
                Outcome::Unchanged => (status(&state, now), false),
                Outcome::Changed => (status(&state, now), true),
                Outcome::Played => {
                    state.resume_scene_id = None;
                    state.script_line = ScriptLine::NONE;
                    self.save_state(&mut state, now);
                    update_keys(&mut state, now);
                    (status(&state, now), true)
                }
            }
        };
        if publish {
            self.events.publish(StateTopic::Playback);
        }
        Ok(result)
    }

    pub fn go(&self) -> AppResult<PlaybackStatus> {
        self.command(|state, now| {
            if state.last_go.is_some_and(|last| now.duration_since(last) < DOUBLE_GO_GUARD) {
                return Ok(Outcome::Unchanged);
            }
            state.last_go = Some(now);
            let behaviors = state.behaviors.clone();
            Ok(if playback(state).go(now, behaviors.as_ref()) { Outcome::Played } else { Outcome::Unchanged })
        })
    }

    pub fn back(&self) -> AppResult<PlaybackStatus> {
        self.command(|state, now| {
            let behaviors = state.behaviors.clone();
            Ok(if playback(state).back(now, behaviors.as_ref()) { Outcome::Played } else { Outcome::Unchanged })
        })
    }

    /// Puts the scene that was on stage before the restart back on stage at once.
    pub fn resume(&self) -> AppResult<PlaybackStatus> {
        self.command(|state, now| {
            let scene_id = state.resume_scene_id.ok_or_else(|| AppError::conflict("There is no show to resume"))?;
            playback(state).restore(scene_id, 0, now).map_err(AppError::not_found)?;
            Ok(Outcome::Played)
        })
    }

    /// Starts from the beginning instead of resuming.
    pub fn dismiss_resume(&self) -> AppResult<PlaybackStatus> {
        self.command(|state, _| {
            state.resume_scene_id = None;
            Ok(Outcome::Changed)
        })
    }

    /// Extra key pressed: a toggle switches on or off, a flash key switches on.
    pub fn press_key(&self, slot: u32) -> AppResult<PlaybackStatus> {
        self.command(|state, now| Ok(if state.keys.press(slot, now) { Outcome::Changed } else { Outcome::Unchanged }))
    }

    /// Extra key released: switches a flash key off.
    pub fn release_key(&self, slot: u32) -> AppResult<PlaybackStatus> {
        self.command(|state, now| Ok(if state.keys.release(slot, now) { Outcome::Changed } else { Outcome::Unchanged }))
    }

    /// Sets the level (0–1) of a fader, e.g. the house lights.
    pub fn set_fader(&self, slot: u32, level: f64) -> AppResult<PlaybackStatus> {
        self.command(|state, now| {
            Ok(if state.faders.set(slot, level, now)? { Outcome::Changed } else { Outcome::Unchanged })
        })
    }

    pub fn toggle_pause(&self) -> AppResult<PlaybackStatus> {
        self.command(|state, now| {
            playback(state).toggle_pause(now);
            Ok(Outcome::Changed)
        })
    }

    /// Stops the show at once: scene, keys and faders to 0 without a fade, back before the first scene.
    pub fn stop(&self) -> AppResult<PlaybackStatus> {
        self.command(|state, now| {
            playback(state).stop(now);
            state.keys = ExtraKeys::new(); // off at once, without their fade-out
            state.faders.all_down();
            Ok(Outcome::Played)
        })
    }

    /// Completes the running fade at once.
    pub fn finish(&self) -> AppResult<PlaybackStatus> {
        self.command(|state, now| {
            playback(state).finish(now);
            Ok(Outcome::Changed)
        })
    }

    /// Chooses the scene that the next GO starts.
    pub fn set_next(&self, scene_id: i64) -> AppResult<PlaybackStatus> {
        self.command(|state, _| {
            let playback = playback(state);
            if !playback.scenes().iter().any(|s| s.id == scene_id) {
                return Err(AppError::not_found(format!(
                    "Scene {scene_id} is not in the cue list of the active project"
                )));
            }
            playback.set_next(scene_id).map_err(AppError::not_found)?;
            Ok(Outcome::Changed)
        })
    }

    /// Highlights a sentence of the script of the scene on stage, so all clients follow the same text. Ignored if
    /// the scene is no longer on stage. A `section` (part of the scene) fades to the light of that part.
    pub fn set_script_line(&self, scene_id: i64, line: u32, section: Option<usize>) -> AppResult<PlaybackStatus> {
        if line > MAX_SCRIPT_LINE {
            return Err(AppError::invalid(format!("line must be between 0 and {MAX_SCRIPT_LINE}")));
        }
        self.command(|state, now| {
            let on_stage = playback(state).current_scene().map(|s| s.id);
            if on_stage != Some(scene_id) {
                return Ok(Outcome::Unchanged);
            }
            state.script_line = ScriptLine { scene_id, line };
            if let Some(part) = section {
                let behaviors = state.behaviors.clone();
                playback(state).go_to_section(part, now, behaviors.as_ref());
            }
            Ok(Outcome::Changed)
        })
    }

    fn save_state(&self, state: &mut State, now: Instant) {
        let scene_id = state.playback.as_ref().and_then(|p| p.current_scene()).map(|s| s.id);
        if scene_id == state.saved_scene_id {
            return;
        }
        state.saved_scene_id = scene_id;
        let Some(project_id) = state.project_id else { return };
        let db: Db = self.projects.db().clone();
        self.writer.execute(move || {
            if let Err(e) = db.put_doc(Kind::PlaybackState, project_id, &SavedPlayback { scene_id, saved_at: now }) {
                log::warn!("Saving the playback state failed: {e}");
            }
        });
    }
}

enum Outcome {
    Unchanged,
    Changed,
    Played,
}

fn playback(state: &mut State) -> &mut Playback {
    state.playback.as_mut().expect("checked by command")
}

/// The keys of the scene on stage; before the first scene and at the end there are none. A key that is on stays on
/// if its composition is on a key of the new scene too.
fn update_keys(state: &mut State, now: Instant) {
    let keys = state
        .playback
        .as_ref()
        .and_then(|p| p.current_scene())
        .and_then(|s| state.scene_keys.get(&s.id).cloned())
        .unwrap_or_default();
    state.keys.configure(keys, now);
}

fn status(state: &State, now: Instant) -> PlaybackStatus {
    let Some(playback) = &state.playback else { return PlaybackStatus::unavailable() };
    PlaybackStatus {
        available: true,
        position: playback.position(),
        scene_count: playback.scene_count(),
        current_scene_id: playback.current_scene().map(|s| s.id),
        next_scene_id: playback.next_scene().map(|s| s.id),
        next_is_end: playback.next_is_end(),
        fade: playback.fade(now),
        paused: playback.is_paused(),
        auto_follow_in: playback.auto_follow_remaining(now),
        resume_scene_id: state.resume_scene_id.filter(|_| playback.position() == READY),
        keys: state.keys.status(now),
        script_line: state.script_line.of(playback.current_scene()),
        section: playback.section(),
        faders: state.faders.status(),
        show_time: playback.show_time(now),
        show_time_running: playback.show_time_running(),
    }
}

impl OutputLayerSource for PlaybackService {
    fn layer(&self, now: Instant, modes: &HashMap<FixtureId, Mode>) -> LayerOutput {
        let (fixtures, publish) = {
            let mut state = self.state();
            if state.playback.is_none() {
                return LayerOutput { priority: PLAYBACK_PRIORITY, fixtures: ValueMap::new() };
            }
            let behaviors: Arc<dyn FadeBehaviors + Send + Sync> =
                Arc::new(ModeBehaviors::new(modes.iter().map(|(id, m)| (*id, m))));
            state.behaviors = behaviors.clone();
            let attributes = Arc::new(attributes_of(modes));
            let mut publish = false;
            {
                let playback = playback(&mut state);
                playback.use_fixtures(attributes.clone());
            }
            if playback(&mut state).tick(now, behaviors.as_ref()) {
                let current = state.playback.as_ref().and_then(|p| p.current_scene()).cloned();
                if state.script_line.of(current.as_ref()) == 0 {
                    state.script_line = ScriptLine::NONE; // auto-follow went on to the next scene
                }
                self.save_state(&mut state, now);
                update_keys(&mut state, now);
                publish = true;
            }
            if state.keys.tick(now) {
                publish = true;
            }
            let mut look = playback(&mut state).output(now, behaviors.as_ref());
            state.keys.apply(&mut look, now, attributes.as_ref());
            state.faders.apply(&mut look, now, attributes.as_ref());
            (look, publish)
        };
        if publish {
            self.events.publish(StateTopic::Playback);
        }
        LayerOutput { priority: PLAYBACK_PRIORITY, fixtures }
    }

    /// In party mode the cue list stays where it is but gives no light; it continues when show mode returns.
    fn active_in(&self, mode: OperatingMode) -> bool {
        mode != OperatingMode::Party
    }
}

/// The fader setup of a project: which composition each fader of the show plays, e.g. the house lights.
pub struct FaderService {
    projects: Projects,
    events: Arc<StateEvents>,
}

impl FaderService {
    pub fn new(projects: Projects, events: Arc<StateEvents>) -> Self {
        Self { projects, events }
    }

    /// By slot.
    pub fn faders(&self, project_id: i64) -> AppResult<Vec<Fader>> {
        self.projects.require(project_id)?;
        let mut faders: Vec<Fader> = self.projects.db().doc(Kind::Faders, project_id)?.unwrap_or_default();
        faders.sort_by_key(|f| f.slot);
        Ok(faders)
    }

    /// Puts a composition of the project on a fader slot, replacing what was there.
    pub fn save(&self, project_id: i64, fader: Fader) -> AppResult<Fader> {
        self.projects.require(project_id)?;
        self.projects.db().require::<lumen_domain::composition::Composition>(project_id, fader.composition_id)?;
        let mut faders = self.faders(project_id)?;
        faders.retain(|f| f.slot != fader.slot);
        faders.push(fader.clone());
        faders.sort_by_key(|f| f.slot);
        self.projects.db().put_doc(Kind::Faders, project_id, &faders)?;
        self.events.publish(StateTopic::Faders);
        Ok(fader)
    }

    pub fn delete(&self, project_id: i64, slot: u32) -> AppResult<()> {
        let mut faders = self.faders(project_id)?;
        faders.retain(|f| f.slot != slot);
        self.projects.db().put_doc(Kind::Faders, project_id, &faders)?;
        self.events.publish(StateTopic::Faders);
        Ok(())
    }
}
