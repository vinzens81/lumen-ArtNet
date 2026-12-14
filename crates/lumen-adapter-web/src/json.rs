//! Helpers for the JSON shapes of the API.

use lumen_domain::time::Instant;

/// An instant as ISO-8601 text in UTC, e.g. `2026-12-14T10:15:30.123Z`, like Java's `Instant.toString()`.
pub fn instant(instant: Instant) -> String {
    let nanos = instant.nanos();
    let time = chrono::DateTime::from_timestamp(nanos.div_euclid(1_000_000_000), nanos.rem_euclid(1_000_000_000) as u32)
        .unwrap_or_default();
    time.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
}

pub fn millis(duration: std::time::Duration) -> i64 {
    duration.as_millis() as i64
}

/// A duration from milliseconds; a negative one becomes the longest possible, so the domain rejects it as out of
/// range with its usual message.
pub fn duration_ms(ms: i64) -> std::time::Duration {
    if ms < 0 { std::time::Duration::MAX } else { std::time::Duration::from_millis(ms as u64) }
}

/// Lower-case id of an enum name, e.g. severities.
pub fn lower(text: &str) -> String {
    text.to_lowercase()
}

use std::collections::{BTreeMap, HashMap};

use lumen_application::AppError;
use lumen_domain::library::{Attribute, AttributeGroup};
use lumen_domain::output::{FixtureValues, PresetRefs, ValueMap};

/// Attribute id → value, e.g. `{"dimmer": 1.0, "red@2": 0.5}`.
pub type ValuesJson = BTreeMap<String, f64>;
/// Fixture id → values.
pub type ValueMapJson = BTreeMap<i64, ValuesJson>;
/// Fixture id → attribute group → preset id.
pub type PresetRefsJson = BTreeMap<i64, BTreeMap<String, i64>>;

pub fn values_from_json(body: Option<&HashMap<String, Option<f64>>>) -> Result<FixtureValues, AppError> {
    let mut values = HashMap::new();
    let mut errors = Vec::new();
    for (id, value) in body.into_iter().flatten() {
        match Attribute::parse(id) {
            Ok(attribute) => {
                if let Some(value) = value {
                    values.insert(attribute, *value);
                }
            }
            Err(e) => errors.extend(e.errors().iter().cloned()),
        }
    }
    if !errors.is_empty() {
        return Err(AppError::Invalid(errors));
    }
    Ok(FixtureValues::new(values)?)
}

pub fn values_json(values: &FixtureValues) -> ValuesJson {
    values.iter().map(|(attribute, value)| (attribute.id(), value)).collect()
}

pub fn value_map_json(values: &ValueMap) -> ValueMapJson {
    values.iter().map(|(id, v)| (*id, values_json(v))).collect()
}

pub fn value_map_from_json(json: Option<&HashMap<i64, HashMap<String, Option<f64>>>>) -> Result<ValueMap, AppError> {
    let mut result = ValueMap::new();
    for (fixture_id, values) in json.into_iter().flatten() {
        result.insert(*fixture_id, values_from_json(Some(values))?);
    }
    Ok(result)
}

pub fn preset_refs_json(presets: &PresetRefs) -> PresetRefsJson {
    presets
        .refs()
        .iter()
        .map(|(fixture_id, groups)| (*fixture_id, groups.iter().map(|(g, p)| (g.id().to_string(), *p)).collect()))
        .collect()
}

pub fn preset_refs_from_json(json: Option<&HashMap<i64, Option<HashMap<String, i64>>>>) -> Result<PresetRefs, AppError> {
    let mut refs: BTreeMap<i64, BTreeMap<AttributeGroup, i64>> = BTreeMap::new();
    for (fixture_id, groups) in json.into_iter().flatten() {
        for (group, preset_id) in groups.iter().flatten() {
            refs.entry(*fixture_id).or_default().insert(AttributeGroup::parse(group)?, *preset_id);
        }
    }
    Ok(PresetRefs::new(refs))
}
