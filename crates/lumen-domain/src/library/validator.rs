//! Semantic validation of a fixture type. Returns all issues found instead of stopping at the first one.

use std::collections::HashSet;

use super::{ChannelDefinition, ChannelFunction, ChannelRange, FixtureType, LibraryIssue, Mode};

pub const DMX_UNIVERSE_SIZE: usize = 512;

fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.split('-').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn is_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn validate_fixture_type(fixture: &FixtureType, source: &str) -> Vec<LibraryIssue> {
    let mut issues = Vec::new();
    let id = Some(fixture.id.as_str());
    let error = |issues: &mut Vec<LibraryIssue>, message: String| issues.push(LibraryIssue::error(source, id, message));

    if !is_valid_id(&fixture.id) {
        error(
            &mut issues,
            format!("Invalid id '{}': only lowercase letters, digits and hyphens are allowed", fixture.id),
        );
    }
    if fixture.manufacturer.trim().is_empty() {
        error(&mut issues, "manufacturer is missing".into());
    }
    if fixture.model.trim().is_empty() {
        error(&mut issues, "model is missing".into());
    }
    if fixture.modes.is_empty() {
        error(&mut issues, "At least one mode is required".into());
    }

    let mut mode_names = HashSet::new();
    for mode in &fixture.modes {
        if mode.name.trim().is_empty() {
            error(&mut issues, "Mode without name".into());
        } else if !mode_names.insert(mode.name.as_str()) {
            error(&mut issues, format!("Mode '{}' is defined twice", mode.name));
        }
        validate_mode(mode, source, id, &mut issues);
    }
    issues
}

fn validate_mode(mode: &Mode, source: &str, id: Option<&str>, issues: &mut Vec<LibraryIssue>) {
    let prefix = format!("Mode '{}': ", mode.name);
    if mode.channels.is_empty() {
        issues.push(LibraryIssue::error(source, id, format!("{prefix}at least one channel is required")));
    }
    if mode.dmx_channel_count() > DMX_UNIVERSE_SIZE {
        issues.push(LibraryIssue::error(
            source,
            id,
            format!("{prefix}occupies {} channels, maximum is {DMX_UNIVERSE_SIZE}", mode.dmx_channel_count()),
        ));
    }
    // the same function on different heads of a multi-pixel fixture is fine
    let mut seen = HashSet::new();
    for (i, channel) in mode.channels.iter().enumerate() {
        let channel_prefix = format!("{prefix}channel {} ({}): ", i + 1, channel.function.id());
        if channel.function != ChannelFunction::Generic && !seen.insert(channel.attribute()) {
            issues.push(LibraryIssue::warning(source, id, format!("{channel_prefix}function occurs more than once")));
        }
        validate_channel(channel, &channel_prefix, source, id, issues);
    }
}

fn validate_channel(
    channel: &ChannelDefinition,
    prefix: &str,
    source: &str,
    id: Option<&str>,
    issues: &mut Vec<LibraryIssue>,
) {
    if channel.function == ChannelFunction::Generic
        && channel.name.as_deref().map(str::trim).unwrap_or("").is_empty()
    {
        issues.push(LibraryIssue::error(source, id, format!("{prefix}generic channels need a name")));
    }
    if channel.resolution != ChannelDefinition::RESOLUTION_8_BIT
        && channel.resolution != ChannelDefinition::RESOLUTION_16_BIT
    {
        issues.push(LibraryIssue::error(
            source,
            id,
            format!("{prefix}resolution must be 8 or 16, was {}", channel.resolution),
        ));
        return;
    }
    if channel.default_value < 0 || channel.default_value > channel.max_value() {
        issues.push(LibraryIssue::error(
            source,
            id,
            format!("{prefix}default must be between 0 and {}, was {}", channel.max_value(), channel.default_value),
        ));
    }
    validate_ranges(&channel.ranges, prefix, source, id, issues);
}

fn validate_ranges(ranges: &[ChannelRange], prefix: &str, source: &str, id: Option<&str>, issues: &mut Vec<LibraryIssue>) {
    for range in ranges {
        let range_text = format!("range {}–{} ('{}'): ", range.from, range.to, range.label);
        if range.from < 0 || range.to > 255 || range.from > range.to {
            issues.push(LibraryIssue::error(source, id, format!("{prefix}{range_text}from/to must be 0–255 and from ≤ to")));
        }
        if range.label.trim().is_empty() {
            issues.push(LibraryIssue::error(source, id, format!("{prefix}{range_text}label is missing")));
        }
        if let Some(color) = &range.color {
            if !is_color(color) {
                issues.push(LibraryIssue::error(
                    source,
                    id,
                    format!("{prefix}{range_text}color '{color}' must have the format #rrggbb"),
                ));
            }
        }
    }
    let mut sorted: Vec<&ChannelRange> = ranges.iter().collect();
    sorted.sort_by_key(|r| r.from);
    for pair in sorted.windows(2) {
        if pair[1].from <= pair[0].to {
            issues.push(LibraryIssue::error(
                source,
                id,
                format!("{prefix}ranges '{}' and '{}' overlap", pair[0].label, pair[1].label),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{FixtureCategory, PhysicalProperties};

    fn fixture(id: &str, modes: Vec<Mode>) -> FixtureType {
        FixtureType {
            id: id.into(),
            manufacturer: "Generic".into(),
            model: "PAR".into(),
            category: FixtureCategory::Par,
            physical: PhysicalProperties::default(),
            modes,
        }
    }

    #[test]
    fn valid_fixture_has_no_issues() {
        let mode = Mode::new("3ch", vec![ChannelDefinition::simple(ChannelFunction::Red)]);
        assert!(validate_fixture_type(&fixture("generic-par", vec![mode]), "x.yml").is_empty());
    }

    #[test]
    fn reports_all_problems() {
        let mut channel = ChannelDefinition::simple(ChannelFunction::Red);
        channel.ranges = vec![
            ChannelRange { from: 0, to: 10, label: "a".into(), color: Some("red".into()) },
            ChannelRange { from: 5, to: 20, label: "b".into(), color: None },
        ];
        let mode = Mode::new("m", vec![channel.clone(), channel]);
        let issues = validate_fixture_type(&fixture("Bad_Id", vec![mode]), "x.yml");
        let messages: Vec<_> = issues.iter().map(|i| i.message.as_str()).collect();
        assert!(messages.iter().any(|m| m.starts_with("Invalid id")));
        assert!(messages.iter().any(|m| m.contains("must have the format")));
        assert!(messages.iter().any(|m| m.contains("overlap")));
        assert!(messages.iter().any(|m| m.contains("occurs more than once")));
    }
}
