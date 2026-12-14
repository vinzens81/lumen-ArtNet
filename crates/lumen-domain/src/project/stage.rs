use serde::{Deserialize, Serialize};

use super::FixtureId;
use crate::library::{AttributeGroup, ChannelFunction};
use crate::output::{FixtureValues, ValueMap};
use crate::{DomainError, DomainResult, Validation};
use std::collections::HashMap;

/// Position of a fixture in the stage view, relative from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

impl Position {
    pub fn new(x: f64, y: f64) -> DomainResult<Self> {
        Validation::new()
            .require((0.0..=1.0).contains(&x), format!("position.x must be between 0 and 1, was {x}"))
            .require((0.0..=1.0).contains(&y), format!("position.y must be between 0 and 1, was {y}"))
            .finish()?;
        Ok(Self { x, y })
    }
}

/// The allowed range of pan and tilt of a fixture in DMX values (inclusive), e.g. so a head never points into the
/// audience. Applies to everything the show plays – scenes, party, keys – but not to the programmer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct PositionLimits {
    pub pan_min: i32,
    pub pan_max: i32,
    pub tilt_min: i32,
    pub tilt_max: i32,
}

impl PositionLimits {
    pub fn new(pan_min: i32, pan_max: i32, tilt_min: i32, tilt_max: i32) -> DomainResult<Self> {
        Validation::new()
            .require(
                pan_min >= 0 && pan_max <= 255 && pan_min <= pan_max,
                "pan limits must be within 0–255, min not above max",
            )
            .require(
                tilt_min >= 0 && tilt_max <= 255 && tilt_min <= tilt_max,
                "tilt limits must be within 0–255, min not above max",
            )
            .finish()?;
        Ok(Self { pan_min, pan_max, tilt_min, tilt_max })
    }

    /// The values with pan and tilt (of every head) held within the limits.
    pub fn apply(&self, values: &FixtureValues) -> FixtureValues {
        let mut result: Option<FixtureValues> = None;
        for (attribute, value) in values.iter() {
            if attribute.group() != AttributeGroup::Position {
                continue;
            }
            let pan = attribute.function() == ChannelFunction::Pan;
            let min = f64::from(if pan { self.pan_min } else { self.tilt_min }) / 255.0;
            let max = f64::from(if pan { self.pan_max } else { self.tilt_max }) / 255.0;
            let limited = value.max(min).min(max);
            if limited != value {
                result.get_or_insert_with(|| values.clone()).set(attribute.clone(), limited);
            }
        }
        result.unwrap_or_else(|| values.clone())
    }

    /// Limits every fixture that has limits.
    pub fn apply_all(values: &ValueMap, limits: &HashMap<FixtureId, PositionLimits>) -> ValueMap {
        if limits.is_empty() {
            return values.clone();
        }
        let mut result = values.clone();
        for (fixture_id, limit) in limits {
            if let Some(fixture_values) = values.get(fixture_id) {
                result.insert(*fixture_id, limit.apply(fixture_values));
            }
        }
        result
    }
}

/// The drawn form of a fixture in the stage view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StageShapeKind {
    /// spot for single-cell fixtures, bar for bars and multi-pixel fixtures
    #[default]
    Auto,
    /// round lens with a pool of light
    Spot,
    /// LED bar: a rectangle with one segment per head
    Bar,
    /// LED strip: a thin line of pixels
    Strip,
}

impl StageShapeKind {
    pub fn id(self) -> &'static str {
        match self {
            StageShapeKind::Auto => "auto",
            StageShapeKind::Spot => "spot",
            StageShapeKind::Bar => "bar",
            StageShapeKind::Strip => "strip",
        }
    }

    pub fn parse(id: &str) -> DomainResult<Self> {
        [StageShapeKind::Auto, StageShapeKind::Spot, StageShapeKind::Bar, StageShapeKind::Strip]
            .into_iter()
            .find(|k| k.id() == id)
            .ok_or_else(|| {
                DomainError::single(format!("stageShape.kind must be one of auto, spot, bar, strip, was '{id}'"))
            })
    }
}

/// How a fixture is drawn in the stage view.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StageShape {
    pub kind: StageShapeKind,
    /// clockwise in degrees (0–359), 0 = lying across the stage
    pub rotation: i32,
    /// length of a bar or strip as a fraction of the stage width (0.02–1); ignored for spots
    pub length: f64,
}

impl StageShape {
    pub const DEFAULT_LENGTH: f64 = 0.15;

    pub fn new(kind: StageShapeKind, rotation: i64, length: f64) -> DomainResult<Self> {
        Validation::new()
            .require_range(rotation, 0, 359, "stageShape.rotation")
            .require(
                (0.02..=1.0).contains(&length),
                format!("stageShape.length must be between 0.02 and 1, was {length}"),
            )
            .finish()?;
        Ok(Self { kind, rotation: rotation as i32, length })
    }
}

impl Default for StageShape {
    fn default() -> Self {
        Self { kind: StageShapeKind::Auto, rotation: 0, length: Self::DEFAULT_LENGTH }
    }
}

/// Optional floor plan image behind the stage view. Only PNG, JPEG and WebP are accepted (no SVG: it could carry
/// scripts), checked by the file signature, not only by the declared type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagePlan {
    content_type: String,
    data: Vec<u8>,
}

impl StagePlan {
    pub const MAX_BYTES: usize = 5 * 1024 * 1024;
    pub const CONTENT_TYPES: [&'static str; 3] = ["image/png", "image/jpeg", "image/webp"];

    pub fn new(content_type: &str, data: Vec<u8>) -> DomainResult<Self> {
        Validation::new()
            .require(
                Self::CONTENT_TYPES.contains(&content_type),
                format!("The floor plan must be a PNG, JPEG or WebP image, was {content_type}"),
            )
            .require(!data.is_empty(), "The floor plan image is empty")
            .require(data.len() <= Self::MAX_BYTES, "The floor plan image is larger than 5 MB")
            .finish()?;
        Validation::new()
            .require(
                matches_signature(content_type, &data),
                format!("The file content does not match its type {content_type}"),
            )
            .finish()?;
        Ok(Self { content_type: content_type.to_string(), data })
    }

    pub fn content_type(&self) -> &str {
        &self.content_type
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }
}

fn matches_signature(content_type: &str, data: &[u8]) -> bool {
    match content_type {
        "image/png" => data.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]),
        "image/jpeg" => data.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/webp" => data.starts_with(b"RIFF") && data.len() >= 12 && &data[8..12] == b"WEBP",
        _ => false,
    }
}
