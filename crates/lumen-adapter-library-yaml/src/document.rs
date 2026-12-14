//! Structure of a fixture type YAML file, mapped to the domain after reading and written back from it.

use serde::{Deserialize, Serialize};

use lumen_domain::library::{
    ChannelDefinition, ChannelFunction, ChannelRange, FadeBehavior, FixtureCategory, FixtureType, LibraryIssue, Mode,
    PhysicalProperties,
};

/// More heads than DMX channels in a universe make no sense.
pub const MAX_HEADS: u32 = 512;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureTypeDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manufacturer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical: Option<PhysicalDocument>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modes: Option<Vec<ModeDocument>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhysicalDocument {
    #[serde(rename = "pan-range", default, skip_serializing_if = "Option::is_none")]
    pub pan_range: Option<i32>,
    #[serde(rename = "tilt-range", default, skip_serializing_if = "Option::is_none")]
    pub tilt_range: Option<i32>,
}

/// `heads`: channels repeated per head of a multi-pixel fixture, after (or before) `channels`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModeDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<Vec<ChannelDocument>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heads: Option<HeadsDocument>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeadsDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<i64>,
    /// the heads come before the channels of the whole fixture
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<Vec<ChannelDocument>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<i32>,
    #[serde(rename = "default", default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invert: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ranges: Option<Vec<RangeDocument>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade: Option<String>,
    /// head of a multi-pixel fixture this channel belongs to (instead of a `heads` block)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RangeDocument {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// Maps a parsed document to the domain. Structural errors (missing required fields, unknown functions) are
/// collected as issues; semantic validation is done by the domain.
pub fn map(document: FixtureTypeDocument, source: &str) -> (Option<FixtureType>, Vec<LibraryIssue>) {
    let mut mapper = Mapper { source, issues: Vec::new(), type_id: None };
    let fixture_type = mapper.map_type(document);
    let failed = mapper.issues.iter().any(LibraryIssue::is_error);
    (if failed { None } else { Some(fixture_type) }, mapper.issues)
}

struct Mapper<'a> {
    source: &'a str,
    issues: Vec<LibraryIssue>,
    type_id: Option<String>,
}

fn allowed_categories() -> String {
    FixtureCategory::ALL.iter().map(|c| c.id()).collect::<Vec<_>>().join(", ")
}

impl Mapper<'_> {
    fn error(&mut self, message: impl Into<String>) {
        let issue = LibraryIssue::error(self.source, self.type_id.as_deref(), message);
        self.issues.push(issue);
    }

    fn map_type(&mut self, document: FixtureTypeDocument) -> FixtureType {
        self.type_id = document.id.clone().filter(|id| !id.trim().is_empty());
        if self.type_id.is_none() {
            self.error("id is missing");
        }
        let category = match document.category.as_deref() {
            None => {
                self.error(format!("category is missing (allowed: {})", allowed_categories()));
                FixtureCategory::Other
            }
            Some(id) => FixtureCategory::from_id(id).unwrap_or_else(|| {
                self.error(format!("Unknown category '{id}' (allowed: {})", allowed_categories()));
                FixtureCategory::Other
            }),
        };
        let physical = document
            .physical
            .map(|p| PhysicalProperties { pan_range: p.pan_range, tilt_range: p.tilt_range })
            .unwrap_or_default();
        let modes = document.modes.unwrap_or_default().into_iter().map(|m| self.map_mode(m)).collect();
        FixtureType {
            id: self.type_id.clone().unwrap_or_default(),
            manufacturer: document.manufacturer.unwrap_or_default(),
            model: document.model.unwrap_or_default(),
            category,
            physical,
            modes,
        }
    }

    fn map_mode(&mut self, mode: ModeDocument) -> Mode {
        let name = mode.name.unwrap_or_default();
        let mut channels: Vec<ChannelDefinition> =
            mode.channels.unwrap_or_default().into_iter().filter_map(|c| self.map_channel(c, &name)).collect();
        if let Some(heads) = mode.heads {
            let first = heads.first == Some(true);
            let repeated = self.map_heads(heads, &name);
            let at = if first { 0 } else { channels.len() };
            channels.splice(at..at, repeated);
        }
        Mode::new(name, channels)
    }

    /// The head channels repeated for every head, numbered from 1.
    fn map_heads(&mut self, heads: HeadsDocument, mode_name: &str) -> Vec<ChannelDefinition> {
        let count = heads.count.unwrap_or(0);
        if count < 1 || count > i64::from(MAX_HEADS) {
            self.error(format!("Mode '{mode_name}': heads.count must be between 1 and {MAX_HEADS}"));
            return vec![];
        }
        let per_head: Vec<ChannelDefinition> =
            heads.channels.unwrap_or_default().into_iter().filter_map(|c| self.map_channel(c, mode_name)).collect();
        if per_head.is_empty() {
            self.error(format!("Mode '{mode_name}': heads need channels"));
        }
        (1..=count as u32).flat_map(|head| per_head.iter().map(move |c| c.for_head(head))).collect()
    }

    fn map_channel(&mut self, channel: ChannelDocument, mode_name: &str) -> Option<ChannelDefinition> {
        let prefix = format!("Mode '{mode_name}': ");
        let Some(function_id) = channel.function else {
            self.error(format!("{prefix}channel without function"));
            return None;
        };
        let Some(function) = ChannelFunction::from_id(&function_id) else {
            self.error(format!("{prefix}unknown function '{function_id}'"));
            return None;
        };
        let fade_behavior = match channel.fade.as_deref() {
            None => None,
            Some("snap") => Some(FadeBehavior::Snap),
            Some("smooth") => Some(FadeBehavior::Smooth),
            Some(other) => {
                self.error(format!("{prefix}unknown fade '{other}' (allowed: snap, smooth)"));
                None
            }
        };
        let mut ranges = Vec::new();
        for range in channel.ranges.unwrap_or_default() {
            match (range.from, range.to) {
                (Some(from), Some(to)) => ranges.push(ChannelRange {
                    from,
                    to,
                    label: range.label.unwrap_or_default(),
                    color: range.color,
                }),
                _ => self.error(format!(
                    "{prefix}range '{}' needs from and to",
                    range.label.as_deref().unwrap_or("null")
                )),
            }
        }
        let head = channel.head.unwrap_or(0);
        if !(0..=i64::from(MAX_HEADS)).contains(&head) {
            self.error(format!("{prefix}head must be between 1 and {MAX_HEADS}"));
            return None;
        }
        Some(ChannelDefinition {
            function,
            name: channel.name,
            resolution: channel.resolution.unwrap_or(ChannelDefinition::RESOLUTION_8_BIT),
            default_value: channel.default_value.unwrap_or(0),
            invert: channel.invert == Some(true),
            ranges,
            fade_behavior,
            head: head as u32,
        })
    }
}

/// The document of a fixture type. Heads of a multi-pixel fixture are written as a `heads` block when every head
/// has the same channels in one block, otherwise with `head` on each channel.
pub fn document_of(fixture_type: &FixtureType) -> FixtureTypeDocument {
    let physical = &fixture_type.physical;
    FixtureTypeDocument {
        id: Some(fixture_type.id.clone()),
        manufacturer: Some(fixture_type.manufacturer.clone()),
        model: Some(fixture_type.model.clone()),
        category: Some(fixture_type.category.id().to_string()),
        physical: (physical.pan_range.is_some() || physical.tilt_range.is_some())
            .then(|| PhysicalDocument { pan_range: physical.pan_range, tilt_range: physical.tilt_range }),
        modes: Some(fixture_type.modes.iter().map(mode_document).collect()),
    }
}

fn mode_document(mode: &Mode) -> ModeDocument {
    let heads = mode.heads();
    if heads == 0 {
        return ModeDocument { name: Some(mode.name.clone()), channels: Some(channels(&mode.channels, false)), heads: None };
    }
    let whole: Vec<ChannelDefinition> = mode.channels.iter().filter(|c| c.head == 0).cloned().collect();
    let head_channels: Vec<ChannelDefinition> = mode.channels.iter().filter(|c| c.head > 0).cloned().collect();
    let per_head: Vec<ChannelDefinition> = head_channels.iter().filter(|c| c.head == 1).cloned().collect();
    let regular = !per_head.is_empty()
        && head_channels.len() == per_head.len() * heads as usize
        && head_channels
            .iter()
            .enumerate()
            .all(|(i, c)| *c == per_head[i % per_head.len()].for_head((i / per_head.len() + 1) as u32));
    let first = mode.channels.first().is_some_and(|c| c.head > 0);
    let block = if first {
        &mode.channels[..head_channels.len()]
    } else {
        &mode.channels[whole.len()..]
    };
    if regular && block == head_channels.as_slice() {
        return ModeDocument {
            name: Some(mode.name.clone()),
            channels: (!whole.is_empty()).then(|| channels(&whole, false)),
            heads: Some(HeadsDocument {
                count: Some(i64::from(heads)),
                first: first.then_some(true),
                channels: Some(channels(&per_head, false)),
            }),
        };
    }
    ModeDocument { name: Some(mode.name.clone()), channels: Some(channels(&mode.channels, true)), heads: None }
}

fn channels(channels: &[ChannelDefinition], with_head: bool) -> Vec<ChannelDocument> {
    channels
        .iter()
        .map(|c| ChannelDocument {
            function: Some(c.function.id().to_string()),
            name: c.name.clone(),
            resolution: (c.resolution == ChannelDefinition::RESOLUTION_16_BIT).then_some(c.resolution),
            default_value: (c.default_value != 0).then_some(c.default_value),
            invert: c.invert.then_some(true),
            ranges: (!c.ranges.is_empty()).then(|| {
                c.ranges
                    .iter()
                    .map(|r| RangeDocument {
                        from: Some(r.from),
                        to: Some(r.to),
                        label: Some(r.label.clone()),
                        color: r.color.clone(),
                    })
                    .collect()
            }),
            fade: c.fade_behavior.map(|f| match f {
                FadeBehavior::Snap => "snap".to_string(),
                FadeBehavior::Smooth => "smooth".to_string(),
                FadeBehavior::Intensity => "intensity".to_string(),
            }),
            head: (with_head && c.head > 0).then_some(i64::from(c.head)),
        })
        .collect()
}

/// The YAML text of a fixture type; `comment` is written as comment lines at the top, e.g. where it comes from.
pub fn write(fixture_type: &FixtureType, comment: &str) -> String {
    let header: String = if comment.trim().is_empty() {
        String::new()
    } else {
        comment.lines().map(|line| format!("# {line}\n")).collect()
    };
    let yaml = serde_yaml_ng::to_string(&document_of(fixture_type)).expect("a fixture type document is always valid YAML");
    header + &yaml
}
