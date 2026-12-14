use serde::{Deserialize, Serialize};

use super::Attribute;

/// How a channel behaves during a scene change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FadeBehavior {
    /// Intensity: HTP, scaled by the scene level.
    Intensity,
    /// LTP, smoothly faded from the start value to the target value.
    Smooth,
    /// LTP, jumps to the target value on GO.
    Snap,
}

macro_rules! channel_functions {
    ($($variant:ident = $id:literal, $fade:ident;)*) => {
        /// Meaning of a DMX channel. The [`id`](ChannelFunction::id) is the value used in the YAML files.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum ChannelFunction {
            $($variant,)*
        }

        impl ChannelFunction {
            pub const ALL: &'static [ChannelFunction] = &[$(ChannelFunction::$variant,)*];

            pub fn id(self) -> &'static str {
                match self {
                    $(ChannelFunction::$variant => $id,)*
                }
            }

            pub fn default_fade(self) -> FadeBehavior {
                match self {
                    $(ChannelFunction::$variant => FadeBehavior::$fade,)*
                }
            }

            pub fn from_id(id: &str) -> Option<ChannelFunction> {
                match id {
                    $($id => Some(ChannelFunction::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

channel_functions! {
    Dimmer = "dimmer", Intensity;
    Red = "red", Smooth;
    Green = "green", Smooth;
    Blue = "blue", Smooth;
    White = "white", Smooth;
    WarmWhite = "warm-white", Smooth;
    ColdWhite = "cold-white", Smooth;
    Amber = "amber", Smooth;
    Uv = "uv", Smooth;
    Lime = "lime", Smooth;
    Cyan = "cyan", Smooth;
    Magenta = "magenta", Smooth;
    Yellow = "yellow", Smooth;
    Cto = "cto", Smooth;
    Pan = "pan", Smooth;
    Tilt = "tilt", Smooth;
    Focus = "focus", Smooth;
    Zoom = "zoom", Smooth;
    Iris = "iris", Smooth;
    GoboRotation = "gobo-rotation", Smooth;
    ColorWheel = "color-wheel", Snap;
    Gobo = "gobo", Snap;
    Prism = "prism", Snap;
    Shutter = "shutter", Snap;
    Strobe = "strobe", Snap;
    Program = "program", Snap;
    Macro = "macro", Snap;
    Reset = "reset", Snap;
    Speed = "speed", Snap;
    Fog = "fog", Smooth;
    Fan = "fan", Smooth;
    Generic = "generic", Smooth;
}

impl Serialize for ChannelFunction {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id())
    }
}

impl<'de> Deserialize<'de> for ChannelFunction {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        ChannelFunction::from_id(&id).ok_or_else(|| serde::de::Error::custom(format!("unknown function '{id}'")))
    }
}

/// Named value range of a channel, e.g. "Strobe slow → fast" or a color wheel slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelRange {
    pub from: i32,
    pub to: i32,
    pub label: String,
    /// optional display color in the format `#rrggbb`
    pub color: Option<String>,
}

/// A logical channel of a mode. With 16 bit it occupies two DMX channels (coarse + fine).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelDefinition {
    pub function: ChannelFunction,
    /// display name, required for [`ChannelFunction::Generic`]
    pub name: Option<String>,
    /// 8 or 16 bit
    pub resolution: i32,
    /// default value; 0–65535 for 16 bit
    pub default_value: i32,
    pub invert: bool,
    pub ranges: Vec<ChannelRange>,
    /// overridden fade behavior, otherwise [`ChannelFunction::default_fade`]
    pub fade_behavior: Option<FadeBehavior>,
    /// 0 = the whole fixture, 1… = a head of a multi-pixel fixture
    pub head: u32,
}

impl ChannelDefinition {
    pub const RESOLUTION_8_BIT: i32 = 8;
    pub const RESOLUTION_16_BIT: i32 = 16;

    /// A plain 8-bit channel of the whole fixture.
    pub fn simple(function: ChannelFunction) -> Self {
        Self {
            function,
            name: None,
            resolution: 8,
            default_value: 0,
            invert: false,
            ranges: Vec::new(),
            fade_behavior: None,
            head: 0,
        }
    }

    /// The same channel for a head of a multi-pixel fixture.
    pub fn for_head(&self, head: u32) -> Self {
        Self { head, ..self.clone() }
    }

    /// Number of occupied DMX channels.
    pub fn dmx_channel_count(&self) -> usize {
        if self.resolution == Self::RESOLUTION_16_BIT { 2 } else { 1 }
    }

    pub fn max_value(&self) -> i32 {
        if self.resolution == Self::RESOLUTION_16_BIT { 65_535 } else { 255 }
    }

    pub fn effective_fade_behavior(&self) -> FadeBehavior {
        self.fade_behavior.unwrap_or(self.function.default_fade())
    }

    /// The attribute controlled by this channel.
    pub fn attribute(&self) -> Attribute {
        let attribute = if self.function == ChannelFunction::Generic {
            Attribute::generic(self.name.clone().unwrap_or_default())
        } else {
            Attribute::of(self.function)
        };
        attribute.with_head(self.head)
    }

    /// Display name: explicit name or the function id, with the head of a multi-pixel fixture.
    pub fn display_name(&self) -> String {
        let base = self.name.clone().unwrap_or_else(|| self.function.id().to_string());
        if self.head == 0 { base } else { format!("{base} {}", self.head) }
    }
}
