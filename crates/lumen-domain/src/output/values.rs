use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::ValueMap;
use crate::library::{Attribute, ChannelFunction, FadeBehavior, Mode};
use crate::{DomainResult, Validation};

/// Normalized attribute values (0.0–1.0) of one fixture. Attributes that are not set keep their default.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FixtureValues(HashMap<Attribute, f64>);

impl FixtureValues {
    pub fn new(values: HashMap<Attribute, f64>) -> DomainResult<Self> {
        let mut validation = Validation::new();
        let mut keys: Vec<_> = values.iter().collect();
        keys.sort_by(|a, b| a.0.cmp(b.0));
        for (attribute, value) in keys {
            validation.require(
                value.is_finite() && (0.0..=1.0).contains(value),
                format!("{} must be between 0 and 1, was {value}", attribute.id()),
            );
        }
        validation.finish()?;
        Ok(Self(values))
    }

    /// Values that are known to be in range, e.g. computed by the engine. Out-of-range values are clamped.
    pub fn clamped(values: HashMap<Attribute, f64>) -> Self {
        Self(values.into_iter().map(|(a, v)| (a, if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 })).collect())
    }

    pub fn of<I: IntoIterator<Item = (Attribute, f64)>>(values: I) -> Self {
        Self::clamped(values.into_iter().collect())
    }

    pub fn get(&self, attribute: &Attribute) -> Option<f64> {
        self.0.get(attribute).copied()
    }

    pub fn map(&self) -> &HashMap<Attribute, f64> {
        &self.0
    }

    pub fn into_map(self) -> HashMap<Attribute, f64> {
        self.0
    }

    pub fn attributes(&self) -> impl Iterator<Item = &Attribute> {
        self.0.keys()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&Attribute, f64)> {
        self.0.iter().map(|(a, v)| (a, *v))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// New values in which the given values override the existing ones.
    pub fn with(&self, overrides: &FixtureValues) -> FixtureValues {
        let mut merged = self.0.clone();
        merged.extend(overrides.0.iter().map(|(a, v)| (a.clone(), *v)));
        FixtureValues(merged)
    }

    pub fn set(&mut self, attribute: Attribute, value: f64) {
        self.0.insert(attribute, if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 });
    }

    pub fn remove(&mut self, attribute: &Attribute) -> Option<f64> {
        self.0.remove(attribute)
    }

    /// Only the values whose attribute matches.
    pub fn filter(&self, keep: impl Fn(&Attribute) -> bool) -> FixtureValues {
        FixtureValues(self.0.iter().filter(|(a, _)| keep(a)).map(|(a, v)| (a.clone(), *v)).collect())
    }
}

impl FromIterator<(Attribute, f64)> for FixtureValues {
    fn from_iter<T: IntoIterator<Item = (Attribute, f64)>>(iter: T) -> Self {
        Self::of(iter)
    }
}

/// Values contributed by one output layer (programmer, playback, effects) for one render tick.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LayerOutput {
    /// higher priority wins for non-intensity attributes (LTP)
    pub priority: i32,
    pub fixtures: ValueMap,
}

/// Combines all output layers into one set of values per fixture: intensity is merged HTP (highest takes
/// precedence), all other attributes LTP (the layer with the highest priority wins).
pub fn merge_layers(layers: &[LayerOutput]) -> ValueMap {
    let mut by_priority: Vec<&LayerOutput> = layers.iter().collect();
    by_priority.sort_by_key(|l| l.priority);
    let mut merged: HashMap<i64, HashMap<Attribute, f64>> = HashMap::new();
    for layer in by_priority {
        for (fixture_id, values) in &layer.fixtures {
            let target = merged.entry(*fixture_id).or_default();
            for (attribute, value) in values.iter() {
                if attribute.function().default_fade() == FadeBehavior::Intensity {
                    let entry = target.entry(attribute.clone()).or_insert(value);
                    *entry = entry.max(value);
                } else {
                    target.insert(attribute.clone(), value);
                }
            }
        }
    }
    merged.into_iter().map(|(id, values)| (id, FixtureValues(values))).collect()
}

/// Fixtures whose heads have dimmers but the fixture as a whole has none – e.g. a dimmer pack with four channels:
/// their dimmer without head is no channel. The dimmer of the whole fixture goes to every head dimmer the values do
/// not set themselves. Values of other modes stay as they are.
pub fn spread_head_dimmers(mode: &Mode, values: &FixtureValues) -> FixtureValues {
    let dimmer = Attribute::dimmer();
    let Some(whole) = values.get(&dimmer) else {
        return values.clone();
    };
    if !mode.dimmers_only_per_head() {
        return values.clone();
    }
    let mut result = values.0.clone();
    result.remove(&dimmer);
    for channel in &mode.channels {
        if channel.function == ChannelFunction::Dimmer && channel.head > 0 {
            result.entry(dimmer.with_head(channel.head)).or_insert(whole);
        }
    }
    FixtureValues(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attr(id: &str) -> Attribute {
        Attribute::parse(id).unwrap()
    }

    #[test]
    fn rejects_values_out_of_range() {
        let mut map = HashMap::new();
        map.insert(attr("red"), 1.5);
        assert!(FixtureValues::new(map).is_err());
    }

    #[test]
    fn intensity_htp_rest_ltp() {
        let low = LayerOutput {
            priority: 10,
            fixtures: [(1, FixtureValues::of([(attr("dimmer"), 0.8), (attr("red"), 0.2)]))].into(),
        };
        let high = LayerOutput {
            priority: 50,
            fixtures: [(1, FixtureValues::of([(attr("dimmer"), 0.3), (attr("red"), 0.9)]))].into(),
        };
        let merged = merge_layers(&[high, low]);
        assert_eq!(merged[&1].get(&attr("dimmer")), Some(0.8));
        assert_eq!(merged[&1].get(&attr("red")), Some(0.9));
    }
}
