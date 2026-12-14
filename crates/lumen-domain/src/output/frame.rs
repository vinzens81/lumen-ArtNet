use std::collections::HashMap;

use super::{FixtureValues, ValueMap};
use crate::library::{Attribute, ChannelDefinition, ChannelFunction, Mode};
use crate::project::{FixtureId, PositionLimits, UniverseId};

/// The 512 channel values of one DMX universe.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct DmxFrame(Box<[u8; DmxFrame::SIZE]>);

impl std::fmt::Debug for DmxFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let used: Vec<_> = self.0.iter().enumerate().filter(|(_, v)| **v != 0).map(|(i, v)| (i + 1, *v)).collect();
        f.debug_tuple("DmxFrame").field(&used).finish()
    }
}

impl Default for DmxFrame {
    fn default() -> Self {
        Self::black()
    }
}

impl DmxFrame {
    pub const SIZE: usize = 512;

    pub fn black() -> Self {
        Self(Box::new([0; Self::SIZE]))
    }

    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut data = [0u8; Self::SIZE];
        let len = bytes.len().min(Self::SIZE);
        data[..len].copy_from_slice(&bytes[..len]);
        Self(Box::new(data))
    }

    /// Value of a channel (1–512) as 0–255; 0 outside the universe.
    pub fn get(&self, channel: usize) -> u8 {
        if (1..=Self::SIZE).contains(&channel) { self.0[channel - 1] } else { 0 }
    }

    /// Sets a channel (1–512); values outside the universe are ignored.
    pub fn set(&mut self, channel: i64, value: i64) {
        if channel >= 1 && channel <= Self::SIZE as i64 {
            self.0[channel as usize - 1] = value.clamp(0, 255) as u8;
        }
    }

    /// The raw data, index 0 = channel 1.
    pub fn bytes(&self) -> &[u8; Self::SIZE] {
        &self.0
    }
}

/// Everything the renderer needs to know about a patched fixture.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderFixture {
    pub fixture_id: FixtureId,
    pub universe_id: UniverseId,
    /// DMX start address (1–512)
    pub address: u32,
    pub mode: Mode,
    /// allowed range of pan and tilt in the show (not for the programmer)
    pub limits: Option<PositionLimits>,
}

/// Channels scaled by the virtual dimmer of fixtures without a dimmer channel.
fn is_additive_color(function: ChannelFunction) -> bool {
    use ChannelFunction::*;
    matches!(function, Red | Green | Blue | White | WarmWhite | ColdWhite | Amber | Uv | Lime)
}

/// Rounds like Java's `Math.round` for the non-negative values used here.
fn round(value: f64) -> i64 {
    (value + 0.5).floor() as i64
}

/// Maps normalized fixture values to DMX frames: channel offsets, 8/16 bit, defaults, inversion, the virtual dimmer
/// for fixtures without a dimmer channel and the grand master. A channel of a head takes the head's value (`red@3`),
/// otherwise the value of the whole fixture (`red`).
///
/// Every given universe gets a frame, even without fixtures. Fixtures are written in list order, so later fixtures
/// overwrite earlier ones where they overlap. `master` (0.0–1.0) scales all intensities.
pub fn render(
    universe_ids: &[UniverseId],
    fixtures: &[RenderFixture],
    values: &ValueMap,
    master: f64,
) -> HashMap<UniverseId, DmxFrame> {
    let mut frames: HashMap<UniverseId, DmxFrame> = universe_ids.iter().map(|id| (*id, DmxFrame::black())).collect();
    let empty = FixtureValues::default();
    for fixture in fixtures {
        if let Some(frame) = frames.get_mut(&fixture.universe_id) {
            render_fixture(frame, fixture, values.get(&fixture.fixture_id).unwrap_or(&empty), master);
        }
    }
    frames
}

fn render_fixture(frame: &mut DmxFrame, fixture: &RenderFixture, values: &FixtureValues, master: f64) {
    let mode = &fixture.mode;
    let virtual_dimmer = !mode.has_dimmer();
    let virtual_head_dimmers = mode.heads() > 0 && !mode.has_head_dimmers();
    let dimmer = Attribute::dimmer();
    let mut channel = fixture.address as i64;
    for definition in &mode.channels {
        let mut raw = value_of(values, &definition.attribute())
            .map(|value| round(value * definition.max_value() as f64))
            .unwrap_or(definition.default_value as i64);
        if definition.function == ChannelFunction::Dimmer {
            raw = round(raw as f64 * master);
        } else if virtual_dimmer && is_additive_color(definition.function) {
            let level = value_of(values, &dimmer.with_head(definition.head)).unwrap_or(0.0) * master;
            raw = round(raw as f64 * level);
        } else if virtual_head_dimmers && definition.head > 0 && is_additive_color(definition.function) {
            // the fixture's dimmer channel dims everything; a head's own level only lowers that head
            raw = round(raw as f64 * values.get(&dimmer.with_head(definition.head)).unwrap_or(1.0));
        }
        if definition.invert {
            raw = definition.max_value() as i64 - raw;
        }
        write(frame, channel, definition, raw);
        channel += definition.dmx_channel_count() as i64;
    }
}

/// The value of a head's attribute, falling back to the whole fixture's.
fn value_of(values: &FixtureValues, attribute: &Attribute) -> Option<f64> {
    let own = values.get(attribute);
    if own.is_some() || attribute.head() == 0 { own } else { values.get(&attribute.without_head()) }
}

fn write(frame: &mut DmxFrame, channel: i64, definition: &ChannelDefinition, raw: i64) {
    if definition.resolution == ChannelDefinition::RESOLUTION_16_BIT {
        frame.set(channel, raw >> 8);
        frame.set(channel + 1, raw & 0xFF);
    } else {
        frame.set(channel, raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb_mode() -> Mode {
        Mode::new(
            "3ch",
            vec![
                ChannelDefinition::simple(ChannelFunction::Red),
                ChannelDefinition::simple(ChannelFunction::Green),
                ChannelDefinition::simple(ChannelFunction::Blue),
            ],
        )
    }

    fn attr(id: &str) -> Attribute {
        Attribute::parse(id).unwrap()
    }

    #[test]
    fn virtual_dimmer_scales_colors_and_master() {
        let fixture = RenderFixture { fixture_id: 1, universe_id: 7, address: 10, mode: rgb_mode(), limits: None };
        let values: ValueMap = [(1, FixtureValues::of([(attr("dimmer"), 1.0), (attr("red"), 1.0), (attr("blue"), 0.5)]))].into();
        let frames = render(&[7], &[fixture], &values, 0.5);
        let frame = &frames[&7];
        assert_eq!(frame.get(10), 128);
        assert_eq!(frame.get(11), 0);
        assert_eq!(frame.get(12), 64);
    }

    #[test]
    fn sixteen_bit_and_invert() {
        let mut pan = ChannelDefinition::simple(ChannelFunction::Pan);
        pan.resolution = 16;
        let mut tilt = ChannelDefinition::simple(ChannelFunction::Tilt);
        tilt.invert = true;
        let mut dimmer = ChannelDefinition::simple(ChannelFunction::Dimmer);
        dimmer.default_value = 0;
        let mode = Mode::new("m", vec![dimmer, pan, tilt]);
        let fixture = RenderFixture { fixture_id: 1, universe_id: 1, address: 1, mode, limits: None };
        let values: ValueMap = [(1, FixtureValues::of([(attr("dimmer"), 1.0), (attr("pan"), 0.5), (attr("tilt"), 0.0)]))].into();
        let frame = &render(&[1], &[fixture], &values, 1.0)[&1];
        assert_eq!(frame.get(1), 255);
        assert_eq!((frame.get(2), frame.get(3)), (0x80, 0x00));
        assert_eq!(frame.get(4), 255);
    }

    #[test]
    fn head_values_fall_back_to_the_fixture() {
        let red = ChannelDefinition::simple(ChannelFunction::Red);
        let mode = Mode::new("2px", vec![red.for_head(1), red.for_head(2)]);
        let fixture = RenderFixture { fixture_id: 1, universe_id: 1, address: 1, mode, limits: None };
        let values: ValueMap =
            [(1, FixtureValues::of([(attr("dimmer"), 1.0), (attr("red"), 1.0), (attr("red@2"), 0.2)]))].into();
        let frame = &render(&[1], &[fixture], &values, 1.0)[&1];
        assert_eq!(frame.get(1), 255);
        assert_eq!(frame.get(2), 51);
    }
}
