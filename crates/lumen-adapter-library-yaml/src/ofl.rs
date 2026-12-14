//! Converts a fixture of the Open Fixture Library (the "OFL JSON" download of a fixture) into a Lumen fixture type.
//! What Lumen cannot express is simplified and reported as a warning: a channel with several kinds of capabilities
//! gets the function of its main one, fine channels that do not follow their coarse channel stay separate generic
//! channels.

use std::collections::HashSet;

use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;

use lumen_application::library::Converted;
use lumen_application::{AppError, AppResult};
use lumen_domain::library::{
    ChannelDefinition, ChannelFunction, ChannelRange, FixtureCategory, FixtureType, Mode, PhysicalProperties,
};

const PIXEL_KEY: &str = "$pixelKey";

fn color_function(color: &str) -> ChannelFunction {
    match color {
        "Red" => ChannelFunction::Red,
        "Green" => ChannelFunction::Green,
        "Blue" => ChannelFunction::Blue,
        "White" => ChannelFunction::White,
        "Warm White" => ChannelFunction::WarmWhite,
        "Cold White" => ChannelFunction::ColdWhite,
        "Amber" => ChannelFunction::Amber,
        "UV" => ChannelFunction::Uv,
        "Lime" => ChannelFunction::Lime,
        "Cyan" => ChannelFunction::Cyan,
        "Magenta" => ChannelFunction::Magenta,
        "Yellow" => ChannelFunction::Yellow,
        _ => ChannelFunction::Generic,
    }
}

const CATEGORIES: [(&str, FixtureCategory); 10] = [
    ("Moving Head", FixtureCategory::MovingHead),
    ("Scanner", FixtureCategory::Scanner),
    ("Barrel Scanner", FixtureCategory::Scanner),
    ("Pixel Bar", FixtureCategory::Bar),
    ("Dimmer", FixtureCategory::Dimmer),
    ("Strobe", FixtureCategory::Strobe),
    ("Blinder", FixtureCategory::Strobe),
    ("Smoke", FixtureCategory::Fog),
    ("Hazer", FixtureCategory::Fog),
    ("Color Changer", FixtureCategory::Par),
];

static NULL: Value = Value::Null;

/// `manufacturer`: the fixture file itself does not contain it.
pub fn convert(json: &str, manufacturer: &str) -> AppResult<Converted> {
    let root: Value =
        serde_json::from_str(json).map_err(|e| AppError::invalid(format!("This is not a JSON file: {e}")))?;
    if !root.is_object() || !root["modes"].is_array() || !root["name"].is_string() {
        return Err(AppError::invalid("This is not a fixture of the Open Fixture Library (name and modes are missing)"));
    }
    if manufacturer.trim().is_empty() {
        return Err(AppError::invalid("manufacturer is missing"));
    }
    let mut converter = Converter { pixel_keys: pixel_keys(&root["matrix"]), root: &root, warnings: Vec::new(), channel_key: String::new() };
    Ok(converter.convert(manufacturer.trim()))
}

/// A position in a mode: a channel of the fixture, a channel of a head, or an unused DMX channel.
struct Slot<'a> {
    key: Option<String>,
    definition: Option<&'a Value>,
    head: u32,
}

struct Converter<'a> {
    root: &'a Value,
    warnings: Vec<String>,
    pixel_keys: Vec<String>,
    /// key of the channel being converted: a capability without "wheel" belongs to the wheel of that name
    channel_key: String,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}

fn object(value: &Value) -> Option<&Map<String, Value>> {
    value.as_object()
}

fn items(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or(&[])
}

impl<'a> Converter<'a> {
    fn warn(&mut self, warning: String) {
        if !self.warnings.contains(&warning) {
            self.warnings.push(warning);
        }
    }

    fn convert(&mut self, manufacturer: &str) -> Converted {
        let model = text(&self.root["name"]).to_string();
        let mut modes = Vec::new();
        let mut names = HashSet::new();
        for mode in items(&self.root["modes"]) {
            let mut name = mode["shortName"].as_str().unwrap_or_else(|| text(&mode["name"])).to_string();
            if !names.insert(name.clone()) {
                name = text(&mode["name"]).to_string();
            }
            let channels = self.channels(mode, &name);
            modes.push(Mode::new(name, channels));
        }
        let fixture_type = FixtureType {
            id: slug(&format!("{manufacturer} {model}")),
            manufacturer: manufacturer.to_string(),
            model,
            category: self.category(),
            physical: self.physical(),
            modes,
        };
        Converted { fixture_type, warnings: std::mem::take(&mut self.warnings) }
    }

    fn channels(&mut self, mode: &Value, mode_name: &str) -> Vec<ChannelDefinition> {
        let mut slots: Vec<Slot<'a>> = Vec::new();
        for entry in items(&mode["channels"]) {
            match entry {
                Value::Null => slots.push(Slot { key: None, definition: None, head: 0 }),
                Value::String(key) => slots.push(self.slot(key)),
                Value::Object(map) if map.get("insert").and_then(Value::as_str) == Some("matrixChannels") => {
                    let inserted = self.matrix_slots(entry, mode_name);
                    slots.extend(inserted);
                }
                _ => self.warn(format!("Mode '{mode_name}': an entry of its channel list is not understood and left out")),
            }
        }
        let mut result: Vec<ChannelDefinition> = Vec::new();
        let mut used = HashSet::new();
        for i in 0..slots.len() {
            let slot = &slots[i];
            let Some(key) = slot.key.clone() else {
                result.push(generic("Unused", slot.head, &mut used));
                continue;
            };
            if let Some(coarse) = self.fine_of(&key) {
                let follows = i > 0
                    && slots[i - 1].key.as_deref() == Some(coarse.as_str())
                    && slots[i - 1].head == slot.head
                    && result.last().is_some_and(|c| c.resolution == ChannelDefinition::RESOLUTION_8_BIT);
                if follows {
                    let last = result.last_mut().expect("checked above");
                    last.resolution = ChannelDefinition::RESOLUTION_16_BIT;
                    last.default_value *= 257;
                } else {
                    self.warn(format!(
                        "Mode '{mode_name}': fine channel '{key}' does not follow its coarse channel – it stays a channel of its own"
                    ));
                    result.push(generic(&display_key(Some(&key)), slot.head, &mut used));
                }
                continue;
            }
            match slot.definition {
                None => {
                    self.warn(format!("Mode '{mode_name}': unknown channel '{key}' – kept as generic channel"));
                    result.push(generic(&display_key(Some(&key)), slot.head, &mut used));
                }
                Some(definition) => {
                    let channel = self.channel(&key, definition, slot.head, &mut used);
                    result.push(channel);
                }
            }
        }
        result
    }

    fn slot(&self, key: &str) -> Slot<'a> {
        if let Some(definition) = self.root["availableChannels"].get(key) {
            return Slot { key: Some(key.to_string()), definition: Some(definition), head: 0 };
        }
        // a template channel listed with its pixel key, e.g. "Red 3"
        if let Some(templates) = object(&self.root["templateChannels"]) {
            for (name, definition) in templates {
                let Some((before, after)) = name.split_once(PIXEL_KEY) else { continue };
                if key.len() > before.len() + after.len() && key.starts_with(before) && key.ends_with(after) {
                    let pixel = &key[before.len()..key.len() - after.len()];
                    if let Some(index) = self.pixel_keys.iter().position(|k| k == pixel) {
                        return Slot { key: Some(name.clone()), definition: Some(definition), head: index as u32 + 1 };
                    }
                }
            }
        }
        Slot { key: Some(key.to_string()), definition: None, head: 0 }
    }

    fn matrix_slots(&mut self, insert: &Value, mode_name: &str) -> Vec<Slot<'a>> {
        let mut pixels: Vec<String> = Vec::new();
        let repeat_for = &insert["repeatFor"];
        if let Some(list) = repeat_for.as_array() {
            pixels.extend(list.iter().map(|k| text(k).to_string()));
        } else {
            pixels.extend(self.pixel_keys.iter().cloned());
            if text(repeat_for).starts_with("eachPixelGroup") {
                self.warn(format!("Mode '{mode_name}': pixel groups are imported as single pixels"));
            }
        }
        let templates: Vec<String> = items(&insert["templateChannels"]).iter().map(|t| text(t).to_string()).collect();
        let per_channel = text(&insert["channelOrder"]) == "perChannel";
        let (outer, inner) = if per_channel { (templates.len(), pixels.len()) } else { (pixels.len(), templates.len()) };
        let mut result = Vec::new();
        for o in 0..outer {
            for i in 0..inner {
                let template = &templates[if per_channel { o } else { i }];
                let pixel = if per_channel { i } else { o };
                let head = self.pixel_keys.iter().position(|k| *k == pixels[pixel]).map(|p| p + 1).unwrap_or(pixel + 1);
                result.push(Slot {
                    key: Some(template.clone()),
                    definition: self.root["templateChannels"].get(template),
                    head: head as u32,
                });
            }
        }
        result
    }

    /// The coarse channel a fine channel belongs to, if the key is a fine channel alias.
    fn fine_of(&self, key: &str) -> Option<String> {
        for section in ["availableChannels", "templateChannels"] {
            if let Some(channels) = object(&self.root[section]) {
                for (name, channel) in channels {
                    if items(&channel["fineChannelAliases"]).iter().any(|alias| text(alias) == key) {
                        return Some(name.clone());
                    }
                }
            }
        }
        None
    }

    fn channel(&mut self, key: &str, definition: &Value, head: u32, used: &mut HashSet<String>) -> ChannelDefinition {
        self.channel_key = display_key(Some(key));
        let capabilities = capabilities(definition);
        let mut function = self.function(key, &capabilities);
        let mut name = None;
        if function == ChannelFunction::Generic || !used.insert(format!("{}@{head}", function.id())) {
            // a function twice in one head would be the same attribute: the second one becomes generic
            function = ChannelFunction::Generic;
            name = Some(unique_name(&display_key(Some(key)), head, used));
        }
        let ranges = if capabilities.len() > 1 { self.ranges(&capabilities) } else { vec![] };
        let invert = capabilities.len() == 1
            && kind(capabilities[0]) == "Intensity"
            && text(&capabilities[0]["brightnessEnd"]).eq_ignore_ascii_case("off");
        ChannelDefinition {
            function,
            name,
            resolution: ChannelDefinition::RESOLUTION_8_BIT,
            default_value: default_value(definition),
            invert,
            ranges,
            fade_behavior: None,
            head,
        }
    }

    /// The function of the capability that covers most of the DMX range, ignoring "no function".
    fn function(&mut self, key: &str, capabilities: &[&Value]) -> ChannelFunction {
        let mut main = None;
        let mut widest = -1;
        for capability in capabilities {
            if kind(capability) == "NoFunction" {
                continue;
            }
            let range = items(&capability["dmxRange"]);
            let width = if range.len() == 2 {
                range[1].as_i64().unwrap_or(0) - range[0].as_i64().unwrap_or(0)
            } else {
                255
            };
            if width > widest {
                widest = width;
                main = Some(*capability);
            }
        }
        let Some(main) = main else { return ChannelFunction::Generic };
        let mut kinds: Vec<&str> = Vec::new();
        for capability in capabilities {
            let k = kind(capability);
            if k != "NoFunction" && !kinds.contains(&k) {
                kinds.push(k);
            }
        }
        let function = self.function_of(main, capabilities);
        if kinds.len() > 1 && function != ChannelFunction::Generic {
            self.warn(format!(
                "Channel '{}' does several things ({}) – imported as {}, the rest shows as ranges",
                display_key(Some(key)),
                kinds.join(", "),
                function.id()
            ));
        }
        function
    }

    fn function_of(&self, capability: &Value, all: &[&Value]) -> ChannelFunction {
        match kind(capability) {
            "Intensity" => ChannelFunction::Dimmer,
            "ColorIntensity" => color_function(text(&capability["color"])),
            "ColorPreset" => ChannelFunction::ColorWheel,
            "ColorTemperature" => ChannelFunction::Cto,
            "WheelSlot" | "WheelShake" | "WheelRotation" => self.wheel_function(capability),
            "WheelSlotRotation" => ChannelFunction::GoboRotation,
            "Pan" | "PanContinuous" => ChannelFunction::Pan,
            "Tilt" | "TiltContinuous" => ChannelFunction::Tilt,
            "PanTiltSpeed" | "Speed" | "EffectSpeed" | "EffectDuration" => ChannelFunction::Speed,
            "ShutterStrobe" => {
                let only_open_closed = all
                    .iter()
                    .filter(|c| kind(c) == "ShutterStrobe")
                    .all(|c| matches!(text(&c["shutterEffect"]), "Open" | "Closed"));
                if only_open_closed { ChannelFunction::Shutter } else { ChannelFunction::Strobe }
            }
            "StrobeSpeed" | "StrobeDuration" => ChannelFunction::Strobe,
            "Prism" | "PrismRotation" => ChannelFunction::Prism,
            "Focus" => ChannelFunction::Focus,
            "Zoom" => ChannelFunction::Zoom,
            "Iris" | "IrisEffect" => ChannelFunction::Iris,
            "Fog" | "FogOutput" | "FogType" => ChannelFunction::Fog,
            "Effect" => ChannelFunction::Program,
            "Maintenance" => {
                if all.iter().any(|c| text(&c["comment"]).to_lowercase().contains("reset")) {
                    ChannelFunction::Reset
                } else {
                    ChannelFunction::Macro
                }
            }
            _ => ChannelFunction::Generic,
        }
    }

    /// Color wheel, gobo wheel or prism, by the kind of slots of the wheel.
    fn wheel_function(&self, capability: &Value) -> ChannelFunction {
        for slot in items(&self.wheel(capability)["slots"]) {
            match text(&slot["type"]) {
                "Color" => return ChannelFunction::ColorWheel,
                "Gobo" | "AnimationGoboStart" => return ChannelFunction::Gobo,
                "Prism" => return ChannelFunction::Prism,
                _ => {}
            }
        }
        ChannelFunction::Generic
    }

    fn wheel(&self, capability: &Value) -> &'a Value {
        let name = capability["wheel"].as_str().unwrap_or(&self.channel_key);
        let wheels = &self.root["wheels"];
        if let Some(wheel) = wheels.get(name) {
            return wheel;
        }
        match object(wheels) {
            Some(map) if map.len() == 1 => map.values().next().unwrap_or(&NULL),
            _ => &NULL,
        }
    }

    fn ranges(&self, capabilities: &[&Value]) -> Vec<ChannelRange> {
        let mut result = Vec::new();
        for capability in capabilities {
            let range = items(&capability["dmxRange"]);
            if range.len() != 2 {
                continue;
            }
            let from = range[0].as_i64().unwrap_or(-1);
            let to = range[1].as_i64().unwrap_or(-1);
            if from < 0 || to > 255 || from > to {
                continue; // 16-bit ranges have no place in the 8-bit ranges of Lumen
            }
            result.push(ChannelRange {
                from: from as i32,
                to: to as i32,
                label: self.label(capability),
                color: self.color(capability),
            });
        }
        result
    }

    fn label(&self, capability: &Value) -> String {
        let comment = text(&capability["comment"]);
        let kind = kind(capability);
        let base = match kind {
            "WheelSlot" => self.slot_name(capability),
            "ShutterStrobe" => capability["shutterEffect"].as_str().unwrap_or(kind).to_string(),
            "ColorPreset" | "NoFunction" if comment.is_empty() => {
                if kind == "NoFunction" { "No function".into() } else { "Color".into() }
            }
            "ColorPreset" | "NoFunction" => comment.to_string(),
            _ => words(kind),
        };
        if comment.is_empty() || comment == base { base } else { format!("{base} – {comment}") }
    }

    fn wheel_slot(&self, capability: &Value) -> (Option<&'a Value>, f64) {
        let slots = items(&self.wheel(capability)["slots"]);
        let number = capability["slotNumber"].as_f64().unwrap_or(0.0);
        let index = number.floor() as i64 - 1;
        let slot = (index >= 0 && (index as usize) < slots.len()).then(|| &slots[index as usize]);
        (slot, number)
    }

    fn slot_name(&self, capability: &Value) -> String {
        match self.wheel_slot(capability) {
            (Some(slot), _) => match slot["name"].as_str() {
                Some(name) => name.to_string(),
                None => words(slot["type"].as_str().unwrap_or("Slot")),
            },
            (None, number) => format!("Slot {}", java_double(number)),
        }
    }

    fn color(&self, capability: &Value) -> Option<String> {
        if let Some(first) = items(&capability["colors"]).first() {
            return Some(text(first).to_lowercase());
        }
        if kind(capability) == "WheelSlot"
            && let (Some(slot), _) = self.wheel_slot(capability)
        {
            if let Some(first) = items(&slot["colors"]).first() {
                return Some(text(first).to_lowercase());
            }
            if text(&slot["type"]) == "Open" {
                return Some("#ffffff".into());
            }
        }
        None
    }

    fn category(&self) -> FixtureCategory {
        for category in items(&self.root["categories"]) {
            if let Some((_, mapped)) = CATEGORIES.iter().find(|(name, _)| *name == text(category)) {
                return *mapped;
            }
        }
        FixtureCategory::Other
    }

    fn physical(&self) -> PhysicalProperties {
        let focus = &self.root["physical"]["focus"];
        let degrees = |v: &Value| v.as_f64().map(|d| d as i32).filter(|d| *d > 0);
        PhysicalProperties { pan_range: degrees(&focus["panMax"]), tilt_range: degrees(&focus["tiltMax"]) }
    }
}

fn capabilities(definition: &Value) -> Vec<&Value> {
    let mut result = Vec::new();
    if let Some(capability) = definition.get("capability") {
        result.push(capability);
    }
    result.extend(items(&definition["capabilities"]));
    result
}

fn generic(name: &str, head: u32, used: &mut HashSet<String>) -> ChannelDefinition {
    ChannelDefinition { name: Some(unique_name(name, head, used)), head, ..ChannelDefinition::simple(ChannelFunction::Generic) }
}

fn unique_name(name: &str, head: u32, used: &mut HashSet<String>) -> String {
    let mut candidate = name.to_string();
    let mut i = 2;
    while !used.insert(format!("generic:{candidate}@{head}")) {
        candidate = format!("{name} {i}");
        i += 1;
    }
    candidate
}

fn default_value(definition: &Value) -> i32 {
    let value = &definition["defaultValue"];
    if let Some(number) = value.as_f64() {
        return (number as i64).clamp(0, 255) as i32;
    }
    match text(value).strip_suffix('%').map(str::parse::<f64>) {
        Some(Ok(percent)) => (percent * 2.55).round() as i32,
        _ => 0,
    }
}

/// Pixel keys of the matrix in order (z, y, x), or the numbers of `pixelCount`.
fn pixel_keys(matrix: &Value) -> Vec<String> {
    if let Some(layers) = matrix["pixelKeys"].as_array() {
        return layers
            .iter()
            .flat_map(|layer| items(layer).iter())
            .flat_map(|row| items(row).iter())
            .filter(|key| !key.is_null())
            .map(|key| text(key).to_string())
            .collect();
    }
    if let Some(dimensions) = matrix["pixelCount"].as_array() {
        let count: i64 = dimensions.iter().map(|d| d.as_i64().unwrap_or(1).max(1)).product();
        return (1..=count).map(|i| i.to_string()).collect();
    }
    vec![]
}

fn kind(capability: &Value) -> &str {
    text(&capability["type"])
}

/// A channel key for display: without the pixel key placeholder.
fn display_key(key: Option<&str>) -> String {
    key.map(|k| k.replace(PIXEL_KEY, "").trim().to_string()).unwrap_or_else(|| "Channel".into())
}

/// "ShutterStrobe" → "Shutter strobe".
fn words(camel_case: &str) -> String {
    let mut spaced = String::new();
    let mut previous_lower = false;
    for c in camel_case.chars() {
        if c.is_ascii_uppercase() && previous_lower {
            spaced.push(' ');
        }
        previous_lower = c.is_ascii_lowercase();
        spaced.extend(c.to_lowercase());
    }
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => spaced,
    }
}

/// 3.0 → "3.0", 2.5 → "2.5", like Java prints doubles.
fn java_double(value: f64) -> String {
    if value.fract() == 0.0 { format!("{value:.1}") } else { value.to_string() }
}

/// "Cameo Flat PAR 1.0" → "cameo-flat-par-1-0".
pub fn slug(text: &str) -> String {
    let ascii: String = text.nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect();
    let mut result = String::new();
    for c in ascii.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            result.push(c);
        } else if !result.ends_with('-') {
            result.push('-');
        }
    }
    result.trim_matches('-').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slug("Cameo Flat PAR 1.0"), "cameo-flat-par-1-0");
        assert_eq!(slug("Éclairage"), "eclairage");
    }

    #[test]
    fn words_of_camel_case() {
        assert_eq!(words("ShutterStrobe"), "Shutter strobe");
    }

    #[test]
    fn converts_a_simple_fixture() {
        let json = r##"{
          "name": "Flat PAR",
          "categories": ["Color Changer"],
          "availableChannels": {
            "Dimmer": { "fineChannelAliases": ["Dimmer fine"], "capability": { "type": "Intensity" } },
            "Red": { "capability": { "type": "ColorIntensity", "color": "Red" } },
            "Strobe": { "capabilities": [
              { "dmxRange": [0, 9], "type": "ShutterStrobe", "shutterEffect": "Open" },
              { "dmxRange": [10, 255], "type": "ShutterStrobe", "shutterEffect": "Strobe" }
            ] }
          },
          "modes": [ { "name": "5 channel", "shortName": "5ch", "channels": ["Dimmer", "Dimmer fine", "Red", null, "Strobe"] } ]
        }"##;
        let converted = convert(json, "Cameo").unwrap();
        let fixture = converted.fixture_type;
        assert_eq!(fixture.id, "cameo-flat-par");
        assert_eq!(fixture.category, FixtureCategory::Par);
        let channels = &fixture.modes[0].channels;
        assert_eq!(fixture.modes[0].name, "5ch");
        assert_eq!(channels[0].resolution, 16);
        assert_eq!(channels[1].function, ChannelFunction::Red);
        assert_eq!(channels[2].name.as_deref(), Some("Unused"));
        assert_eq!(channels[3].function, ChannelFunction::Strobe);
        assert_eq!(channels[3].ranges[0].label, "Open");
    }
}
