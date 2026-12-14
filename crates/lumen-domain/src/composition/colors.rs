//! How a fixture shows a color: by mixing red, green and blue, by subtracting cyan, magenta and yellow, or with a
//! slot of its color wheel. Turns a wanted color into the values the fixture needs.

use super::Color;
use crate::library::{Attribute, ChannelDefinition, ChannelFunction, Mode};
use crate::output::FixtureValues;

/// A slot further away in hue than this does not count as the color (red and orange are 18° apart).
const MAX_HUE_DISTANCE: f64 = 30.0;
/// Below this saturation a slot is white or open, not a color.
const MIN_SATURATION: f64 = 0.4;

/// How the fixture makes colors; the first that applies wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mixing {
    Rgb,
    Cmy,
    Wheel,
    None,
}

/// A slot of a color wheel with a color of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct WheelSlot {
    pub label: String,
    pub color: Color,
    /// the normalized channel value in the middle of the slot
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FixtureColors {
    mixing: Mixing,
    others: Vec<Attribute>,
    slots: Vec<WheelSlot>,
}

fn other_emitters() -> [Attribute; 6] {
    use ChannelFunction::*;
    [White, WarmWhite, ColdWhite, Amber, Uv, Lime].map(Attribute::of)
}

impl FixtureColors {
    pub fn of(mode: &Mode) -> Self {
        use ChannelFunction::*;
        let attributes = mode.attributes();
        let has_all = |functions: [ChannelFunction; 3]| functions.iter().all(|f| attributes.contains(&Attribute::of(*f)));
        if has_all([Red, Green, Blue]) {
            let others = other_emitters().into_iter().filter(|a| attributes.contains(a)).collect();
            return Self { mixing: Mixing::Rgb, others, slots: Vec::new() };
        }
        if has_all([Cyan, Magenta, Yellow]) {
            return Self { mixing: Mixing::Cmy, others: Vec::new(), slots: Vec::new() };
        }
        let slots = mode
            .channels
            .iter()
            .find(|c| c.function == ColorWheel && c.head == 0)
            .map(slots_of)
            .unwrap_or_default();
        let mixing = if slots.is_empty() { Mixing::None } else { Mixing::Wheel };
        Self { mixing, others: Vec::new(), slots }
    }

    pub fn mixing(&self) -> Mixing {
        self.mixing
    }

    pub fn can_show_colors(&self) -> bool {
        self.mixing != Mixing::None
    }

    /// The colored slots of the wheel, empty for other fixtures.
    pub fn wheel_slots(&self) -> &[WheelSlot] {
        &self.slots
    }

    /// The values that show the color: red/green/blue with other emitters off, cyan/magenta/yellow, or the wheel
    /// slot closest in hue – none if no slot is close enough.
    pub fn values_for(&self, color: Color) -> Option<FixtureValues> {
        use ChannelFunction::*;
        match self.mixing {
            Mixing::Rgb => {
                let mut values = FixtureValues::of([
                    (Attribute::of(Red), color.red),
                    (Attribute::of(Green), color.green),
                    (Attribute::of(Blue), color.blue),
                ]);
                for other in &self.others {
                    values.set(other.clone(), 0.0);
                }
                Some(values)
            }
            Mixing::Cmy => Some(cmy(color)),
            Mixing::Wheel => self.slot_for(color).map(|slot| FixtureValues::of([(Attribute::of(ColorWheel), slot.value)])),
            Mixing::None => None,
        }
    }

    /// The colored slot closest in hue, if it is within 30°. White and grey have no hue, so they match no slot.
    pub fn slot_for(&self, color: Color) -> Option<&WheelSlot> {
        if saturation(color) < MIN_SATURATION {
            return None;
        }
        let wanted = hue(color);
        self.slots
            .iter()
            .filter(|slot| saturation(slot.color) >= MIN_SATURATION)
            .map(|slot| (slot, hue_distance(wanted, hue(slot.color))))
            .filter(|(_, distance)| *distance <= MAX_HUE_DISTANCE)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(slot, _)| slot)
    }
}

/// The slots of a wheel that show one color: they have a color, and are no transition between two ("Blue → cyan").
fn slots_of(wheel: &ChannelDefinition) -> Vec<WheelSlot> {
    wheel
        .ranges
        .iter()
        .filter(|range| !range.label.contains('→'))
        .filter_map(|range| {
            let color = Color::parse_hex(range.color.as_deref()?)?;
            Some(WheelSlot {
                label: range.label.trim().to_string(),
                color,
                value: f64::from(range.from + range.to) / 2.0 / 255.0,
            })
        })
        .collect()
}

/// Cyan, magenta and yellow filters for an RGB color.
pub fn cmy(color: Color) -> FixtureValues {
    use ChannelFunction::*;
    FixtureValues::of([
        (Attribute::of(Cyan), 1.0 - color.red),
        (Attribute::of(Magenta), 1.0 - color.green),
        (Attribute::of(Yellow), 1.0 - color.blue),
    ])
}

/// Hue in degrees, 0–360.
pub fn hue(color: Color) -> f64 {
    let max = color.red.max(color.green).max(color.blue);
    let min = color.red.min(color.green).min(color.blue);
    let delta = max - min;
    if delta == 0.0 {
        return 0.0;
    }
    let hue = if max == color.red {
        ((color.green - color.blue) / delta) % 6.0
    } else if max == color.green {
        (color.blue - color.red) / delta + 2.0
    } else {
        (color.red - color.green) / delta + 4.0
    };
    (hue * 60.0 + 360.0) % 360.0
}

pub fn saturation(color: Color) -> f64 {
    let max = color.red.max(color.green).max(color.blue);
    let min = color.red.min(color.green).min(color.blue);
    if max == 0.0 { 0.0 } else { (max - min) / max }
}

fn hue_distance(a: f64, b: f64) -> f64 {
    let distance = (a - b).abs() % 360.0;
    distance.min(360.0 - distance)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::ChannelRange;

    #[test]
    fn wheel_slot_closest_in_hue() {
        let mut wheel = ChannelDefinition::simple(ChannelFunction::ColorWheel);
        let range = |from, to, label: &str, color: &str| ChannelRange {
            from,
            to,
            label: label.into(),
            color: Some(color.into()),
        };
        wheel.ranges = vec![
            range(0, 9, "Open", "#ffffff"),
            range(10, 19, "Red", "#ff0000"),
            range(20, 29, "Red → blue", "#800080"),
            range(30, 39, "Blue", "#0000ff"),
        ];
        let colors = FixtureColors::of(&Mode::new("m", vec![wheel]));
        assert_eq!(colors.mixing(), Mixing::Wheel);
        assert_eq!(colors.wheel_slots().len(), 3);
        assert_eq!(colors.slot_for(Color::new(1.0, 0.2, 0.0).unwrap()).unwrap().label, "Red");
        assert!(colors.slot_for(Color::new(0.0, 1.0, 0.0).unwrap()).is_none());
        assert!(colors.slot_for(Color::new(1.0, 1.0, 1.0).unwrap()).is_none());
    }
}
