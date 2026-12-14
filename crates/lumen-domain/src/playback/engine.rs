//! Plays a cue list: GO starts the next scene, fading out what is on stage while fading in the new scene.
//!
//! Positions: `-1` = before the first scene (dark), `0..n-1` = a scene, `n` = end of the show (dark). All timing runs
//! on a virtual clock that stands still while the playback is paused, so fades and the auto-follow countdown freeze
//! and continue seamlessly.
//!
//! A GO during a running fade freezes the current output as the outgoing look, so even a fast double GO never jumps.
//!
//! Each transition uses the fade times of the scene it goes to, falling back to the project's times; the fade to
//! black at the end always uses the project's.
//!
//! A scene is a set of compositions. They run on the virtual clock from the GO of their scene and keep running while
//! their scene fades out. A composition that is in the next scene too continues with the same phase: it is not faded
//! out and in, only its level and values glide over the fade-in time.
//!
//! Light markers in the script split a scene into parts ([`Playback::go_to_section`]): each part has compositions of
//! its own, reached with a fade of the scene's times inside the same scene. What is in both parts continues.
//!
//! Pan and tilt come from moves. A fixture that no move of the new scene points keeps the position it had at GO.
//!
//! With "move in dark" heads that point somewhere else in the new scene (or part) dim out, jump to their new position
//! while dark and dim in with the fade-in, at the earliest after the delay. A head dark at GO skips the dim-out.
//! Moves of the new scene start when the heads dim in.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use super::crossfade::{is_dark, nanos, progress, Fade};
use super::FadeBehaviors;
use crate::composition::{contribution, mix, ActiveComposition, AllAttributes, FixtureAttributes, Pattern};
use crate::library::{Attribute, AttributeGroup, FadeBehavior};
use crate::output::{FixtureValues, ValueMap};
use crate::project::FixtureId;
use crate::scene::{move_in_dark, parse_markers, FadeCurve, Scene, SceneId, SectionTiming};
use crate::time::Instant;

pub const READY: i64 = -1;
/// A head moves in the dark if its new position differs by more than this in pan or tilt.
const MOVED_DMX: f64 = 2.0;

/// Virtual time in nanoseconds since an arbitrary origin.
type VTime = i64;

/// The fade a client shows.
#[derive(Debug, Clone, PartialEq)]
pub struct FadeStatus {
    /// scene that is fading out, none if it was the dark start or an unrecorded look
    pub from_scene_id: Option<SceneId>,
    /// time since GO (paused time excluded)
    pub elapsed: Duration,
    /// fade-in time of this transition, starting after the delay (the longest, if a composition has its own)
    pub fade_in: Duration,
    /// fade-out time of this transition, starting at GO (the longest, as the fade-in)
    pub fade_out: Duration,
    pub delay: Duration,
    /// the light changes between parts of the scene on stage (a light marker), not to another scene
    pub within_scene: bool,
}

/// Fade times and curve of one transition, fixed at GO.
#[derive(Debug, Clone, Copy)]
struct Times {
    fade_in: Duration,
    fade_out: Duration,
    delay: Duration,
    curve: FadeCurve,
    move_in_dark: bool,
    dim_out: Duration,
    travel: Duration,
}

impl Times {
    fn without_delay(self) -> Times {
        Times { delay: Duration::ZERO, ..self }
    }

    /// The times with the own fade times of a part of the scene where it has them.
    fn with(self, part: SectionTiming) -> Times {
        Times { fade_in: part.fade_in_or(self.fade_in), fade_out: part.fade_out_or(self.fade_out), ..self }
    }
}

/// Heads moving in the dark during a transition.
#[derive(Debug, Clone, Default)]
struct DarkMove {
    fixtures: HashSet<FixtureId>,
    /// time the lit ones take to dim out
    dim_out: Duration,
    /// time after GO when they dim in at their new position
    fade_in_start: Duration,
}

/// A composition playing since `started_at` (virtual time).
#[derive(Debug, Clone)]
struct Running {
    composition: ActiveComposition,
    started_at: VTime,
}

/// Fade times of single fixtures in one transition, fixed at GO: the fixtures of an incoming composition with its
/// own fade-in, of an outgoing one with its own fade-out. Where several share a fixture, the longest time wins.
#[derive(Debug, Clone, Default)]
struct OwnFades {
    fade_in: HashMap<FixtureId, Duration>,
    fade_out: HashMap<FixtureId, Duration>,
}

#[derive(Debug, Clone)]
struct Transition {
    /// static outgoing look (the old scene, or a frozen snapshot after a double GO)
    from: ValueMap,
    /// compositions of the old scene that fade out while they keep running
    from_running: Vec<Running>,
    /// new composition id → the old running composition it continues
    continuing: HashMap<i64, Running>,
    /// fixtures that were dark at GO: their color jumps instead of fading
    dark_at_go: HashSet<FixtureId>,
    from_scene_id: Option<SceneId>,
    start: VTime,
    times: Times,
    within_scene: bool,
    dark: DarkMove,
    own: OwnFades,
}

impl Transition {
    /// The fade-in time of a fixture: its composition's own, otherwise the transition's.
    fn fade_in(&self, fixture_id: FixtureId) -> Duration {
        *self.own.fade_in.get(&fixture_id).unwrap_or(&self.times.fade_in)
    }

    fn longest_fade_in(&self) -> Duration {
        self.own.fade_in.values().copied().fold(self.times.fade_in, Duration::max)
    }

    fn longest_fade_out(&self) -> Duration {
        self.own.fade_out.values().copied().fold(self.times.fade_out, Duration::max)
    }

    /// When the fade-in starts: the delay, or later when heads move in the dark first.
    fn in_start(&self) -> Duration {
        self.dark.fade_in_start.max(self.times.delay)
    }

    /// When everything has faded in.
    fn in_end(&self) -> Duration {
        self.in_start() + self.longest_fade_in()
    }

    /// When the transition is over.
    fn end(&self) -> Duration {
        let longest = (self.times.delay + self.longest_fade_in()).max(self.longest_fade_out());
        self.in_end().max(longest)
    }
}

pub struct Playback {
    scenes: Vec<Scene>,
    compositions: HashMap<SceneId, Vec<ActiveComposition>>,
    /// per scene id the compositions of the parts after its markers (index 0 = after the first marker)
    parts: HashMap<SceneId, Vec<Vec<ActiveComposition>>>,
    /// the part of the current scene on stage: 0 = its start, 1… = after marker 1…
    section: usize,
    fade_in: Duration,
    fade_out: Duration,
    fade_curve: FadeCurve,
    dim_out: Duration,
    travel: Duration,
    attributes: Arc<dyn FixtureAttributes + Send + Sync>,
    /// compositions of the scene at the current position, with their start time
    running: Vec<Running>,
    /// pan and tilt of every fixture at the last GO: kept where the scene on stage sets no position
    held: ValueMap,

    position: i64,
    pending_next: Option<i64>,
    transition: Option<Transition>,
    /// a scene deleted while on stage: kept in `scenes` until the playback moves on, so nothing jumps
    deleted_on_stage: Option<SceneId>,
    /// virtual time at which the stay of the current scene began (fade-in complete)
    stay_start: VTime,

    paused_at: Option<Instant>,
    /// real time of the GO into the first scene of the show; none before it
    show_start: Option<Instant>,
    /// real time the show reached its end (the fade to black after the last scene); none while it runs
    show_end: Option<Instant>,
    paused_total: i64,
}

impl std::fmt::Debug for Playback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Playback")
            .field("position", &self.position)
            .field("section", &self.section)
            .field("scenes", &self.scenes.len())
            .field("fading", &self.transition.is_some())
            .finish()
    }
}

impl Playback {
    /// `compositions`: resolved compositions per scene id, in their order within the scene.
    pub fn new(
        scenes: Vec<Scene>,
        compositions: HashMap<SceneId, Vec<ActiveComposition>>,
        fade_in: Duration,
        fade_out: Duration,
    ) -> Self {
        Self {
            scenes,
            compositions,
            parts: HashMap::new(),
            section: 0,
            fade_in,
            fade_out,
            fade_curve: FadeCurve::Linear,
            dim_out: move_in_dark::DEFAULT_DIM_OUT,
            travel: move_in_dark::DEFAULT_TRAVEL,
            attributes: Arc::new(AllAttributes),
            running: Vec::new(),
            held: ValueMap::new(),
            position: READY,
            pending_next: None,
            transition: None,
            deleted_on_stage: None,
            stay_start: 0,
            paused_at: None,
            show_start: None,
            show_end: None,
            paused_total: 0,
        }
    }

    /// The compositions of the parts after the light markers of the scenes, by scene id.
    pub fn use_sections(&mut self, parts: HashMap<SceneId, Vec<Vec<ActiveComposition>>>) {
        self.parts = parts;
        self.section = self.section.min(self.section_count());
    }

    /// Which attributes the patched fixtures have; compositions only set those.
    pub fn use_fixtures(&mut self, attributes: Arc<dyn FixtureAttributes + Send + Sync>) {
        self.attributes = attributes;
    }

    /// The project's fade curve, for transitions into scenes without their own and the fade to black at the end.
    pub fn use_fade_curve(&mut self, curve: FadeCurve) {
        self.fade_curve = curve;
    }

    /// The project's times for moving in the dark, for scenes without their own.
    pub fn use_move_in_dark(&mut self, dim_out: Duration, travel: Duration) {
        self.dim_out = dim_out;
        self.travel = travel;
    }

    /// Replaces the cue list and the compositions of the scenes, e.g. after scenes were edited. Nothing on stage
    /// changes: the current scene is kept by id, the end of the show stays dark, and a scene deleted while on stage
    /// stays there until the next GO, which plays the scene that followed it. Compositions that are still in the
    /// current scene keep running with their phase, new ones start now.
    pub fn reload(
        &mut self,
        new_scenes: Vec<Scene>,
        new_compositions: HashMap<SceneId, Vec<ActiveComposition>>,
        fade_in: Duration,
        fade_out: Duration,
        now: Instant,
    ) {
        let current = self.current_scene().cloned();
        let pending_id = self.pending_next.filter(|i| self.is_scene(*i)).map(|i| self.scenes[i as usize].id);
        let mut cue_list = new_scenes;
        let mut cue_compositions = new_compositions;
        self.deleted_on_stage = None;
        if let Some(deleted) = current.as_ref().filter(|c| !cue_list.iter().any(|s| s.id == c.id)) {
            let index = cue_list.iter().take_while(|s| s.spec.number < deleted.spec.number).count();
            cue_list.insert(index, deleted.clone());
            cue_compositions.insert(deleted.id, self.compositions.get(&deleted.id).cloned().unwrap_or_default());
            self.deleted_on_stage = Some(deleted.id);
        }
        self.scenes = cue_list;
        self.compositions = cue_compositions;
        self.fade_in = fade_in;
        self.fade_out = fade_out;
        if let Some(current) = &current {
            self.position = self.index_of(current.id);
        } else if self.position != READY {
            self.position = self.scenes.len() as i64; // the end of the show
        }
        self.pending_next = pending_id.map(|id| self.index_of(id)).filter(|i| *i >= 0);
        let started: HashMap<i64, VTime> = self.running.iter().map(|r| (r.composition.id, r.started_at)).collect();
        let v = self.virtual_now(now);
        // the current scene stays with its part, as far as the part still exists
        self.section = if current.is_none() { 0 } else { self.section.min(self.section_count()) };
        self.running = self
            .compositions_at(self.position)
            .into_iter()
            .map(|c| {
                let started_at = started.get(&c.id).copied().unwrap_or(v);
                Running { composition: c, started_at }
            })
            .collect();
        if let Some(transition) = self.transition.as_mut() {
            let ids: HashSet<i64> = self.running.iter().map(|r| r.composition.id).collect();
            transition.continuing.retain(|id, _| ids.contains(id));
        }
    }

    // --- commands ------------------------------------------------------------------------------------------------

    /// Starts the next scene (or the scene chosen with [`set_next`](Self::set_next)). At the end of the show it does
    /// nothing.
    pub fn go(&mut self, now: Instant, behaviors: &dyn FadeBehaviors) -> bool {
        let Some(target) = self.next_position() else {
            return false;
        };
        // the same scene again (chosen with set_next) restarts at once, without its delay
        let times = if target == self.position && self.is_scene(target) {
            self.marker_times(target, 0)
        } else {
            self.times_into(target)
        };
        self.start_transition(now, target, 0, times, behaviors);
        true
    }

    /// Fades from what is on stage to a part of any scene of the cue list (0 = its start, n = after the n-th light
    /// marker), e.g. to try a transition: into the start with the times of the GO into the scene, into a part with
    /// the times of passing its marker. What is in both continues.
    pub fn go_to(&mut self, scene_id: SceneId, part: usize, now: Instant, behaviors: &dyn FadeBehaviors) -> Result<(), String> {
        let index = self.index_of(scene_id);
        if index < 0 {
            return Err(format!("Scene {scene_id} is not in the cue list"));
        }
        if part > self.part_count(index) {
            return Err(format!("Scene {scene_id} has no part {part}"));
        }
        let times = if part == 0 { self.times_into(index) } else { self.marker_times(index, part) };
        self.start_transition(now, index, part, times, behaviors);
        Ok(())
    }

    /// Fades to another part of the current scene (0 = its start, n = after the n-th light marker), with the fade
    /// times of the scene. Compositions in both parts continue. Does nothing outside a scene or for the part on
    /// stage.
    pub fn go_to_section(&mut self, target: usize, now: Instant, behaviors: &dyn FadeBehaviors) -> bool {
        if !self.is_scene(self.position) || target == self.section || target > self.section_count() {
            return false;
        }
        let times = self.marker_times(self.position, target);
        self.start_transition(now, self.position, target, times, behaviors);
        true
    }

    /// The part of the current scene on stage: 0 = its start, n = after the n-th light marker.
    pub fn section(&self) -> usize {
        self.section
    }

    /// Returns to the previous scene with the same fades; before the first scene it does nothing.
    pub fn back(&mut self, now: Instant, behaviors: &dyn FadeBehaviors) -> bool {
        if self.position == READY {
            return false;
        }
        let target = self.position - 1;
        let times = self.times_into(target);
        self.start_transition(now, target, 0, times, behaviors);
        true
    }

    /// Puts a part of a scene on stage at once (0 = its start, n = after the n-th light marker), without a fade,
    /// e.g. to resume the show after a restart. A part the scene does not have is its start. Its auto-follow
    /// countdown starts now.
    pub fn restore(&mut self, scene_id: SceneId, part: usize, now: Instant) -> Result<(), String> {
        let index = self.index_of(scene_id);
        if index < 0 {
            return Err(format!("Scene {scene_id} is not in the cue list"));
        }
        self.position = index;
        self.section = if part > 0 && part <= self.section_count() { part } else { 0 };
        self.transition = None;
        self.pending_next = None;
        self.stay_start = self.virtual_now(now);
        self.held = ValueMap::new();
        let v = self.stay_start;
        self.running = self.compositions_at(index).into_iter().map(|c| Running { composition: c, started_at: v }).collect();
        self.drop_deleted_scene();
        Ok(())
    }

    /// Puts light on stage at once that is no scene of the cue list (e.g. a preview), its compositions running since
    /// `started_at`. No scene is current; [`go_to`](Self::go_to) fades from it, and what it has in common with the
    /// target continues with its phase.
    pub fn restore_light(&mut self, light: Vec<ActiveComposition>, started_at: Instant) {
        self.position = READY;
        self.section = 0;
        self.transition = None;
        self.pending_next = None;
        self.held = ValueMap::new();
        let v = self.virtual_now(started_at);
        self.stay_start = v;
        self.running = light.into_iter().map(|c| Running { composition: c, started_at: v }).collect();
        self.drop_deleted_scene();
    }

    /// Stops the show at once: everything dark without a fade, back before the first scene, so the next GO starts
    /// the show again. A pause ends too.
    pub fn stop(&mut self, now: Instant) {
        if self.paused_at.is_some() {
            self.toggle_pause(now);
        }
        self.position = READY;
        self.section = 0;
        self.transition = None;
        self.pending_next = None;
        self.running = Vec::new();
        self.held = ValueMap::new();
        self.stay_start = self.virtual_now(now);
        self.show_start = None;
        self.show_end = None;
        self.drop_deleted_scene();
    }

    /// Chooses the scene that the next GO starts.
    pub fn set_next(&mut self, scene_id: SceneId) -> Result<(), String> {
        let index = self.index_of(scene_id);
        if index < 0 {
            return Err(format!("Scene {scene_id} is not in the cue list"));
        }
        self.pending_next = Some(index);
        Ok(())
    }

    /// Pauses or resumes fades and the auto-follow countdown.
    pub fn toggle_pause(&mut self, now: Instant) {
        match self.paused_at.take() {
            None => self.paused_at = Some(now),
            Some(paused_at) => self.paused_total += now.nanos_since(paused_at),
        }
    }

    /// Completes the running fade at once.
    pub fn finish(&mut self, now: Instant) -> bool {
        if self.transition.take().is_none() {
            return false;
        }
        let v = self.virtual_now(now);
        if self.stay_start > v {
            self.stay_start = v;
        }
        true
    }

    /// Advances time: ends finished fades and fires auto-follow. Returns whether the state changed (for notifying
    /// clients).
    pub fn tick(&mut self, now: Instant, behaviors: &dyn FadeBehaviors) -> bool {
        let v = self.virtual_now(now);
        let mut changed = false;
        if let Some(transition) = &self.transition {
            if v - transition.start >= nanos(transition.end()) {
                self.transition = None;
                changed = true;
            }
        }
        if let Some(auto_follow) = self.auto_follow_at() {
            if self.paused_at.is_none() && v >= auto_follow {
                self.pending_next = None;
                self.go(now, behaviors);
                changed = true;
            }
        }
        changed
    }

    // --- output --------------------------------------------------------------------------------------------------

    /// The values of the playback at the given time.
    pub fn output(&self, now: Instant, behaviors: &dyn FadeBehaviors) -> ValueMap {
        let v = self.virtual_now(now);
        let Some(transition) = &self.transition else {
            return self.look(&self.held, self.running.iter(), v);
        };
        let elapsed = v - transition.start;
        let from = self.look(&transition.from, transition.from_running.iter(), v);
        let incoming = self.running.iter().filter(|r| !transition.continuing.contains_key(&r.composition.id));
        let to = self.look(&self.held, incoming, v);
        let times = transition.times;
        let mut mixed = Fade {
            elapsed,
            fade_in: times.fade_in,
            fade_out: times.fade_out,
            delay: times.delay,
            curve: times.curve,
            behaviors,
            dark_at_go: Some(&transition.dark_at_go),
            fade_in_of: &transition.own.fade_in,
            fade_out_of: &transition.own.fade_out,
        }
        .mix(&from, &to);

        // continuing compositions are not faded out and in: they glide from their old to their new values
        let glide = times.curve.progress(progress(elapsed - nanos(times.delay), times.fade_in));
        for current in &self.running {
            let Some(previous) = transition.continuing.get(&current.composition.id) else { continue };
            let blended = blend(&self.contribution(previous, v), &self.contribution(current, v), glide);
            let level = previous.composition.level + (current.composition.level - previous.composition.level) * glide;
            mix(&mut mixed, &blended, &current.composition.pattern, level, self.attributes.as_ref());
        }
        if !transition.dark.fixtures.is_empty() {
            let full = self.look(&self.held, self.running.iter(), v);
            let empty = FixtureValues::default();
            for fixture_id in &transition.dark.fixtures {
                let values = in_dark(
                    *fixture_id,
                    from.get(fixture_id).unwrap_or(&empty),
                    full.get(fixture_id).unwrap_or(&empty),
                    elapsed,
                    transition,
                    behaviors,
                );
                mixed.insert(*fixture_id, values);
            }
        }
        mixed
    }

    /// The compositions running in the current scene, for display.
    pub fn running_compositions(&self) -> Vec<&ActiveComposition> {
        self.running.iter().map(|r| &r.composition).collect()
    }

    // --- state ---------------------------------------------------------------------------------------------------

    pub fn position(&self) -> i64 {
        self.position
    }

    pub fn scene_count(&self) -> usize {
        self.scenes.len()
    }

    pub fn scenes(&self) -> &[Scene] {
        &self.scenes
    }

    pub fn is_paused(&self) -> bool {
        self.paused_at.is_some()
    }

    pub fn current_scene(&self) -> Option<&Scene> {
        if self.is_scene(self.position) { Some(&self.scenes[self.position as usize]) } else { None }
    }

    /// The scene the next GO starts, none at the end.
    pub fn next_scene(&self) -> Option<&Scene> {
        self.next_position().filter(|n| self.is_scene(*n)).map(|n| &self.scenes[n as usize])
    }

    /// Whether the next GO fades to black at the end of the show.
    pub fn next_is_end(&self) -> bool {
        self.next_position() == Some(self.scenes.len() as i64)
    }

    pub fn fade(&self, now: Instant) -> Option<FadeStatus> {
        let transition = self.transition.as_ref()?;
        // with heads moving in the dark, the fade-in starts when they dim in
        Some(FadeStatus {
            from_scene_id: transition.from_scene_id,
            elapsed: Duration::from_nanos((self.virtual_now(now) - transition.start).max(0) as u64),
            fade_in: transition.longest_fade_in(),
            fade_out: transition.longest_fade_out(),
            delay: transition.in_start(),
            within_scene: transition.within_scene,
        })
    }

    /// How long the show has been running: from the GO into its first scene until it reaches its end, in real time
    /// (pauses count). None before that GO; [`stop`](Self::stop) resets it.
    pub fn show_time(&self, now: Instant) -> Option<Duration> {
        self.show_start.map(|start| self.show_end.unwrap_or(now).duration_since(start))
    }

    /// The show time still counts: the show has started and not reached its end.
    pub fn show_time_running(&self) -> bool {
        self.show_start.is_some() && self.show_end.is_none()
    }

    /// Time left until auto-follow fires, if the current scene has one.
    pub fn auto_follow_remaining(&self, now: Instant) -> Option<Duration> {
        self.auto_follow_at()
            .map(|at| Duration::from_nanos((at - self.virtual_now(now)).max(0) as u64))
    }

    pub fn fade_in(&self) -> Duration {
        self.fade_in
    }

    pub fn fade_out(&self) -> Duration {
        self.fade_out
    }

    // --- internals -----------------------------------------------------------------------------------------------

    fn start_transition(&mut self, now: Instant, target: i64, target_section: usize, times: Times, behaviors: &dyn FadeBehaviors) {
        let v = self.virtual_now(now);
        let current = self.output(now, behaviors);
        let dark_at_go: HashSet<FixtureId> =
            current.iter().filter(|(_, values)| is_dark(values)).map(|(id, _)| *id).collect();
        // a single GO lets the outgoing compositions run on; a GO during a fade freezes everything
        let fade_running = self.transition.is_none();
        // positions stay where they are at GO: an outgoing move stops there, the heads glide on from there
        self.held = positions(&current);
        let from = if fade_running { self.held.clone() } else { current };

        let mut next: Vec<Running> = Vec::new();
        let mut continuing: HashMap<i64, Running> = HashMap::new();
        let mut taken = vec![false; self.running.len()];
        for composition in self.compositions_at_part(target, target_section) {
            let matched = self
                .running
                .iter()
                .enumerate()
                .find(|(i, r)| !taken[*i] && composition.continues(&r.composition))
                .map(|(i, r)| (i, r.clone()));
            let started_at = match matched {
                Some((i, r)) => {
                    taken[i] = true;
                    let started_at = r.started_at;
                    continuing.insert(composition.id, r);
                    started_at
                }
                None => v,
            };
            next.push(Running { composition, started_at });
        }
        let from_running: Vec<Running> = if fade_running {
            self.running
                .iter()
                .enumerate()
                .filter(|(i, r)| !taken[*i] && !matches!(*r.composition.pattern, Pattern::Move(_)))
                .map(|(_, r)| r.clone())
                .collect()
        } else {
            Vec::new()
        };

        let from_scene_id = self.current_scene().map(|s| s.id);
        let within_scene = target == self.position && self.is_scene(target);
        let mut dark = DarkMove::default();
        if times.move_in_dark {
            dark = self.dark_move(&next, &continuing, &dark_at_go, times, v);
            if !dark.fixtures.is_empty() {
                // moves that take a head into the dark start when the heads dim in
                let start = v + nanos(dark.fade_in_start);
                for r in next.iter_mut() {
                    let is_move = matches!(*r.composition.pattern, Pattern::Move(_));
                    let moves_a_head = r.composition.fixture_ids.iter().any(|id| dark.fixtures.contains(id));
                    if !continuing.contains_key(&r.composition.id) && is_move && moves_a_head {
                        r.started_at = start;
                    }
                }
            }
        }
        let incoming: Vec<&Running> = next.iter().filter(|r| !continuing.contains_key(&r.composition.id)).collect();
        let own = OwnFades {
            fade_in: self.own_times(&incoming, |c| c.fade_in, v),
            fade_out: self.own_times(&from_running.iter().collect::<Vec<_>>(), |c| c.fade_out, v),
        };
        let transition = Transition {
            from,
            from_running,
            continuing,
            dark_at_go,
            from_scene_id,
            start: v,
            times,
            within_scene,
            dark,
            own,
        };
        self.stay_start = v + nanos(transition.in_end());
        self.transition = Some(transition);
        self.running = next;
        self.position = target;
        self.section = target_section;
        self.pending_next = None;
        if self.show_start.is_none() && self.is_scene(target) {
            self.show_start = Some(now);
        }
        self.show_end = if self.show_start.is_some() && target == self.scenes.len() as i64 { Some(now) } else { None };
        self.drop_deleted_scene();
    }

    fn own_times(&self, compositions: &[&Running], time_of: impl Fn(&ActiveComposition) -> Option<Duration>, v: VTime) -> HashMap<FixtureId, Duration> {
        let mut result: HashMap<FixtureId, Duration> = HashMap::new();
        for r in compositions {
            let Some(time) = time_of(&r.composition) else { continue };
            let mut fixtures: HashSet<FixtureId> = self.contribution(r, v).keys().copied().collect();
            fixtures.extend(r.composition.fixture_ids.iter().copied());
            for id in fixtures {
                let entry = result.entry(id).or_insert(time);
                *entry = (*entry).max(time);
            }
        }
        result
    }

    /// The heads that point somewhere else in the new light (more than 2 DMX values in pan or tilt from where they
    /// point at GO) and when they dim in: after the dim-out (if any of them is lit) and the travel time, at the
    /// earliest after the delay.
    fn dark_move(
        &self,
        next: &[Running],
        continuing: &HashMap<i64, Running>,
        dark_at_go: &HashSet<FixtureId>,
        times: Times,
        v: VTime,
    ) -> DarkMove {
        let incoming: Vec<Running> = next
            .iter()
            .filter(|r| !continuing.contains_key(&r.composition.id))
            .map(|r| Running { composition: r.composition.clone(), started_at: v })
            .collect();
        let target = positions(&self.look(&self.held, incoming.iter(), v));
        let empty = FixtureValues::default();
        let moving: HashSet<FixtureId> = target
            .iter()
            .filter(|(id, position)| moved(self.held.get(id).unwrap_or(&empty), position))
            .map(|(id, _)| *id)
            .collect();
        if moving.is_empty() {
            return DarkMove::default();
        }
        let any_lit = moving.iter().any(|id| !dark_at_go.contains(id));
        let travel_end = if any_lit { times.dim_out } else { Duration::ZERO } + times.travel;
        DarkMove { fixtures: moving, dim_out: times.dim_out, fade_in_start: travel_end.max(times.delay) }
    }

    /// Removes a scene deleted while on stage once the playback has left it.
    fn drop_deleted_scene(&mut self) {
        let Some(deleted) = self.deleted_on_stage else { return };
        let index = self.index_of(deleted);
        if index == self.position {
            return;
        }
        if index >= 0 {
            self.scenes.remove(index as usize);
        }
        self.compositions.remove(&deleted);
        self.deleted_on_stage = None;
        if index >= 0 && self.position > index {
            self.position -= 1;
        }
    }

    /// Compositions on stage at a position: of the current part for the current scene, else of the start.
    fn compositions_at(&self, index: i64) -> Vec<ActiveComposition> {
        let part = if index == self.position { self.section } else { 0 };
        self.compositions_at_part(index, part)
    }

    fn compositions_at_part(&self, index: i64, part: usize) -> Vec<ActiveComposition> {
        if !self.is_scene(index) {
            return Vec::new();
        }
        let id = self.scenes[index as usize].id;
        if part == 0 {
            return self.compositions.get(&id).cloned().unwrap_or_default();
        }
        self.parts.get(&id).and_then(|p| p.get(part - 1)).cloned().unwrap_or_default()
    }

    /// Number of light markers of the current scene.
    fn section_count(&self) -> usize {
        self.part_count(self.position)
    }

    /// Number of light markers of the scene at a position.
    fn part_count(&self, index: i64) -> usize {
        if !self.is_scene(index) {
            return 0;
        }
        self.parts.get(&self.scenes[index as usize].id).map_or(0, Vec::len)
    }

    /// Static values with the running compositions laid over them.
    fn look<'a>(&self, base: &ValueMap, compositions: impl Iterator<Item = &'a Running>, v: VTime) -> ValueMap {
        let mut result = base.clone();
        for r in compositions {
            r.composition.apply(&mut result, seconds(r, v), self.attributes.as_ref());
        }
        result
    }

    fn contribution(&self, r: &Running, v: VTime) -> ValueMap {
        contribution(&r.composition, seconds(r, v), self.attributes.as_ref())
    }

    fn next_position(&self) -> Option<i64> {
        if self.pending_next.is_some() {
            return self.pending_next;
        }
        if self.position < self.scenes.len() as i64 { Some(self.position + 1) } else { None }
    }

    fn auto_follow_at(&self) -> Option<VTime> {
        let is_last_scene = self.position >= self.scenes.len() as i64 - 1;
        if is_last_scene {
            return None;
        }
        let follow = self.current_scene()?.spec.auto_follow?;
        Some(self.stay_start + nanos(follow))
    }

    fn is_scene(&self, index: i64) -> bool {
        index >= 0 && (index as usize) < self.scenes.len()
    }

    fn index_of(&self, scene_id: SceneId) -> i64 {
        self.scenes.iter().position(|s| s.id == scene_id).map_or(-1, |i| i as i64)
    }

    /// Fade times of the transition to a position: the scene's own, otherwise the project's.
    fn times_into(&self, target: i64) -> Times {
        if !self.is_scene(target) {
            return Times {
                fade_in: self.fade_in,
                fade_out: self.fade_out,
                delay: Duration::ZERO,
                curve: self.fade_curve,
                move_in_dark: false,
                dim_out: self.dim_out,
                travel: self.travel,
            };
        }
        let timing = &self.scenes[target as usize].spec.timing;
        let dark = timing.move_in_dark;
        Times {
            fade_in: timing.fade_in_or(self.fade_in),
            fade_out: timing.fade_out_or(self.fade_out),
            delay: timing.delay,
            curve: timing.curve_or(self.fade_curve),
            move_in_dark: dark.enabled,
            dim_out: dark.dim_out_or(self.dim_out),
            travel: dark.travel_or(self.travel),
        }
    }

    /// Fade times of passing a light marker: the delay of a scene is for the GO into it, a marker changes the light
    /// at once – with the fade times of its part, if it has its own.
    fn marker_times(&self, index: i64, part: usize) -> Times {
        self.times_into(index).without_delay().with(self.part_timing(index, part))
    }

    /// The own fade times of a part of a scene (n = after the n-th light marker of its script); none for its start.
    fn part_timing(&self, index: i64, part: usize) -> SectionTiming {
        if part == 0 || !self.is_scene(index) {
            return SectionTiming::NONE;
        }
        let scene = &self.scenes[index as usize];
        let markers = parse_markers(&scene.spec.script);
        match markers.get(part - 1) {
            Some(marker) => scene.section(&marker.name).timing,
            None => SectionTiming::NONE,
        }
    }

    /// Time since an arbitrary origin that does not advance while paused.
    fn virtual_now(&self, now: Instant) -> VTime {
        let paused = match self.paused_at {
            None => self.paused_total,
            Some(at) => self.paused_total + now.nanos_since(at),
        };
        now.nanos() - paused
    }
}

fn seconds(r: &Running, v: VTime) -> f64 {
    ((v - r.started_at) as f64 / 1e9).max(0.0)
}

/// A head moving in the dark: dims out with its old values, is dark at its new position from the end of the dim-out
/// (old values the new look does not set stay), dims in with the fade-in.
fn in_dark(
    fixture_id: FixtureId,
    old: &FixtureValues,
    target: &FixtureValues,
    elapsed: i64,
    transition: &Transition,
    behaviors: &dyn FadeBehaviors,
) -> FixtureValues {
    let curve = transition.times.curve;
    let dim_out_end = if transition.dark_at_go.contains(&fixture_id) { Duration::ZERO } else { transition.dark.dim_out };
    if elapsed < nanos(dim_out_end) {
        return scaled_intensity(fixture_id, old, curve.level(1.0 - progress(elapsed, dim_out_end)), behaviors);
    }
    let level = curve.level(progress(elapsed - nanos(transition.dark.fade_in_start), transition.fade_in(fixture_id)));
    scaled_intensity(fixture_id, &new_values(fixture_id, old, target, behaviors), level, behaviors)
}

/// The new values over the old ones; intensity only from the new values (dark where they set none).
fn new_values(fixture_id: FixtureId, old: &FixtureValues, target: &FixtureValues, behaviors: &dyn FadeBehaviors) -> FixtureValues {
    let mut result: HashMap<Attribute, f64> = old
        .iter()
        .map(|(a, v)| (a.clone(), if behaviors.of(fixture_id, a) == FadeBehavior::Intensity { 0.0 } else { v }))
        .collect();
    result.extend(target.iter().map(|(a, v)| (a.clone(), v)));
    FixtureValues::clamped(result)
}

/// The values with every intensity attribute (dimmer included) times the level.
fn scaled_intensity(fixture_id: FixtureId, values: &FixtureValues, level: f64, behaviors: &dyn FadeBehaviors) -> FixtureValues {
    let mut result = values.clone().into_map();
    result.entry(Attribute::dimmer()).or_insert(0.0);
    for (attribute, value) in result.iter_mut() {
        if behaviors.of(fixture_id, attribute) == FadeBehavior::Intensity {
            *value *= level;
        }
    }
    FixtureValues::clamped(result)
}

/// Attribute-wise linear blend of two contributions; fixtures only one side has keep their values.
fn blend(from: &ValueMap, to: &ValueMap, progress: f64) -> ValueMap {
    let fixtures: HashSet<FixtureId> = from.keys().chain(to.keys()).copied().collect();
    let empty = FixtureValues::default();
    fixtures
        .into_iter()
        .map(|id| {
            let a = from.get(&id).unwrap_or(&empty);
            let b = to.get(&id).unwrap_or(&empty);
            let mut values = a.clone();
            for (attribute, target) in b.iter() {
                let value = a.get(attribute).map_or(target, |old| old + (target - old) * progress);
                values.set(attribute.clone(), value);
            }
            (id, values)
        })
        .collect()
}

fn moved(from: &FixtureValues, to: &FixtureValues) -> bool {
    to.iter().any(|(attribute, value)| match from.get(attribute) {
        None => true,
        Some(before) => (before - value).abs() > MOVED_DMX / 255.0,
    })
}

/// Only pan and tilt of the given values.
fn positions(values: &ValueMap) -> ValueMap {
    values
        .iter()
        .map(|(id, v)| (*id, v.filter(|a| a.group() == AttributeGroup::Position)))
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::{IntensityMode, SequenceMode, SequenceStep, StepSequence};
    use crate::playback::DefaultBehaviors;
    use crate::scene::{SceneNumber, SceneSpec, SceneTiming};

    fn scene(id: SceneId, number: u32) -> Scene {
        Scene::bare(id, 1, SceneSpec::simple(SceneNumber::of(number), &format!("Scene {number}")).unwrap())
    }

    fn static_look(id: i64, fixture: FixtureId, level: f64) -> ActiveComposition {
        let pattern = Pattern::Steps(StepSequence {
            steps: vec![SequenceStep {
                hold_seconds: 1.0,
                fade_seconds: 0.0,
                values: [(fixture, FixtureValues::of([(Attribute::dimmer(), level)]))].into(),
            }],
            play_mode: SequenceMode::Loop,
            intensity_mode: IntensityMode::Absolute,
        });
        ActiveComposition::simple(id, Some(id), pattern, vec![fixture], 1.0, 1.0, false)
    }

    fn at(ms: i64) -> Instant {
        Instant::from_millis(ms)
    }

    fn dimmer(values: &ValueMap, fixture: FixtureId) -> f64 {
        values.get(&fixture).and_then(|v| v.get(&Attribute::dimmer())).unwrap_or(0.0)
    }

    fn playback() -> Playback {
        let compositions: HashMap<SceneId, Vec<ActiveComposition>> =
            [(10, vec![static_look(1, 1, 1.0)]), (20, vec![static_look(2, 2, 1.0)])].into();
        Playback::new(vec![scene(10, 1), scene(20, 2)], compositions, Duration::from_secs(2), Duration::from_secs(4))
    }

    #[test]
    fn go_fades_in_and_out_in_parallel() {
        let mut p = playback();
        assert!(p.go(at(0), &DefaultBehaviors));
        assert!((dimmer(&p.output(at(1000), &DefaultBehaviors), 1) - 0.5).abs() < 1e-9);
        p.tick(at(2500), &DefaultBehaviors);
        assert_eq!(dimmer(&p.output(at(2500), &DefaultBehaviors), 1), 1.0);
        p.go(at(3000), &DefaultBehaviors);
        let mid = p.output(at(4000), &DefaultBehaviors);
        assert!((dimmer(&mid, 1) - 0.75).abs() < 1e-9);
        assert!((dimmer(&mid, 2) - 0.5).abs() < 1e-9);
        assert_eq!(p.current_scene().unwrap().id, 20);
    }

    #[test]
    fn pause_freezes_the_fade() {
        let mut p = playback();
        p.go(at(0), &DefaultBehaviors);
        p.toggle_pause(at(1000));
        assert!((dimmer(&p.output(at(5000), &DefaultBehaviors), 1) - 0.5).abs() < 1e-9);
        p.toggle_pause(at(5000));
        assert!((dimmer(&p.output(at(5500), &DefaultBehaviors), 1) - 0.75).abs() < 1e-9);
    }

    #[test]
    fn double_go_does_not_jump() {
        let mut p = playback();
        p.go(at(0), &DefaultBehaviors);
        let before = dimmer(&p.output(at(1000), &DefaultBehaviors), 1);
        p.go(at(1000), &DefaultBehaviors);
        let after = dimmer(&p.output(at(1000), &DefaultBehaviors), 1);
        assert!((before - after).abs() < 1e-9);
    }

    #[test]
    fn end_of_show_and_auto_follow() {
        let mut scenes = vec![scene(10, 1), scene(20, 2)];
        scenes[0].spec = SceneSpec::new(SceneNumber::of(1), "A", None, Some(Duration::from_secs(1)), SceneTiming::default(), "").unwrap();
        let mut p = Playback::new(scenes, HashMap::new(), Duration::ZERO, Duration::ZERO);
        p.go(at(0), &DefaultBehaviors);
        assert_eq!(p.auto_follow_remaining(at(500)), Some(Duration::from_millis(500)));
        assert!(p.tick(at(1000), &DefaultBehaviors));
        assert_eq!(p.position(), 1);
        assert!(p.next_is_end());
        p.go(at(2000), &DefaultBehaviors);
        assert_eq!(p.position(), 2);
        assert!(!p.go(at(3000), &DefaultBehaviors));
        assert_eq!(p.show_time(at(9000)), Some(Duration::from_secs(2)));
    }

    #[test]
    fn deleted_scene_stays_until_the_next_go() {
        let mut p = playback();
        p.go(at(0), &DefaultBehaviors);
        p.reload(vec![scene(20, 2)], HashMap::new(), Duration::ZERO, Duration::ZERO, at(100));
        assert_eq!(p.current_scene().unwrap().id, 10);
        p.go(at(200), &DefaultBehaviors);
        assert_eq!(p.current_scene().unwrap().id, 20);
        assert_eq!(p.scene_count(), 1);
    }
}
