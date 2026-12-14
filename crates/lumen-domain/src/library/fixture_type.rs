use serde::{Deserialize, Serialize};

use super::{Attribute, ChannelDefinition, ChannelFunction};
use crate::IssueSeverity;

/// Rough kind of fixture, used e.g. for icons in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FixtureCategory {
    Par,
    Fresnel,
    Profile,
    MovingHead,
    Scanner,
    Bar,
    Dimmer,
    Strobe,
    Fog,
    Other,
}

impl FixtureCategory {
    pub const ALL: [FixtureCategory; 10] = [
        FixtureCategory::Par,
        FixtureCategory::Fresnel,
        FixtureCategory::Profile,
        FixtureCategory::MovingHead,
        FixtureCategory::Scanner,
        FixtureCategory::Bar,
        FixtureCategory::Dimmer,
        FixtureCategory::Strobe,
        FixtureCategory::Fog,
        FixtureCategory::Other,
    ];

    pub fn id(self) -> &'static str {
        match self {
            FixtureCategory::Par => "par",
            FixtureCategory::Fresnel => "fresnel",
            FixtureCategory::Profile => "profile",
            FixtureCategory::MovingHead => "moving-head",
            FixtureCategory::Scanner => "scanner",
            FixtureCategory::Bar => "bar",
            FixtureCategory::Dimmer => "dimmer",
            FixtureCategory::Strobe => "strobe",
            FixtureCategory::Fog => "fog",
            FixtureCategory::Other => "other",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }
}

/// Physical properties needed for display: pan and tilt range in degrees.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PhysicalProperties {
    pub pan_range: Option<i32>,
    pub tilt_range: Option<i32>,
}

/// A DMX mode of a fixture type. The order of the channels corresponds to the DMX offset. Channels of a multi-pixel
/// fixture belong to a head (segment, pixel); see [`ChannelDefinition::head`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mode {
    pub name: String,
    pub channels: Vec<ChannelDefinition>,
}

impl Mode {
    pub fn new(name: impl Into<String>, channels: Vec<ChannelDefinition>) -> Self {
        Self { name: name.into(), channels }
    }

    /// Whether the mode has a real dimmer channel; otherwise a virtual dimmer scales the color channels.
    pub fn has_dimmer(&self) -> bool {
        self.channels.iter().any(|c| c.function == ChannelFunction::Dimmer)
    }

    /// Number of heads of a multi-pixel fixture, 0 for a fixture without heads.
    pub fn heads(&self) -> u32 {
        self.channels.iter().map(|c| c.head).max().unwrap_or(0)
    }

    /// Whether the heads have dimmer channels of their own.
    pub fn has_head_dimmers(&self) -> bool {
        self.channels.iter().any(|c| c.function == ChannelFunction::Dimmer && c.head > 0)
    }

    /// Only the heads have dimmer channels, the fixture as a whole has none – e.g. a dimmer pack with four channels.
    /// Its dimmer without head is then no channel but a value for all heads.
    pub fn dimmers_only_per_head(&self) -> bool {
        self.has_head_dimmers()
            && !self.channels.iter().any(|c| c.function == ChannelFunction::Dimmer && c.head == 0)
    }

    /// Distinct attributes of this mode in channel order. A fixture without a dimmer channel gets a virtual dimmer;
    /// heads without a dimmer channel get a virtual one each. Every attribute of the heads also exists for the whole
    /// fixture, setting all heads at once.
    pub fn attributes(&self) -> Vec<Attribute> {
        let mut attributes: Vec<Attribute> = Vec::new();
        let mut push = |a: Attribute| {
            if !attributes.contains(&a) {
                attributes.push(a);
            }
        };
        if !self.has_dimmer() {
            push(Attribute::dimmer());
        }
        let heads = self.heads();
        if heads > 0 {
            for channel in &self.channels {
                push(channel.attribute().without_head());
            }
        }
        for channel in &self.channels {
            push(channel.attribute());
        }
        if !self.has_head_dimmers() {
            for head in 1..=heads {
                push(Attribute::dimmer().with_head(head));
            }
        }
        attributes
    }

    /// Number of occupied DMX channels (16-bit channels count twice).
    pub fn dmx_channel_count(&self) -> usize {
        self.channels.iter().map(ChannelDefinition::dmx_channel_count).sum()
    }
}

/// Description of a fixture model from the fixture library, without project-specific data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixtureType {
    pub id: String,
    pub manufacturer: String,
    pub model: String,
    pub category: FixtureCategory,
    pub physical: PhysicalProperties,
    pub modes: Vec<Mode>,
}

impl FixtureType {
    pub fn mode(&self, name: &str) -> Option<&Mode> {
        self.modes.iter().find(|m| m.name == name)
    }
}

/// Issue while loading the fixture library.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryIssue {
    pub severity: IssueSeverity,
    /// origin, e.g. the file name
    pub source: String,
    /// affected fixture type, if known
    pub fixture_type_id: Option<String>,
    pub message: String,
}

impl LibraryIssue {
    pub fn error(source: &str, fixture_type_id: Option<&str>, message: impl Into<String>) -> Self {
        Self::new(IssueSeverity::Error, source, fixture_type_id, message)
    }

    pub fn warning(source: &str, fixture_type_id: Option<&str>, message: impl Into<String>) -> Self {
        Self::new(IssueSeverity::Warning, source, fixture_type_id, message)
    }

    fn new(severity: IssueSeverity, source: &str, id: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            severity,
            source: source.to_string(),
            fixture_type_id: id.map(str::to_string),
            message: message.into(),
        }
    }

    pub fn is_error(&self) -> bool {
        self.severity == IssueSeverity::Error
    }
}
