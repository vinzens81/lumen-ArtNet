use std::fmt;

use serde::{Deserialize, Serialize};

use super::ChannelFunction;
use crate::DomainError;

const GENERIC_PREFIX: &str = "generic:";

/// A controllable attribute of a fixture, e.g. `dimmer` or `red`. Generic channels are distinguished by their name
/// (`generic:Program speed`). The [`id`](Attribute::id) is used in the API and for storing scenes.
///
/// Multi-pixel fixtures (a LED bar with 6 segments) have attributes per head: `red@3` is the red of head 3. The
/// attribute without head (`red`) sets all heads that have no value of their own.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Attribute {
    function: ChannelFunction,
    name: Option<String>,
    /// 0 = the whole fixture, 1… = one head (segment, pixel) of a multi-pixel fixture
    head: u32,
}

impl Attribute {
    pub fn of(function: ChannelFunction) -> Self {
        assert!(function != ChannelFunction::Generic, "generic attributes need a name");
        Self { function, name: None, head: 0 }
    }

    pub fn generic(name: impl Into<String>) -> Self {
        Self { function: ChannelFunction::Generic, name: Some(name.into()), head: 0 }
    }

    pub fn dimmer() -> Self {
        Self::of(ChannelFunction::Dimmer)
    }

    pub fn parse(id: &str) -> Result<Self, DomainError> {
        if let Some((base, head)) = split_head(id) {
            return Ok(Self::parse(base)?.with_head(head));
        }
        if let Some(name) = id.strip_prefix(GENERIC_PREFIX) {
            if !name.is_empty() {
                return Ok(Self::generic(name));
            }
        }
        match ChannelFunction::from_id(id) {
            Some(function) if function != ChannelFunction::Generic => Ok(Self::of(function)),
            _ => Err(DomainError::single(format!("Unknown attribute '{id}'"))),
        }
    }

    pub fn function(&self) -> ChannelFunction {
        self.function
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    pub fn head(&self) -> u32 {
        self.head
    }

    pub fn id(&self) -> String {
        let base = match &self.name {
            Some(name) => format!("{GENERIC_PREFIX}{name}"),
            None => self.function.id().to_string(),
        };
        if self.head == 0 { base } else { format!("{base}@{}", self.head) }
    }

    /// The same attribute for one head (0 = the whole fixture).
    pub fn with_head(&self, head: u32) -> Self {
        Self { head, ..self.clone() }
    }

    /// The attribute of the whole fixture, e.g. `red` for `red@3`.
    pub fn without_head(&self) -> Self {
        if self.head == 0 { self.clone() } else { self.with_head(0) }
    }

    pub fn group(&self) -> AttributeGroup {
        AttributeGroup::of(self.function)
    }
}

/// `name@N` with N = 1..999 without a leading zero.
fn split_head(id: &str) -> Option<(&str, u32)> {
    let (base, head) = id.rsplit_once('@')?;
    if base.is_empty() || head.is_empty() || head.len() > 3 || head.starts_with('0') {
        return None;
    }
    if !head.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((base, head.parse().ok()?))
}

impl fmt::Display for Attribute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.id())
    }
}

impl Serialize for Attribute {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.id())
    }
}

impl<'de> Deserialize<'de> for Attribute {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        Attribute::parse(&id).map_err(serde::de::Error::custom)
    }
}

/// What an attribute is about, e.g. to update only the colors of a scene or to keep palettes apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AttributeGroup {
    Intensity,
    Color,
    Position,
    Beam,
    Other,
}

impl AttributeGroup {
    pub const ALL: [AttributeGroup; 5] = [
        AttributeGroup::Intensity,
        AttributeGroup::Color,
        AttributeGroup::Position,
        AttributeGroup::Beam,
        AttributeGroup::Other,
    ];

    pub fn id(self) -> &'static str {
        match self {
            AttributeGroup::Intensity => "intensity",
            AttributeGroup::Color => "color",
            AttributeGroup::Position => "position",
            AttributeGroup::Beam => "beam",
            AttributeGroup::Other => "other",
        }
    }

    pub fn parse(id: &str) -> Result<Self, DomainError> {
        Self::ALL.into_iter().find(|g| g.id() == id).ok_or_else(|| {
            let ids: Vec<_> = Self::ALL.iter().map(|g| g.id()).collect();
            DomainError::single(format!("attribute group '{id}' is unknown, use [{}]", ids.join(", ")))
        })
    }

    pub fn of(function: ChannelFunction) -> Self {
        use ChannelFunction::*;
        match function {
            Dimmer => AttributeGroup::Intensity,
            Red | Green | Blue | White | WarmWhite | ColdWhite | Amber | Uv | Lime | Cyan | Magenta | Yellow | Cto
            | ColorWheel => AttributeGroup::Color,
            Pan | Tilt => AttributeGroup::Position,
            Focus | Zoom | Iris | Gobo | GoboRotation | Prism | Shutter | Strobe => AttributeGroup::Beam,
            Program | Macro | Reset | Speed | Fog | Fan | Generic => AttributeGroup::Other,
        }
    }

    pub fn contains(self, attribute: &Attribute) -> bool {
        Self::of(attribute.function()) == self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints_ids() {
        for id in ["dimmer", "red@3", "generic:Program speed", "generic:Macro@12", "warm-white"] {
            assert_eq!(Attribute::parse(id).unwrap().id(), id);
        }
    }

    #[test]
    fn head_suffix_must_be_a_positive_number() {
        assert!(Attribute::parse("red@0").is_err());
        assert!(Attribute::parse("red@x").is_err());
        assert_eq!(Attribute::parse("generic:a@b").unwrap().name(), Some("a@b"));
    }

    #[test]
    fn rejects_unknown_attributes() {
        assert!(Attribute::parse("sparkle").is_err());
        assert!(Attribute::parse("generic").is_err());
        assert!(Attribute::parse("generic:").is_err());
    }

    #[test]
    fn groups() {
        assert_eq!(Attribute::parse("pan").unwrap().group(), AttributeGroup::Position);
        assert_eq!(Attribute::parse("color-wheel").unwrap().group(), AttributeGroup::Color);
    }
}
