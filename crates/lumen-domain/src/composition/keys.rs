use std::collections::HashMap;
use std::time::Duration;

use super::{contribution, mix, ActiveComposition, FixtureAttributes, KeyMode};
use crate::output::ValueMap;
use crate::time::Instant;

/// A key of the current scene, ready to play.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayableKey {
    pub slot: u32,
    pub mode: KeyMode,
    pub fade: Duration,
    pub name: String,
    pub composition: ActiveComposition,
}

impl PlayableKey {
    fn composition_id(&self) -> i64 {
        self.composition.id
    }
}

/// A key of the current scene and its state.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyStatus {
    pub slot: u32,
    pub name: String,
    pub mode: KeyMode,
    /// target state (fading in or on)
    pub on: bool,
    /// current fade level 0–1
    pub level: f64,
}

#[derive(Debug, Clone)]
struct State {
    /// the key it plays (the last one, if the scene with the key has left the stage)
    key: PlayableKey,
    /// fading towards 1 (true) or 0 (false)
    on: bool,
    /// level when the direction last changed
    from_level: f64,
    /// when the direction last changed
    changed_at: Instant,
    /// when the composition started (phase)
    started_at: Instant,
    /// the end of the fade was already reported
    reported: bool,
}

impl State {
    /// A full fade takes the key's fade time; starting part-way takes proportionally less.
    fn level(&self, now: Instant) -> f64 {
        let target = if self.on { 1.0 } else { 0.0 };
        if self.key.fade.is_zero() {
            return target;
        }
        let progress = now.nanos_since(self.changed_at) as f64 / self.key.fade.as_nanos() as f64;
        let level = if self.on { self.from_level + progress } else { self.from_level - progress };
        level.clamp(0.0, 1.0)
    }

    fn fading(&self, now: Instant) -> bool {
        let level = self.level(now);
        if self.on { level < 1.0 } else { level > 0.0 }
    }

    fn switched_off(&self, now: Instant) -> State {
        State { on: false, from_level: self.level(now), changed_at: now, reported: false, ..self.clone() }
    }

    fn with_key(&self, key: PlayableKey, now: Instant) -> State {
        State { from_level: self.level(now), changed_at: now, key, ..self.clone() }
    }
}

/// The extra keys while the show runs: the keys of the scene on stage, which are on, their fades, and their
/// compositions laid over the playback with the same rules as in a scene. Keys run on the real clock: pausing the
/// playback does not stop them.
///
/// When the scene changes, a key that is on stays on if its composition is on a key of the new scene too (also under
/// another number); otherwise it fades out with its fade time.
#[derive(Debug, Clone, Default)]
pub struct ExtraKeys {
    /// keys of the current scene by slot
    keys: HashMap<u32, PlayableKey>,
    /// keys that are on or fading, by composition id
    states: HashMap<i64, State>,
}

impl ExtraKeys {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the keys of the scene now on stage. Keys whose composition is on a key of this scene keep running (with
    /// the new key's settings); all others fade out.
    pub fn configure(&mut self, new_keys: Vec<PlayableKey>, now: Instant) {
        let by_composition: HashMap<i64, PlayableKey> =
            new_keys.iter().map(|k| (k.composition_id(), k.clone())).collect();
        self.keys = new_keys.into_iter().map(|k| (k.slot, k)).collect();
        for (composition_id, state) in self.states.iter_mut() {
            if let Some(key) = by_composition.get(composition_id) {
                // the level at this moment stays, only the fade time of the new key applies from now on
                *state = state.with_key(key.clone(), now);
            } else if state.on {
                *state = state.switched_off(now);
            }
        }
    }

    /// Toggle: switches on or off. Flash: switches on until [`release`](Self::release). Slots without a key do
    /// nothing.
    pub fn press(&mut self, slot: u32, now: Instant) -> bool {
        let Some(key) = self.keys.get(&slot).cloned() else {
            return false;
        };
        let id = key.composition_id();
        match self.states.get(&id) {
            Some(state) if key.mode == KeyMode::Toggle && state.on => {
                let off = state.switched_off(now);
                self.states.insert(id, off);
            }
            existing => {
                // a key switched on again while fading out keeps its phase
                let from_level = existing.map_or(0.0, |s| s.level(now));
                let started_at = existing.map_or(now, |s| s.started_at);
                self.states.insert(id, State { key, on: true, from_level, changed_at: now, started_at, reported: false });
            }
        }
        true
    }

    /// Releasing a flash key switches it off; toggles ignore it.
    pub fn release(&mut self, slot: u32, now: Instant) -> bool {
        let Some(key) = self.keys.get(&slot) else { return false };
        if key.mode != KeyMode::Flash {
            return false;
        }
        match self.states.get_mut(&key.composition_id()) {
            Some(state) if state.on => {
                *state = state.switched_off(now);
                true
            }
            _ => false,
        }
    }

    /// Fades every key out, e.g. at the end of the show.
    pub fn all_off(&mut self, now: Instant) {
        for state in self.states.values_mut() {
            if state.on {
                *state = state.switched_off(now);
            }
        }
    }

    /// Forgets keys that have faded out completely. Returns whether a fade ended (for notifying clients).
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut changed = false;
        self.states.retain(|_, state| {
            if !state.on && state.level(now) <= 0.0 {
                changed = true;
                return false;
            }
            if !state.fading(now) && !state.reported {
                state.reported = true;
                changed = true;
            }
            true
        });
        changed
    }

    /// Lays the active keys over the look (in slot order: a higher key wins on the same attribute).
    pub fn apply(&self, look: &mut ValueMap, now: Instant, attributes: &dyn FixtureAttributes) {
        let mut active: Vec<&State> = self.states.values().collect();
        active.sort_by_key(|s| s.key.slot);
        for state in active {
            let level = state.level(now);
            if level <= 0.0 {
                continue;
            }
            let composition = &state.key.composition;
            let seconds = now.seconds_since(state.started_at).max(0.0);
            let values = contribution(composition, seconds, attributes);
            mix(look, &values, &composition.pattern, composition.level * level, attributes);
        }
    }

    /// The keys of the current scene, in slot order.
    pub fn status(&self, now: Instant) -> Vec<KeyStatus> {
        let mut keys: Vec<&PlayableKey> = self.keys.values().collect();
        keys.sort_by_key(|k| k.slot);
        keys.into_iter()
            .map(|key| {
                let state = self.states.get(&key.composition_id());
                KeyStatus {
                    slot: key.slot,
                    name: key.name.clone(),
                    mode: key.mode,
                    on: state.is_some_and(|s| s.on),
                    level: state.map_or(0.0, |s| s.level(now)),
                }
            })
            .collect()
    }

    /// Current fade level of the key on a slot of the current scene, 0 if it is off.
    pub fn level(&self, slot: u32, now: Instant) -> f64 {
        self.keys
            .get(&slot)
            .and_then(|key| self.states.get(&key.composition_id()))
            .map_or(0.0, |s| s.level(now))
    }

    /// Slots of the current scene whose key is on.
    pub fn active_slots(&self) -> Vec<u32> {
        let mut slots: Vec<u32> = self
            .keys
            .values()
            .filter(|key| self.states.get(&key.composition_id()).is_some_and(|s| s.on))
            .map(|key| key.slot)
            .collect();
        slots.sort_unstable();
        slots
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::{AllAttributes, Pattern, Wave, WaveShape};
    use crate::library::Attribute;

    fn key(slot: u32, mode: KeyMode, fade_ms: u64, composition: i64) -> PlayableKey {
        let wave = Pattern::Wave(Wave::new(WaveShape::Square, 100.0, 1.0, 1.0, 0.0).unwrap());
        PlayableKey {
            slot,
            mode,
            fade: Duration::from_millis(fade_ms),
            name: format!("Key {slot}"),
            composition: ActiveComposition::simple(composition, Some(composition), wave, vec![1], 1.0, 1.0, false),
        }
    }

    fn at(ms: i64) -> Instant {
        Instant::from_millis(ms)
    }

    #[test]
    fn toggle_fades_in_and_out() {
        let mut keys = ExtraKeys::new();
        keys.configure(vec![key(1, KeyMode::Toggle, 1000, 5)], at(0));
        assert!(keys.press(1, at(0)));
        assert!((keys.level(1, at(500)) - 0.5).abs() < 1e-9);
        keys.press(1, at(1000));
        assert!((keys.level(1, at(1500)) - 0.5).abs() < 1e-9);
        assert!(keys.tick(at(2000)));
        assert!(keys.status(at(2000))[0].level == 0.0);
    }

    #[test]
    fn flash_is_on_while_held_and_applies() {
        let mut keys = ExtraKeys::new();
        keys.configure(vec![key(2, KeyMode::Flash, 0, 5)], at(0));
        keys.press(2, at(0));
        let mut look = ValueMap::new();
        keys.apply(&mut look, at(10), &AllAttributes);
        assert_eq!(look[&1].get(&Attribute::dimmer()), Some(1.0));
        assert_eq!(keys.active_slots(), vec![2]);
        assert!(keys.release(2, at(20)));
        assert!(keys.active_slots().is_empty());
    }

    #[test]
    fn a_key_on_the_next_scene_keeps_running() {
        let mut keys = ExtraKeys::new();
        keys.configure(vec![key(1, KeyMode::Toggle, 0, 5)], at(0));
        keys.press(1, at(0));
        keys.configure(vec![key(3, KeyMode::Toggle, 0, 5)], at(100));
        assert_eq!(keys.active_slots(), vec![3]);
        keys.configure(vec![], at(200));
        assert!(keys.active_slots().is_empty());
    }
}
