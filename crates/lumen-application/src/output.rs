//! The DMX output of the active project: output layers, the programmer, grand master, operating mode and the render
//! loop that sends frames at a fixed rate.

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::Duration;

use lumen_domain::library::{Attribute, Mode};
use lumen_domain::look::Look;
use lumen_domain::output::{
    merge_layers, render, spread_head_dimmers, DmxFrame, FixtureValues, LayerOutput, MasterState, OperatingMode,
    PresetRefs, Programmer, RenderFixture, ValueMap,
};
use lumen_domain::preset::Preset;
use lumen_domain::project::{FixtureId, PositionLimits, Universe};
use lumen_domain::time::{Clock, Instant};

use crate::events::{StateEvents, StateTopic};
use crate::library::FixtureLibrary;
use crate::project::Projects;
use crate::store::Db;
use crate::{AppError, AppResult};

pub const PROGRAMMER_PRIORITY: i32 = 100;

/// Totals of an output since start, for the health display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counters {
    /// whether packets are sent into the network at all
    pub active: bool,
    /// packets handed to the network
    pub packets_sent: u64,
    /// packets that could not be sent
    pub send_errors: u64,
}

/// Sends DMX frames to the outside world, e.g. via Art-Net. Called from the render loop for every patched universe
/// on every tick; implementations must not block for long.
pub trait DmxOutput: Send + Sync {
    fn send(&self, universe: &Universe, frame: &DmxFrame);
    fn counters(&self) -> Counters {
        Counters::default()
    }
}

/// Sends nothing.
pub struct NoOutput;

impl DmxOutput for NoOutput {
    fn send(&self, _: &Universe, _: &DmxFrame) {}
}

/// Hands every frame to several outputs, e.g. Art-Net and sACN; each one sends only the universes of its protocol.
pub struct CombinedOutput(pub Vec<Arc<dyn DmxOutput>>);

impl DmxOutput for CombinedOutput {
    fn send(&self, universe: &Universe, frame: &DmxFrame) {
        for output in &self.0 {
            output.send(universe, frame);
        }
    }

    fn counters(&self) -> Counters {
        self.0.iter().map(|o| o.counters()).fold(Counters::default(), |sum, c| Counters {
            active: sum.active || c.active,
            packets_sent: sum.packets_sent + c.packets_sent,
            send_errors: sum.send_errors + c.send_errors,
        })
    }
}

/// Contributes an output layer on every render tick, e.g. the scene playback.
pub trait OutputLayerSource: Send + Sync {
    /// `modes`: modes of the patched fixtures of the active project.
    fn layer(&self, now: Instant, modes: &HashMap<FixtureId, Mode>) -> LayerOutput;
    /// Whether the layer is part of the output in this operating mode.
    fn active_in(&self, _mode: OperatingMode) -> bool {
        true
    }
}

/// The patch of the active project, as the output needs it.
#[derive(Default)]
pub struct ActivePatch {
    pub project_id: Option<i64>,
    pub universes: Vec<Universe>,
    pub fixtures: Vec<RenderFixture>,
    pub by_id: HashMap<FixtureId, usize>,
    pub limits: HashMap<FixtureId, PositionLimits>,
    pub modes: HashMap<FixtureId, Mode>,
}

impl ActivePatch {
    fn new(project_id: Option<i64>, universes: Vec<Universe>, fixtures: Vec<RenderFixture>) -> Self {
        let by_id = fixtures.iter().enumerate().map(|(i, f)| (f.fixture_id, i)).collect();
        let limits = fixtures.iter().filter_map(|f| f.limits.map(|l| (f.fixture_id, l))).collect();
        let modes = fixtures.iter().map(|f| (f.fixture_id, f.mode.clone())).collect();
        Self { project_id, universes, fixtures, by_id, limits, modes }
    }

    pub fn fixture(&self, fixture_id: FixtureId) -> Option<&RenderFixture> {
        self.by_id.get(&fixture_id).map(|i| &self.fixtures[*i])
    }
}

/// What a tick sent.
#[derive(Default)]
struct Rendered {
    patch: Arc<ActivePatch>,
    /// merged attribute values before the grand master
    values: ValueMap,
    frames: HashMap<i64, DmxFrame>,
}

/// Computes the DMX output of the active project from all output layers and sends it on every tick.
pub struct OutputEngine {
    projects: Projects,
    library: Arc<FixtureLibrary>,
    output: Arc<dyn DmxOutput>,
    events: Arc<StateEvents>,
    clock: Arc<dyn Clock>,
    layers: RwLock<Vec<Arc<dyn OutputLayerSource>>>,
    patch: RwLock<Arc<ActivePatch>>,
    programmer: Mutex<Programmer>,
    master: Mutex<MasterState>,
    mode: Mutex<OperatingMode>,
    last_sent: RwLock<Arc<Rendered>>,
}

impl OutputEngine {
    pub fn new(
        projects: Projects,
        library: Arc<FixtureLibrary>,
        output: Arc<dyn DmxOutput>,
        events: Arc<StateEvents>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            projects,
            library,
            output,
            events,
            clock,
            layers: RwLock::new(Vec::new()),
            patch: RwLock::new(Arc::new(ActivePatch::default())),
            programmer: Mutex::new(Programmer::default()),
            master: Mutex::new(MasterState::FULL),
            mode: Mutex::new(OperatingMode::Setup),
            last_sent: RwLock::new(Arc::new(Rendered::default())),
        }
    }

    /// Adds a layer below the programmer, e.g. the scene playback.
    pub fn add_layer_source(&self, source: Arc<dyn OutputLayerSource>) {
        self.layers.write().unwrap_or_else(|e| e.into_inner()).push(source);
    }

    pub fn output(&self) -> &Arc<dyn DmxOutput> {
        &self.output
    }

    pub fn patch(&self) -> Arc<ActivePatch> {
        self.patch.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn programmer(&self) -> std::sync::MutexGuard<'_, Programmer> {
        self.programmer.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Reloads the patch of the active project. Switching projects clears the programmer.
    pub fn patch_changed(&self) {
        let loaded = match self.projects.active() {
            Ok(Some(project)) => self.load(project.id).unwrap_or_else(|e| {
                log::error!("The patch of project {} could not be loaded: {e}", project.id);
                ActivePatch::default()
            }),
            Ok(None) => ActivePatch::default(),
            Err(e) => {
                log::error!("The active project could not be loaded: {e}");
                ActivePatch::default()
            }
        };
        let loaded = Arc::new(loaded);
        let previous = std::mem::replace(&mut *self.patch.write().unwrap_or_else(|e| e.into_inner()), loaded.clone());
        if previous.project_id != loaded.project_id {
            *self.programmer() = Programmer::default();
            self.events.publish(StateTopic::Programmer);
        }
        self.events.publish(StateTopic::Projects);
        self.events.publish(StateTopic::Patch);
        self.events.publish(StateTopic::Scenes);
    }

    fn load(&self, project_id: i64) -> AppResult<ActivePatch> {
        let universes = self.projects.universes(project_id)?;
        let fixtures = self
            .projects
            .fixtures(project_id)?
            .into_iter()
            .filter_map(|fixture| {
                let fixture_type = self.library.fixture_type(&fixture.spec.fixture_type_id)?;
                let mode = fixture_type.mode(&fixture.spec.mode_name)?.clone();
                Some(RenderFixture {
                    fixture_id: fixture.id,
                    universe_id: fixture.spec.universe_id,
                    address: fixture.spec.address,
                    mode,
                    limits: fixture.spec.limits,
                })
            })
            .collect();
        Ok(ActivePatch::new(Some(project_id), universes, fixtures))
    }

    /// Number of universes of the active project.
    pub fn universe_count(&self) -> usize {
        self.patch().universes.len()
    }

    /// Renders all universes of the active project and sends them. Called by the render loop.
    pub fn tick(&self) {
        let current = self.patch();
        let rendered = self.render(current);
        for universe in &rendered.patch.universes {
            if let Some(frame) = rendered.frames.get(&universe.id) {
                self.output.send(universe, frame);
            }
        }
        *self.last_sent.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(rendered);
    }

    fn render(&self, current: Arc<ActivePatch>) -> Rendered {
        let now = self.clock.now();
        let mode = self.mode();
        let sources = self.layers.read().unwrap_or_else(|e| e.into_inner()).clone();
        let layers: Vec<LayerOutput> =
            sources.iter().filter(|s| s.active_in(mode)).map(|s| s.layer(now, &current.modes)).collect();
        // the limits of pan and tilt hold for the show; the programmer can reach every point (setting up)
        let show = PositionLimits::apply_all(&merge_layers(&layers), &current.limits);
        let programmer = self.programmer().as_layer(PROGRAMMER_PRIORITY);
        let values = merge_layers(&[LayerOutput { priority: 0, fixtures: show }, programmer]);
        let universe_ids: Vec<i64> = current.universes.iter().map(|u| u.id).collect();
        let level = self.master().effective_level();
        let frames = render(&universe_ids, &current.fixtures, &values, level);
        Rendered { patch: current, values, frames }
    }

    // --- Output ----------------------------------------------------------------------------------------------

    /// Current frame of the universe with the given number in the active project.
    pub fn frame(&self, universe_number: u32) -> AppResult<DmxFrame> {
        let current = self.patch();
        let universe = current.universes.iter().find(|u| u.spec.number == universe_number).ok_or_else(|| {
            AppError::not_found(format!("Universe {universe_number} does not exist in the active project"))
        })?;
        let id = universe.id;
        Ok(self.render(current).frames.remove(&id).unwrap_or_else(DmxFrame::black))
    }

    /// Attribute values per fixture as sent in the last frame, before the grand master.
    pub fn output_values(&self) -> ValueMap {
        self.last_sent.read().unwrap_or_else(|e| e.into_inner()).values.clone()
    }

    /// The frame sent last for the universe with the given number; `None` before the first frame.
    pub fn last_frame(&self, universe_number: u32) -> Option<DmxFrame> {
        let rendered = self.last_sent.read().unwrap_or_else(|e| e.into_inner()).clone();
        let universe = rendered.patch.universes.iter().find(|u| u.spec.number == universe_number)?;
        rendered.frames.get(&universe.id).cloned()
    }

    // --- Programmer ------------------------------------------------------------------------------------------

    /// Programmer values per fixture id.
    pub fn programmer_values(&self) -> ValueMap {
        self.programmer().fixtures().clone()
    }

    /// Presets the programmer values come from.
    pub fn programmer_presets(&self) -> PresetRefs {
        self.programmer().presets().clone()
    }

    /// Values and presets of the programmer, without fixtures that have no values.
    pub fn programmer_look(&self) -> Look {
        let programmer = self.programmer();
        let values: ValueMap =
            programmer.fixtures().iter().filter(|(_, v)| !v.is_empty()).map(|(id, v)| (*id, v.clone())).collect();
        Look::new(values, programmer.presets().clone())
    }

    /// Sets attribute values of a fixture of the active project; other attributes keep their values. Returns the
    /// resulting programmer values of the fixture.
    pub fn set_values(&self, fixture_id: FixtureId, values: &FixtureValues) -> AppResult<FixtureValues> {
        self.require_setup_mode()?;
        let patch = self.patch();
        let fixture = require_fixture(&patch, fixture_id)?;
        let allowed = fixture.mode.attributes();
        let mut unknown: Vec<String> =
            values.attributes().filter(|a| !allowed.contains(a)).map(Attribute::id).collect();
        if !unknown.is_empty() {
            unknown.sort();
            let available: Vec<String> = allowed.iter().map(Attribute::id).collect();
            return Err(AppError::invalid(format!(
                "Fixture {fixture_id} has no attributes [{}] (available: [{}])",
                unknown.join(", "),
                available.join(", ")
            )));
        }
        let kept = spread_head_dimmers(&fixture.mode, values);
        let result = {
            let mut programmer = self.programmer();
            *programmer = programmer.with(fixture_id, &kept);
            programmer.values(fixture_id)
        };
        self.events.publish(StateTopic::Programmer);
        Ok(result)
    }

    /// Sets values for several fixtures at once. Each fixture only receives the attributes it has; an attribute
    /// that none of the fixtures has is an error. Returns the resulting programmer values of the fixtures.
    pub fn set_selection_values(&self, fixture_ids: &[FixtureId], values: &FixtureValues) -> AppResult<ValueMap> {
        self.require_setup_mode()?;
        let patch = self.patch();
        let mut seen = BTreeSet::new();
        let mut targets = Vec::new();
        for id in fixture_ids {
            if seen.insert(*id) {
                targets.push(require_fixture(&patch, *id)?);
            }
        }
        let mut per_fixture = Vec::new();
        let mut used = BTreeSet::new();
        for fixture in &targets {
            let allowed = fixture.mode.attributes();
            let supported = values.filter(|a| allowed.contains(a));
            used.extend(supported.attributes().map(Attribute::id));
            per_fixture.push((fixture.fixture_id, spread_head_dimmers(&fixture.mode, &supported)));
        }
        let mut unused: Vec<String> = values.attributes().map(Attribute::id).filter(|id| !used.contains(id)).collect();
        if !unused.is_empty() && !targets.is_empty() {
            unused.sort();
            return Err(AppError::invalid(format!("None of the fixtures has the attributes [{}]", unused.join(", "))));
        }
        let result = {
            let mut programmer = self.programmer();
            for (id, values) in &per_fixture {
                *programmer = programmer.with(*id, values);
            }
            per_fixture.iter().map(|(id, _)| (*id, programmer.values(*id))).collect()
        };
        self.events.publish(StateTopic::Programmer);
        Ok(result)
    }

    /// Like [`set_selection_values`](Self::set_selection_values) for all members of a group of the active project.
    pub fn set_group_values(&self, group_id: i64, values: &FixtureValues) -> AppResult<ValueMap> {
        let patch = self.patch();
        let group = match (self.projects.db().find::<lumen_domain::project::Group>(group_id)?, patch.project_id) {
            (Some(group), Some(project)) if group.project_id == project => group,
            _ => return Err(AppError::not_found(format!("Group {group_id} does not exist in the active project"))),
        };
        let members: Vec<FixtureId> =
            group.spec.fixture_ids.iter().copied().filter(|id| patch.fixture(*id).is_some()).collect();
        self.set_selection_values(&members, values)
    }

    /// Replaces the whole programmer, keeping the preset references. Fixtures that are not patched and attributes a
    /// fixture does not have are skipped.
    pub fn load_look(&self, look: &Look) -> AppResult<()> {
        self.require_setup_mode()?;
        let patch = self.patch();
        let loaded: ValueMap = look
            .values
            .iter()
            .filter_map(|(id, values)| patch.fixture(*id).map(|f| (*id, supported(f, values))))
            .collect();
        *self.programmer() = Programmer::new(loaded, look.presets.clone());
        self.events.publish(StateTopic::Programmer);
        Ok(())
    }

    /// Sets the values of a preset on fixtures of the active project and remembers that they come from it.
    pub fn apply_preset(&self, fixture_ids: &[FixtureId], preset: &Preset) -> AppResult<()> {
        self.require_setup_mode()?;
        let patch = self.patch();
        let mut targets = Vec::new();
        for id in fixture_ids {
            targets.push(require_fixture(&patch, *id)?);
        }
        {
            let mut programmer = self.programmer();
            for fixture in targets {
                if let Some(values) = preset.values.get(&fixture.fixture_id) {
                    *programmer = programmer.with_preset(
                        fixture.fixture_id,
                        &supported(fixture, values),
                        preset.spec.group,
                        preset.id,
                    );
                }
            }
        }
        self.events.publish(StateTopic::Programmer);
        Ok(())
    }

    /// Fixtures in the programmer that refer to the preset take its new values.
    pub fn preset_changed(&self, preset: &Preset) {
        let used = {
            let mut programmer = self.programmer();
            let used = !programmer.presets().fixtures_using(preset.id).is_empty();
            let look = Look::new(programmer.fixtures().clone(), programmer.presets().clone()).with_preset(preset);
            *programmer = Programmer::new(look.values, look.presets);
            used
        };
        if used {
            self.events.publish(StateTopic::Programmer);
        }
    }

    /// Fixtures in the programmer keep their values but no longer refer to the preset.
    pub fn preset_deleted(&self, preset_id: i64) {
        let used = {
            let mut programmer = self.programmer();
            let used = !programmer.presets().fixtures_using(preset_id).is_empty();
            *programmer = Programmer::new(programmer.fixtures().clone(), programmer.presets().without_preset(preset_id));
            used
        };
        if used {
            self.events.publish(StateTopic::Programmer);
        }
    }

    pub fn clear_fixtures(&self, fixture_ids: &[FixtureId]) -> AppResult<()> {
        let patch = self.patch();
        for id in fixture_ids {
            require_fixture(&patch, *id)?;
        }
        {
            let mut programmer = self.programmer();
            for id in fixture_ids {
                *programmer = programmer.without(*id);
            }
        }
        self.events.publish(StateTopic::Programmer);
        Ok(())
    }

    pub fn clear(&self) {
        *self.programmer() = Programmer::default();
        self.events.publish(StateTopic::Programmer);
    }

    fn require_setup_mode(&self) -> AppResult<()> {
        let mode = self.mode();
        if mode != OperatingMode::Setup {
            return Err(AppError::conflict(format!("The programmer is locked in {} mode", mode.id())));
        }
        Ok(())
    }

    // --- Mode ------------------------------------------------------------------------------------------------

    pub fn mode(&self) -> OperatingMode {
        *self.mode.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Show and party mode are only entered from setup mode, never directly from each other.
    pub fn set_mode(&self, new_mode: OperatingMode) -> AppResult<OperatingMode> {
        let previous = {
            let mut mode = self.mode.lock().unwrap_or_else(|e| e.into_inner());
            let previous = *mode;
            let allowed = previous == new_mode || previous == OperatingMode::Setup || new_mode == OperatingMode::Setup;
            if !allowed {
                return Err(AppError::conflict(format!(
                    "Switch from {} mode to {} mode through setup mode",
                    previous.id(),
                    new_mode.id()
                )));
            }
            *mode = new_mode;
            previous
        };
        if previous != new_mode {
            if new_mode != OperatingMode::Setup {
                *self.programmer() = Programmer::default();
                self.events.publish(StateTopic::Programmer);
            }
            self.events.publish(StateTopic::Mode);
        }
        Ok(new_mode)
    }

    // --- Master ----------------------------------------------------------------------------------------------

    pub fn master(&self) -> MasterState {
        *self.master.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_master_level(&self, level: f64) -> AppResult<MasterState> {
        let result = {
            let mut master = self.master.lock().unwrap_or_else(|e| e.into_inner());
            *master = MasterState::new(level, master.blackout)?;
            *master
        };
        self.events.publish(StateTopic::Output);
        Ok(result)
    }

    pub fn set_blackout(&self, active: bool) -> MasterState {
        let result = {
            let mut master = self.master.lock().unwrap_or_else(|e| e.into_inner());
            master.blackout = active;
            *master
        };
        self.events.publish(StateTopic::Output);
        result
    }
}

fn require_fixture(patch: &ActivePatch, fixture_id: FixtureId) -> AppResult<&RenderFixture> {
    patch.fixture(fixture_id).ok_or_else(|| {
        AppError::not_found(format!(
            "Fixture {fixture_id} is not patched in the active project (or its fixture type is missing in the library)"
        ))
    })
}

/// Only the values of attributes the fixture has, a dimmer pack's dimmer spread to its channels.
fn supported(fixture: &RenderFixture, values: &FixtureValues) -> FixtureValues {
    let allowed = fixture.mode.attributes();
    spread_head_dimmers(&fixture.mode, &values.filter(|a| allowed.contains(a)))
}

/// Key under which the operating mode is saved, so a server that restarts during a performance comes back in show
/// mode with the programmer locked.
const MODE_KEY: &str = "operating_mode";

/// Restores the saved operating mode and saves every change.
pub fn keep_operating_mode(engine: &Arc<OutputEngine>, db: &Db, events: &StateEvents) {
    match db.setting(MODE_KEY) {
        Ok(Some(saved)) => match OperatingMode::parse(&saved.to_lowercase()) {
            Some(mode) => {
                if let Err(e) = engine.set_mode(mode) {
                    log::warn!("Saved operating mode not restored: {e}");
                }
            }
            None => log::warn!("Ignoring unknown saved operating mode '{saved}'"),
        },
        Ok(None) => {}
        Err(e) => log::warn!("Saved operating mode could not be read: {e}"),
    }
    let engine = Arc::downgrade(engine);
    let db = db.clone();
    events.subscribe(move |topic| {
        if topic == StateTopic::Mode
            && let Some(engine) = engine.upgrade()
            && let Err(e) = db.put_setting(MODE_KEY, Some(&engine.mode().id().to_uppercase()))
        {
            log::warn!("Operating mode could not be saved: {e}");
        }
    });
}

/// Statistics of the render loop.
#[derive(Debug, Clone)]
pub struct RenderStats {
    pub running: bool,
    pub rate_hz: u32,
    /// completed ticks since start
    pub ticks: u64,
    /// failed ticks since start
    pub errors: u64,
    pub last_error: Option<String>,
    /// time since the last tick completed
    pub last_tick_age: Duration,
    /// how often a stalled loop was restarted
    pub restarts: u32,
}

struct LoopShared {
    ticks: AtomicU64,
    errors: AtomicU64,
    last_tick_nanos: AtomicI64,
    last_error: Mutex<Option<String>>,
    last_error_log: AtomicI64,
}

/// Calls a tick at a fixed rate on a dedicated thread. A panicking tick is counted and logged and does not stop the
/// loop – the light must keep running. If a tick hangs, [`restart_if_stalled`](Self::restart_if_stalled) starts a
/// new thread.
pub struct RenderLoop {
    tick: Arc<dyn Fn() + Send + Sync>,
    rate_hz: u32,
    shared: Arc<LoopShared>,
    state: Mutex<LoopState>,
}

#[derive(Default)]
struct LoopState {
    stop: Option<Arc<AtomicBool>>,
    thread: Option<JoinHandle<()>>,
    restarts: u32,
}

fn monotonic_nanos() -> i64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_nanos() as i64
}

impl RenderLoop {
    pub fn new(tick: Arc<dyn Fn() + Send + Sync>, rate_hz: u32) -> AppResult<Self> {
        if !(1..=44).contains(&rate_hz) {
            return Err(AppError::invalid(format!("rateHz must be between 1 and 44, was {rate_hz}")));
        }
        Ok(Self {
            tick,
            rate_hz,
            shared: Arc::new(LoopShared {
                ticks: AtomicU64::new(0),
                errors: AtomicU64::new(0),
                last_tick_nanos: AtomicI64::new(monotonic_nanos()),
                last_error: Mutex::new(None),
                last_error_log: AtomicI64::new(i64::MIN / 2),
            }),
            state: Mutex::new(LoopState::default()),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, LoopState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn start(&self) {
        let mut state = self.state();
        if state.stop.is_some() {
            return;
        }
        self.shared.last_tick_nanos.store(monotonic_nanos(), Ordering::SeqCst);
        let stop = Arc::new(AtomicBool::new(false));
        let period = Duration::from_nanos(1_000_000_000 / u64::from(self.rate_hz));
        let tick = self.tick.clone();
        let shared = self.shared.clone();
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("lumen-render-loop".into())
            .spawn(move || {
                let mut next = std::time::Instant::now();
                while !stopped.load(Ordering::SeqCst) {
                    safe_tick(&tick, &shared);
                    next += period;
                    let now = std::time::Instant::now();
                    if next > now {
                        std::thread::sleep(next - now);
                    } else {
                        next = now; // behind: do not try to catch up with a burst of ticks
                    }
                }
            })
            .expect("render thread could not be started");
        state.stop = Some(stop);
        state.thread = Some(thread);
    }

    /// Replaces the render thread if no tick has completed for the given time. Returns whether it restarted.
    pub fn restart_if_stalled(&self, max_age: Duration) -> bool {
        {
            let mut state = self.state();
            let age = monotonic_nanos() - self.shared.last_tick_nanos.load(Ordering::SeqCst);
            if state.stop.is_none() || age < max_age.as_nanos() as i64 {
                return false;
            }
            log::error!("Render loop stalled for more than {} ms, restarting it", max_age.as_millis());
            if let Some(stop) = state.stop.take() {
                stop.store(true, Ordering::SeqCst);
            }
            state.thread = None; // the hanging thread is left behind; it ends when its tick returns
            state.restarts += 1;
        }
        self.start();
        true
    }

    pub fn stats(&self) -> RenderStats {
        let state = self.state();
        RenderStats {
            running: state.stop.is_some(),
            rate_hz: self.rate_hz,
            ticks: self.shared.ticks.load(Ordering::SeqCst),
            errors: self.shared.errors.load(Ordering::SeqCst),
            last_error: self.shared.last_error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
            last_tick_age: Duration::from_nanos(
                (monotonic_nanos() - self.shared.last_tick_nanos.load(Ordering::SeqCst)).max(0) as u64,
            ),
            restarts: state.restarts,
        }
    }

    pub fn stop(&self) {
        let (stop, thread) = {
            let mut state = self.state();
            (state.stop.take(), state.thread.take())
        };
        if let Some(stop) = stop {
            stop.store(true, Ordering::SeqCst);
        }
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

impl Drop for RenderLoop {
    fn drop(&mut self) {
        self.stop();
    }
}

fn safe_tick(tick: &Arc<dyn Fn() + Send + Sync>, shared: &LoopShared) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| tick()));
    if let Err(panic) = result {
        shared.errors.fetch_add(1, Ordering::SeqCst);
        let message = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "panic".into());
        let now = monotonic_nanos();
        if now - shared.last_error_log.load(Ordering::SeqCst) > 10_000_000_000 {
            shared.last_error_log.store(now, Ordering::SeqCst);
            log::error!("Render tick failed, keeping the loop alive: {message}");
        }
        *shared.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(message);
    }
    shared.ticks.fetch_add(1, Ordering::SeqCst);
    shared.last_tick_nanos.store(monotonic_nanos(), Ordering::SeqCst);
}
