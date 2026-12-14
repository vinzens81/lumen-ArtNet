use std::collections::HashMap;

use super::{BeatClock, PartyCell, PartyFader, PartyFaderKind, PartyPlace, PartyPoint};
use crate::composition::{colors_cmy, ActiveComposition, FixtureAttributes, KeyMode};
use crate::library::{Attribute, ChannelFunction};
use crate::output::{FixtureValues, ValueMap};
use crate::time::Instant;
use crate::{DomainError, DomainResult};

/// A field ready to play: what it plays as compositions (a scene: all of its compositions, in their order).
#[derive(Debug, Clone, PartialEq)]
pub struct PlayableCell {
    /// index of the page the field is on
    pub page: u32,
    pub cell: PartyCell,
    pub compositions: Vec<ActiveComposition>,
}

impl PlayableCell {
    pub fn place(&self) -> PartyPlace {
        PartyPlace { page: self.page, row: self.cell.row, column: self.cell.column }
    }
}

/// The fields of the party matrix that are on, and the light they make. Any number of fields can be on at the same
/// time, except within a group: switching one on switches the others of its group off. Where fields set the same
/// attribute of a fixture, the highest value wins – for every attribute, not only intensity. Each field plays its
/// compositions from the moment it went on; a gradient or pad field sets the values of the point last touched.
#[derive(Debug, Clone)]
pub struct PartySwitchboard {
    /// multiplies the speed of all running compositions and moves: 0 = frozen, 1 = as programmed, 2 = twice
    speed: f64,
    /// tempo and beat origin for the UI
    beat: BeatClock,
    cells: HashMap<PartyPlace, PlayableCell>,
    /// fields that are on, with the moment they went on
    on: HashMap<PartyPlace, Instant>,
    /// the point last touched on each gradient or pad field, kept while it is off
    fader_positions: HashMap<PartyPlace, PartyPoint>,
}

impl Default for PartySwitchboard {
    fn default() -> Self {
        Self {
            speed: 1.0,
            beat: BeatClock::default(),
            cells: HashMap::new(),
            on: HashMap::new(),
            fader_positions: HashMap::new(),
        }
    }
}

impl PartySwitchboard {
    pub fn new() -> Self {
        Self::default()
    }

    /// The speed master factor (0–2, default 1 = programmed speed).
    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn set_speed(&mut self, value: f64) {
        self.speed = value.clamp(0.0, 2.0);
    }

    pub fn beat(&self) -> &BeatClock {
        &self.beat
    }

    pub fn beat_mut(&mut self) -> &mut BeatClock {
        &mut self.beat
    }

    /// Replaces the matrix. A field stays on if it still plays the same scene, composition, move, gradient or pad at
    /// the same place; a gradient or pad keeps its point while it sets the same.
    pub fn configure(&mut self, playable: Vec<PlayableCell>) {
        let by_place: HashMap<PartyPlace, PlayableCell> = playable.into_iter().map(|c| (c.place(), c)).collect();
        let before = &self.cells;
        self.on.retain(|place, _| match (by_place.get(place), before.get(place)) {
            (Some(now), Some(old)) => {
                now.cell.plays_something()
                    && now.cell.scene_id == old.cell.scene_id
                    && now.cell.composition_id == old.cell.composition_id
                    && now.cell.move_id == old.cell.move_id
                    && now.cell.fader == old.cell.fader
            }
            _ => false,
        });
        self.fader_positions.retain(|place, _| match (by_place.get(place), before.get(place)) {
            (Some(now), Some(old)) => {
                now.cell.fader.is_some()
                    && now.cell.fader.as_ref().map(|f| f.kind) == old.cell.fader.as_ref().map(|f| f.kind)
            }
            _ => false,
        });
        self.cells = by_place;
    }

    /// Toggle fields switch, flash fields go on until released. Switching on ends the others of the group. A
    /// gradient or pad field switches like a toggle field, at the point last touched.
    pub fn press(&mut self, place: PartyPlace, now: Instant) -> DomainResult<()> {
        let cell = self.require(place)?.clone();
        if cell.mode == KeyMode::Toggle && self.on.contains_key(&place) {
            self.on.remove(&place);
            return Ok(());
        }
        self.switch_on(place, &cell, now);
        Ok(())
    }

    /// Touches a gradient or pad field at a point: it goes on (ending the others of its group) or stays on, and
    /// sets the values of that point.
    pub fn slide(&mut self, place: PartyPlace, point: PartyPoint, now: Instant) -> DomainResult<()> {
        let cell = self.require(place)?.clone();
        if cell.fader.is_none() {
            return Err(DomainError::single(format!("{} has no gradient or pad", place.describe())));
        }
        self.fader_positions.insert(place, point);
        self.switch_on(place, &cell, now);
        Ok(())
    }

    fn switch_on(&mut self, place: PartyPlace, cell: &PartyCell, now: Instant) {
        if let Some(group) = &cell.group {
            let cells = &self.cells;
            self.on.retain(|other, _| {
                *other == place || cells.get(other).is_none_or(|c| c.cell.group.as_ref() != Some(group))
            });
        }
        self.on.entry(place).or_insert(now);
    }

    /// Ends a flash field; toggle fields ignore it.
    pub fn release(&mut self, place: PartyPlace) -> DomainResult<()> {
        if self.require(place)?.mode == KeyMode::Flash {
            self.on.remove(&place);
        }
        Ok(())
    }

    pub fn clear(&mut self) {
        self.on.clear();
    }

    pub fn is_on(&self, place: PartyPlace) -> bool {
        self.on.contains_key(&place)
    }

    pub fn on_places(&self) -> Vec<PartyPlace> {
        let mut places: Vec<PartyPlace> = self.on.keys().copied().collect();
        places.sort();
        places
    }

    /// The point of every gradient and pad field that has been touched, also of those that are off.
    pub fn fader_points(&self) -> &HashMap<PartyPlace, PartyPoint> {
        &self.fader_positions
    }

    /// The light of all fields that are on: per attribute the highest value of any field. The speed master scales
    /// the speed of all running compositions and moves.
    pub fn output(&self, now: Instant, attributes: &dyn FixtureAttributes) -> ValueMap {
        let mut merged: ValueMap = HashMap::new();
        for (place, since) in &self.on {
            let Some(cell) = self.cells.get(place) else { continue };
            let seconds = now.seconds_since(*since).max(0.0) * self.speed;
            let mut look = ValueMap::new();
            for composition in &cell.compositions {
                composition.apply(&mut look, seconds, attributes);
            }
            if let Some(fader) = &cell.cell.fader {
                let point = self.fader_positions.get(place).copied().unwrap_or_else(|| fader.first_point());
                look = fader_look(fader, point, attributes);
            }
            for (fixture_id, values) in look {
                let target = merged.entry(fixture_id).or_default();
                for (attribute, value) in values.iter() {
                    let max = target.get(attribute).map_or(value, |v| v.max(value));
                    target.set(attribute.clone(), max);
                }
            }
        }
        merged
    }

    fn require(&self, place: PartyPlace) -> DomainResult<&PartyCell> {
        match self.cells.get(&place) {
            Some(playable) if playable.cell.plays_something() => Ok(&playable.cell),
            _ => Err(DomainError::single(format!("{} plays nothing", place.describe()))),
        }
    }
}

/// The values of a gradient or pad at a point for those of its fixtures that have the attributes. A color gradient
/// mixes red, green and blue, or – on fixtures without them – cyan, magenta and yellow.
fn fader_look(fader: &PartyFader, point: PartyPoint, attributes: &dyn FixtureAttributes) -> ValueMap {
    let rgb = fader.values_at(point);
    let cmy = colors_cmy(PartyFader::color_at(point.x));
    let red = Attribute::of(ChannelFunction::Red);
    let cyan = Attribute::of(ChannelFunction::Cyan);
    let mut look = ValueMap::new();
    for &fixture_id in &fader.fixture_ids {
        let values = if fader.kind == PartyFaderKind::Color && !attributes.has(fixture_id, &red) && attributes.has(fixture_id, &cyan) {
            &cmy
        } else {
            &rgb
        };
        let supported: FixtureValues = values.filter(|a| attributes.has(fixture_id, a));
        if !supported.is_empty() {
            look.insert(fixture_id, supported);
        }
    }
    look
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composition::AllAttributes;

    fn gradient(row: u32, group: Option<&str>) -> PlayableCell {
        let fader = PartyFader::new(PartyFaderKind::Dimmer, vec![1]).unwrap();
        let mut cell = PartyCell::fader(row, 0, 1, 1, fader);
        cell.group = group.map(str::to_string);
        PlayableCell { page: 0, cell, compositions: vec![] }
    }

    fn place(row: u32) -> PartyPlace {
        PartyPlace { page: 0, row, column: 0 }
    }

    #[test]
    fn groups_exclude_each_other_and_gradients_set_their_point() {
        let mut board = PartySwitchboard::new();
        board.configure(vec![gradient(0, Some("a")), gradient(1, Some("a"))]);
        board.press(place(0), Instant::EPOCH).unwrap();
        board.slide(place(1), PartyPoint::along(0.25), Instant::EPOCH).unwrap();
        assert_eq!(board.on_places(), vec![place(1)]);
        let output = board.output(Instant::EPOCH, &AllAttributes);
        assert_eq!(output[&1].get(&Attribute::dimmer()), Some(0.25));
    }

    #[test]
    fn text_fields_play_nothing() {
        let mut board = PartySwitchboard::new();
        board.configure(vec![PlayableCell { page: 0, cell: PartyCell::text(0, 0, "Hi"), compositions: vec![] }]);
        assert!(board.press(place(0), Instant::EPOCH).is_err());
    }
}
