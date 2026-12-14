//! Party mode: pages of fields that switch scenes, compositions, moves, gradients and pads.

mod beat;
mod switchboard;

use std::collections::{BTreeSet, HashSet};

use serde::{Deserialize, Serialize};

pub use beat::BeatClock;
pub use switchboard::{PartySwitchboard, PlayableCell};

use crate::composition::{Color, KeyMode};
use crate::library::{Attribute, ChannelFunction};
use crate::output::FixtureValues;
use crate::project::FixtureId;
use crate::{DomainError, DomainResult, Validation};

/// Where a field sits in the party matrix, all from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PartyPlace {
    pub page: u32,
    pub row: u32,
    pub column: u32,
}

impl PartyPlace {
    /// "Field 2/3" on the first page, "Field 2/3 on page 2" on the others – counted from 1.
    pub fn describe(&self) -> String {
        let page = if self.page == 0 { String::new() } else { format!(" on page {}", self.page + 1) };
        format!("Field {}/{}{page}", self.row + 1, self.column + 1)
    }
}

/// A point touched on a gradient or pad field, both 0–1: `x` from the left, `y` from the bottom. A gradient uses
/// only `x`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PartyPoint {
    pub x: f64,
    pub y: f64,
}

impl PartyPoint {
    /// The middle of a pad.
    pub const CENTER: PartyPoint = PartyPoint { x: 0.5, y: 0.5 };

    pub fn new(x: f64, y: f64) -> DomainResult<Self> {
        Validation::new()
            .require((0.0..=1.0).contains(&x), format!("the point must be between 0 and 1, was x {x}"))
            .require((0.0..=1.0).contains(&y), format!("the point must be between 0 and 1, was y {y}"))
            .finish()?;
        Ok(Self { x, y })
    }

    /// A point on a gradient.
    pub fn along(x: f64) -> Self {
        Self { x: x.clamp(0.0, 1.0), y: 0.5 }
    }
}

/// What a gradient or pad sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PartyFaderKind {
    Dimmer,
    Color,
    /// a pad: pan along x, tilt along y
    PanTilt,
}

impl PartyFaderKind {
    pub fn id(self) -> &'static str {
        match self {
            PartyFaderKind::Dimmer => "dimmer",
            PartyFaderKind::Color => "color",
            PartyFaderKind::PanTilt => "pan-tilt",
        }
    }

    pub fn parse(id: &str) -> DomainResult<Self> {
        match id {
            "dimmer" => Ok(PartyFaderKind::Dimmer),
            "color" => Ok(PartyFaderKind::Color),
            "pan-tilt" => Ok(PartyFaderKind::PanTilt),
            _ => Err(DomainError::single(format!("gradient must be dimmer, color or pan-tilt, was '{id}'"))),
        }
    }
}

/// A gradient or pad on a party field: touching a point of it sets the intensity, the color or the position (pan
/// and tilt) of its fixtures at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyFader {
    pub kind: PartyFaderKind,
    /// the fixtures it sets, in order
    pub fixture_ids: Vec<FixtureId>,
}

impl PartyFader {
    /// The colors run from red over orange, yellow, green, cyan and blue to violet – not round to red again.
    pub const HUE_RANGE: f64 = 5.0 / 6.0;

    pub fn new(kind: PartyFaderKind, fixture_ids: Vec<FixtureId>) -> DomainResult<Self> {
        let mut ids = HashSet::new();
        Validation::new()
            .require(!fixture_ids.is_empty(), "a gradient needs at least one fixture")
            .require(fixture_ids.iter().all(|id| ids.insert(*id)), "a fixture is in the gradient twice")
            .finish()?;
        Ok(Self { kind, fixture_ids })
    }

    /// The values at a point: dimmer 0–100 % or a fully saturated color from red at the left to violet at the right
    /// – both only along x –, or pan (x, from the left) and tilt (y, from the bottom) over their whole range.
    pub fn values_at(&self, point: PartyPoint) -> FixtureValues {
        use ChannelFunction::*;
        match self.kind {
            PartyFaderKind::Dimmer => FixtureValues::of([(Attribute::dimmer(), point.x)]),
            PartyFaderKind::Color => {
                let color = Self::color_at(point.x);
                FixtureValues::of([
                    (Attribute::of(Red), color.red),
                    (Attribute::of(Green), color.green),
                    (Attribute::of(Blue), color.blue),
                ])
            }
            PartyFaderKind::PanTilt => FixtureValues::of([(Attribute::of(Pan), point.x), (Attribute::of(Tilt), point.y)]),
        }
    }

    /// Where the field starts before it is touched: a gradient at its right end, a pad in the middle.
    pub fn first_point(&self) -> PartyPoint {
        if self.kind == PartyFaderKind::PanTilt { PartyPoint::CENTER } else { PartyPoint::along(1.0) }
    }

    /// The color at a point of a color gradient: red at the left, violet at the right.
    pub fn color_at(position: f64) -> Color {
        Color::hsv(position.clamp(0.0, 1.0) * Self::HUE_RANGE, 1.0, 1.0)
    }
}

/// A field of a party page: a button that plays a scene, a composition or a move, a gradient that sets intensity or
/// color, a pad that sets pan and tilt, or just a text. A field can reach over several columns to the right and
/// several rows down.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyCell {
    /// 0-based
    pub row: u32,
    /// 0-based
    pub column: u32,
    /// shown on the field, none = the name of what it plays
    pub label: Option<String>,
    pub scene_id: Option<i64>,
    /// at most one of scene, composition, move and fader; none = a text field
    pub composition_id: Option<i64>,
    pub move_id: Option<i64>,
    /// fill color `#rrggbb`
    pub color: String,
    /// border color `#rrggbb`
    pub border_color: String,
    /// toggle (on until pressed again) or flash (on while held)
    pub mode: KeyMode,
    /// cells with the same group name exclude each other: only one of them is on
    pub group: Option<String>,
    /// number of columns the field covers, from `column` to the right
    pub span: u32,
    /// number of rows the field covers, from `row` down
    pub row_span: u32,
    /// the gradient or pad it shows
    pub fader: Option<PartyFader>,
}

impl PartyCell {
    pub const DEFAULT_COLOR: &'static str = "#1c2230";
    pub const DEFAULT_BORDER: &'static str = "#3cf0ff";

    /// Checks and normalizes a field.
    pub fn validated(mut self) -> DomainResult<Self> {
        let clean = |v: Option<String>| v.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        self.label = clean(self.label);
        self.group = clean(self.group);
        let plays = [self.scene_id.is_some(), self.composition_id.is_some(), self.move_id.is_some(), self.fader.is_some()];
        let max = PartyPage::MAX_SIZE;
        Validation::new()
            .require(
                (1..=max).contains(&self.span),
                format!("a field covers 1 to {max} columns, was {}", self.span),
            )
            .require(
                (1..=max).contains(&self.row_span),
                format!("a field covers 1 to {max} rows, was {}", self.row_span),
            )
            .require(
                plays.iter().filter(|p| **p).count() <= 1,
                "a field plays a scene, a composition, a move, a gradient or a pad, not several",
            )
            .require(
                crate::project::is_hex_color(&self.color),
                format!("color must look like #ff8800, was '{}'", self.color),
            )
            .require(
                crate::project::is_hex_color(&self.border_color),
                format!("borderColor must look like #ff8800, was '{}'", self.border_color),
            )
            .require(
                self.label.as_ref().is_none_or(|l| l.encode_utf16().count() <= 60),
                "label must have at most 60 characters",
            )
            .finish()?;
        self.color = self.color.to_ascii_lowercase();
        self.border_color = self.border_color.to_ascii_lowercase();
        Ok(self)
    }

    /// An empty one-column toggle field.
    pub fn at(row: u32, column: u32) -> Self {
        Self {
            row,
            column,
            label: None,
            scene_id: None,
            composition_id: None,
            move_id: None,
            color: Self::DEFAULT_COLOR.into(),
            border_color: Self::DEFAULT_BORDER.into(),
            mode: KeyMode::Toggle,
            group: None,
            span: 1,
            row_span: 1,
            fader: None,
        }
    }

    /// A field that only shows a text.
    pub fn text(row: u32, column: u32, text: &str) -> Self {
        Self { label: Some(text.to_string()), ..Self::at(row, column) }
    }

    /// A toggle field playing a composition.
    pub fn composition(row: u32, column: u32, composition_id: i64) -> Self {
        Self { composition_id: Some(composition_id), ..Self::at(row, column) }
    }

    /// A toggle field playing a scene.
    pub fn scene(row: u32, column: u32, scene_id: i64) -> Self {
        Self { scene_id: Some(scene_id), ..Self::at(row, column) }
    }

    /// A toggle field playing a move.
    pub fn movement(row: u32, column: u32, move_id: i64) -> Self {
        Self { move_id: Some(move_id), ..Self::at(row, column) }
    }

    /// A gradient or pad field over `span` columns and `row_span` rows.
    pub fn fader(row: u32, column: u32, span: u32, row_span: u32, fader: PartyFader) -> Self {
        Self { span, row_span, fader: Some(fader), ..Self::at(row, column) }
    }

    /// Whether the field switches something (otherwise it only shows a text).
    pub fn plays_something(&self) -> bool {
        self.scene_id.is_some() || self.composition_id.is_some() || self.move_id.is_some() || self.fader.is_some()
    }

    /// Whether the field covers the given column of its first row.
    pub fn covers(&self, column: u32) -> bool {
        column >= self.column && column < self.column + self.span
    }
}

/// A page of the party matrix, shown as a tab: a grid of fields that switch scenes and compositions on and off.
/// Fields left out are empty. A field can cover several columns and rows. Lines can separate the rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyPage {
    /// shown on the tab
    pub name: String,
    pub rows: u32,
    pub columns: u32,
    /// rows a line is drawn above (1 … rows − 1)
    pub separators: BTreeSet<u32>,
    pub cells: Vec<PartyCell>,
}

impl PartyPage {
    pub const MAX_SIZE: u32 = 12;
    pub const MAX_NAME: usize = 40;
    pub const DEFAULT_NAME: &'static str = "Party";

    pub fn new(name: &str, rows: u32, columns: u32, separators: BTreeSet<u32>, cells: Vec<PartyCell>) -> DomainResult<Self> {
        let name = name.trim().to_string();
        let mut validation = Validation::new();
        validation
            .require(!name.is_empty(), "a page needs a name")
            .require(name.chars().count() <= Self::MAX_NAME, format!("a page name has at most {} characters", Self::MAX_NAME))
            .require_range(i64::from(rows), 1, i64::from(Self::MAX_SIZE), "rows")
            .require_range(i64::from(columns), 1, i64::from(Self::MAX_SIZE), "columns");
        for separator in &separators {
            validation.require(
                *separator >= 1 && *separator < rows,
                format!("a line between rows must be between 1 and {}, was {separator}", rows.saturating_sub(1)),
            );
        }
        let mut used = HashSet::new();
        for cell in &cells {
            let field = format!("field {}/{}", cell.row + 1, cell.column + 1);
            validation.require(
                cell.row + cell.row_span <= rows && cell.column + cell.span <= columns,
                format!("{field} is outside the matrix"),
            );
            let mut free = true;
            for row in cell.row..cell.row + cell.row_span {
                for column in cell.column..cell.column + cell.span {
                    free &= used.insert((row, column));
                }
            }
            validation.require(free, format!("{field} overlaps another field"));
        }
        validation.finish()?;
        Ok(Self { name, rows, columns, separators, cells })
    }

    /// A new page: four by four, empty.
    pub fn empty() -> Self {
        Self { name: Self::DEFAULT_NAME.into(), rows: 4, columns: 4, separators: BTreeSet::new(), cells: Vec::new() }
    }

    /// The field starting at the place.
    pub fn cell(&self, row: u32, column: u32) -> Option<&PartyCell> {
        self.cells.iter().find(|c| c.row == row && c.column == column)
    }

    /// Whether no field reaches into the row.
    pub fn is_row_empty(&self, row: u32) -> bool {
        !self.cells.iter().any(|c| row >= c.row && row < c.row + c.row_span)
    }

    /// The rows below the last field: from here on the page is empty.
    pub fn first_free_row(&self) -> u32 {
        self.cells.iter().map(|c| c.row + c.row_span).max().unwrap_or(0)
    }
}

/// The party mode of a project: one or more pages of fields, shown as tabs. Groups reach over all pages: a field
/// switched on ends the others of its group on every page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyMatrix {
    pub pages: Vec<PartyPage>,
}

impl PartyMatrix {
    pub const MAX_PAGES: usize = 12;

    pub fn new(pages: Vec<PartyPage>) -> DomainResult<Self> {
        Validation::new()
            .require(!pages.is_empty(), "the party matrix needs at least one page")
            .require(pages.len() <= Self::MAX_PAGES, format!("the party matrix has at most {} pages", Self::MAX_PAGES))
            .finish()?;
        Ok(Self { pages })
    }

    pub fn page(&self, index: usize) -> Option<&PartyPage> {
        self.pages.get(index)
    }

    /// Every field with the page it is on.
    pub fn placed_cells(&self) -> impl Iterator<Item = (u32, &PartyCell)> {
        self.pages.iter().enumerate().flat_map(|(i, page)| page.cells.iter().map(move |c| (i as u32, c)))
    }
}

impl Default for PartyMatrix {
    /// A new project: one empty page.
    fn default() -> Self {
        Self { pages: vec![PartyPage::empty()] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_fields_are_rejected() {
        let wide = PartyCell { span: 2, ..PartyCell::composition(0, 0, 1) };
        let other = PartyCell::composition(0, 1, 2);
        let result = PartyPage::new("P", 2, 2, BTreeSet::new(), vec![wide, other]);
        assert!(result.unwrap_err().errors()[0].contains("overlaps"));
    }

    #[test]
    fn a_field_plays_one_thing() {
        let cell = PartyCell { scene_id: Some(1), ..PartyCell::composition(0, 0, 1) };
        assert!(cell.validated().is_err());
        assert_eq!(PartyCell { color: "#ABCDEF".into(), ..PartyCell::at(0, 0) }.validated().unwrap().color, "#abcdef");
    }

    #[test]
    fn places_describe_themselves() {
        assert_eq!(PartyPlace { page: 0, row: 1, column: 2 }.describe(), "Field 2/3");
        assert_eq!(PartyPlace { page: 1, row: 1, column: 2 }.describe(), "Field 2/3 on page 2");
    }
}
