use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use super::{overlay, ActiveComposition, CompositionId, FixtureAttributes};
use crate::output::ValueMap;
use crate::time::Instant;
use crate::{DomainError, DomainResult, Validation};

/// A fader of the show: plays a composition at the level it is pushed to, over the cue list – e.g. the house lights
/// or a work light, independent of GO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fader {
    /// 1–8, position in the fader bar
    pub slot: u32,
    /// shown on the fader, none = the composition's name
    pub name: Option<String>,
    /// the composition it plays
    pub composition_id: CompositionId,
}

impl Fader {
    pub const MAX_SLOTS: u32 = 8;

    pub fn new(slot: i64, name: Option<&str>, composition_id: CompositionId) -> DomainResult<Self> {
        Validation::new().require_range(slot, 1, i64::from(Self::MAX_SLOTS), "slot").finish()?;
        Ok(Self {
            slot: slot as u32,
            name: name.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string),
            composition_id,
        })
    }
}

/// A fader ready to play: its composition runs from the moment the fader goes up.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayableFader {
    pub slot: u32,
    pub name: String,
    pub composition: ActiveComposition,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FaderStatus {
    pub slot: u32,
    pub name: String,
    /// 0–1
    pub level: f64,
}

/// The faders while the show runs: each lays its composition over the playback at its level – intensity highest
/// takes precedence, other attributes faded in by the level. Levels are set by hand and stay when the setup is
/// reloaded, as long as a fader keeps its composition.
#[derive(Debug, Clone, Default)]
pub struct Faders {
    faders: HashMap<u32, PlayableFader>,
    levels: BTreeMap<u32, f64>,
    /// when a fader went up from 0: its compositions run from there
    started_at: HashMap<u32, Instant>,
}

impl Faders {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the setup; a fader that keeps its composition keeps its level.
    pub fn configure(&mut self, new_faders: Vec<PlayableFader>) {
        let by_slot: HashMap<u32, PlayableFader> = new_faders.into_iter().map(|f| (f.slot, f)).collect();
        let slots: Vec<u32> = self.levels.keys().copied().collect();
        for slot in slots {
            let keeps = match (by_slot.get(&slot), self.faders.get(&slot)) {
                (Some(new), Some(old)) => new.composition.id == old.composition.id,
                _ => false,
            };
            if !keeps {
                self.levels.remove(&slot);
                self.started_at.remove(&slot);
            }
        }
        self.faders = by_slot;
    }

    /// Returns whether the level changed.
    pub fn set(&mut self, slot: u32, level: f64, now: Instant) -> DomainResult<bool> {
        if !self.faders.contains_key(&slot) {
            return Err(DomainError::single(format!("No fader on slot {slot}")));
        }
        if !(0.0..=1.0).contains(&level) {
            return Err(DomainError::single(format!("level must be between 0 and 1, was {level}")));
        }
        let old = self.levels.get(&slot).copied().unwrap_or(0.0);
        if old == level {
            return Ok(false);
        }
        if level == 0.0 {
            self.levels.remove(&slot);
            self.started_at.remove(&slot);
        } else {
            self.levels.insert(slot, level);
            self.started_at.entry(slot).or_insert(now);
        }
        Ok(true)
    }

    /// Every fader to 0 at once, e.g. when the show is stopped. Returns whether one was up.
    pub fn all_down(&mut self) -> bool {
        let was_up = !self.levels.is_empty();
        self.levels.clear();
        self.started_at.clear();
        was_up
    }

    /// Lays the faders that are up over the look, in slot order.
    pub fn apply(&self, look: &mut ValueMap, now: Instant, attributes: &dyn FixtureAttributes) {
        for (slot, level) in &self.levels {
            let Some(fader) = self.faders.get(slot) else { continue };
            let started = self.started_at.get(slot).copied().unwrap_or(now);
            let seconds = now.seconds_since(started).max(0.0);
            let mut values = ValueMap::new();
            fader.composition.apply(&mut values, seconds, attributes);
            overlay(look, &values, *level);
        }
    }

    pub fn status(&self) -> Vec<FaderStatus> {
        let mut faders: Vec<&PlayableFader> = self.faders.values().collect();
        faders.sort_by_key(|f| f.slot);
        faders
            .into_iter()
            .map(|f| FaderStatus {
                slot: f.slot,
                name: f.name.clone(),
                level: self.levels.get(&f.slot).copied().unwrap_or(0.0),
            })
            .collect()
    }
}
