//! Quick setup: makes the usual looks, compositions, moves and party fields for freshly patched fixtures in one go,
//! so they can be played right away. Everything it makes is ordinary and can be changed or deleted afterwards.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use lumen_domain::composition::{
    Color, Composition, CompositionSpec, CompositionStep, FixtureAttributes, FixtureColors, IntensityMode, KeyMode,
    Mixing, PlayMode,
};
use lumen_domain::folders;
use lumen_domain::library::{Attribute, AttributeGroup, ChannelFunction, Mode};
use lumen_domain::look::{Look, LookSpec, NamedLook};
use lumen_domain::movement::{Figure, FigurePoint, FigureSpec, Move, MoveFixture, MoveSpec};
use lumen_domain::output::{FixtureValues, PresetRefs, ValueMap};
use lumen_domain::party::{PartyCell, PartyFader, PartyFaderKind, PartyMatrix, PartyPage};
use lumen_domain::preset::{Preset, PresetSpec};
use lumen_domain::project::PatchedFixture;

use crate::composition::{patch_attributes, CompositionService};
use crate::events::{StateEvents, StateTopic};
use crate::library::FixtureLibrary;
use crate::movement::MoveService;
use crate::party::PartyMatrixService;
use crate::project::Projects;
use crate::{AppError, AppResult};

/// Party compositions come in quickly and then stay.
const FADE_SECONDS: f64 = 0.3;
const HOLD_SECONDS: f64 = 1.0;
const MAX_LABEL: usize = 60;
/// Points of the circle and the eight.
const ROUND_POINTS: usize = 24;
/// A pan/tilt pad is two columns wide and two rows high.
const PAD_SIZE: u32 = 2;

const LEVELS: [(&str, f64); 3] = [("0 %", 0.0), ("50 %", 0.5), ("100 %", 1.0)];
const COLORS: [(&str, f64, f64, f64); 5] = [
    ("Red", 1.0, 0.0, 0.0),
    ("Orange", 1.0, 0.3, 0.0),
    ("Green", 0.0, 1.0, 0.0),
    ("Blue", 0.0, 0.0, 1.0),
    ("Violet", 0.55, 0.0, 1.0),
];

/// The page of the party matrix the rows go on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PartyTarget {
    /// the first page with room, or a new one if none has
    #[default]
    FirstWithRoom,
    /// an existing page (index from 0)
    Page(usize),
    /// a new page at the end, named after the setup
    NewPage,
}

/// What quick setup should make.
#[derive(Debug, Clone)]
pub struct QuickSetupRequest {
    pub fixture_ids: Vec<i64>,
    /// what everything is named after, none = from the names of the fixtures
    pub name: Option<String>,
    /// looks for 0, 50 and 100 % intensity
    pub intensity: bool,
    /// looks for red, orange, green, blue and violet and a color palette (presets) they refer to
    pub colors: bool,
    /// line, circle and eight (fixtures with pan and tilt)
    pub moves: bool,
    /// a row in the party matrix with a button per look and move
    pub party_buttons: bool,
    /// a row in the party matrix with an intensity and a color gradient, and a pan/tilt pad
    pub gradients: bool,
    pub party_page: PartyTarget,
}

impl QuickSetupRequest {
    pub fn validate(mut self) -> AppResult<Self> {
        self.name = self.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
        if self.fixture_ids.is_empty() {
            return Err(AppError::invalid("choose at least one fixture"));
        }
        if !self.intensity && !self.colors && !self.moves && !self.gradients {
            return Err(AppError::invalid("choose at least one thing to set up"));
        }
        Ok(self)
    }
}

/// What was made.
#[derive(Debug, Clone)]
pub struct QuickSetupResult {
    pub name: String,
    pub looks: Vec<NamedLook>,
    pub compositions: Vec<Composition>,
    pub moves: Vec<Move>,
    /// the color palette
    pub presets: Vec<Preset>,
    /// the page of the party matrix the rows went to (0-based)
    pub party_page: Option<usize>,
    /// the rows of that page that were filled (0-based)
    pub party_rows: Vec<u32>,
    /// what was left out and why
    pub notes: Vec<String>,
}

/// A party button before it has its place.
struct Button {
    label: String,
    composition_id: Option<i64>,
    move_id: Option<i64>,
    color: String,
    border_color: String,
}

impl Button {
    fn cell(&self, row: u32, column: u32, group: String) -> PartyCell {
        PartyCell {
            label: Some(self.label.clone()),
            composition_id: self.composition_id,
            move_id: self.move_id,
            color: self.color.clone(),
            border_color: self.border_color.clone(),
            mode: KeyMode::Toggle,
            group: Some(group),
            ..PartyCell::at(row, column)
        }
    }
}

/// A color preset to make; `color`: one of the five colors that get a look and a button, none for a wheel slot.
pub struct PaletteEntry {
    pub name: String,
    pub values: BTreeMap<i64, FixtureValues>,
    pub color: Option<(&'static str, Color)>,
}

pub struct QuickSetupService {
    projects: Projects,
    library: Arc<FixtureLibrary>,
    compositions: Arc<CompositionService>,
    moves: Arc<MoveService>,
    party_matrices: Arc<PartyMatrixService>,
    events: Arc<StateEvents>,
}

impl QuickSetupService {
    pub fn new(
        projects: Projects,
        library: Arc<FixtureLibrary>,
        compositions: Arc<CompositionService>,
        moves: Arc<MoveService>,
        party_matrices: Arc<PartyMatrixService>,
        events: Arc<StateEvents>,
    ) -> Self {
        Self { projects, library, compositions, moves, party_matrices, events }
    }

    /// Sets up the fixtures together: every look, composition and move covers all of them that can do it, so one
    /// party button switches them all.
    pub fn set_up(&self, project_id: i64, request: QuickSetupRequest) -> AppResult<QuickSetupResult> {
        let request = request.validate()?;
        self.projects.require(project_id)?;
        let patched = self.projects.fixtures(project_id)?;
        let by_id: HashMap<i64, &PatchedFixture> = patched.iter().map(|f| (f.id, f)).collect();
        let unknown: Vec<i64> = request.fixture_ids.iter().copied().filter(|id| !by_id.contains_key(id)).collect();
        if !unknown.is_empty() {
            return Err(AppError::invalid(format!("fixtures {unknown:?} do not exist in this project")));
        }
        let chosen: Vec<&PatchedFixture> = request.fixture_ids.iter().map(|id| by_id[id]).collect();
        let attributes = patch_attributes(&patched, &self.library);
        let name = request.name.clone().unwrap_or_else(|| base_name(&chosen));
        let mut notes = Vec::new();

        let mut fixture_colors: Vec<(i64, FixtureColors)> = Vec::new();
        for fixture in &chosen {
            if let Some(mode) = self.mode_of(fixture) {
                let colors = FixtureColors::of(&mode);
                if colors.can_show_colors() {
                    fixture_colors.push((fixture.id, colors));
                }
            }
        }
        // a gradient runs smoothly, so it needs mixed colors, not a wheel
        let mixing_fixtures: Vec<i64> =
            fixture_colors.iter().filter(|(_, c)| c.mixing() != Mixing::Wheel).map(|(id, _)| *id).collect();
        let pan = Attribute::of(ChannelFunction::Pan);
        let tilt = Attribute::of(ChannelFunction::Tilt);
        let moving_fixtures: Vec<i64> = request
            .fixture_ids
            .iter()
            .copied()
            .filter(|id| attributes.has(*id, &pan) && attributes.has(*id, &tilt))
            .collect();
        if request.colors && fixture_colors.is_empty() {
            notes.push("No colors: none of the fixtures mixes colors or has a color wheel with colored slots".into());
        } else if request.gradients && mixing_fixtures.is_empty() {
            notes.push("No color gradient: it needs red, green and blue or cyan, magenta and yellow".into());
        }
        if request.moves && moving_fixtures.is_empty() {
            notes.push("No moves: none of the fixtures has pan and tilt".into());
        }

        let mut made_looks = Vec::new();
        let mut made_compositions = Vec::new();
        let mut intensity_buttons = Vec::new();
        let mut color_buttons = Vec::new();
        let mut move_buttons = Vec::new();
        if request.intensity {
            for (label, level) in LEVELS {
                let values: ValueMap = request
                    .fixture_ids
                    .iter()
                    .map(|id| (*id, FixtureValues::of([(Attribute::dimmer(), level)])))
                    .collect();
                let (look, composition) =
                    self.look_with_composition(project_id, &format!("{name} – {label}"), Look::of(values))?;
                let grey = 0.15 + 0.35 * level;
                let border = 0.4 + 0.6 * level;
                intensity_buttons.push(Button {
                    label: label.into(),
                    composition_id: Some(composition.id),
                    move_id: None,
                    color: hex(grey, grey, grey),
                    border_color: hex(border, border, border),
                });
                made_looks.push(look);
                made_compositions.push(composition);
            }
        }
        let mut made_presets = Vec::new();
        if request.colors && !fixture_colors.is_empty() {
            let palette = palette(&name, &fixture_colors);
            let existing = self.projects.presets(project_id)?.len();
            let room = Preset::MAX_PER_PROJECT.saturating_sub(existing);
            let with_presets = palette.len() <= room;
            if !with_presets {
                notes.push(format!(
                    "No color palette: the project already has {existing} presets, at most {} are possible",
                    Preset::MAX_PER_PROJECT
                ));
            }
            for entry in palette {
                let values: ValueMap = entry.values.iter().map(|(id, v)| (*id, v.clone())).collect();
                let preset = if with_presets {
                    let spec = PresetSpec::new(&entry.name, AttributeGroup::Color)?;
                    Some(self.projects.db().create(Preset::new(0, project_id, spec, values.clone())?)?)
                } else {
                    None
                };
                if let Some(preset) = &preset {
                    made_presets.push(preset.clone());
                }
                let Some((color_name, color)) = entry.color else { continue };
                let mut refs = PresetRefs::default();
                if let Some(preset) = &preset {
                    for fixture_id in entry.values.keys() {
                        refs = refs.with(*fixture_id, AttributeGroup::Color, preset.id);
                    }
                }
                let (look, composition) =
                    self.look_with_composition(project_id, &format!("{name} – {color_name}"), Look::new(values, refs))?;
                color_buttons.push(Button {
                    label: color_name.into(),
                    composition_id: Some(composition.id),
                    move_id: None,
                    color: hex(color.red * 0.35, color.green * 0.35, color.blue * 0.35),
                    border_color: hex(color.red, color.green, color.blue),
                });
                made_looks.push(look);
                made_compositions.push(composition);
            }
            if !made_presets.is_empty() {
                self.events.publish(StateTopic::Presets);
            }
        }
        if !made_looks.is_empty() {
            self.events.publish(StateTopic::Looks);
        }
        let mut made_moves = Vec::new();
        if request.moves && !moving_fixtures.is_empty() {
            let fixtures: Vec<MoveFixture> = moving_fixtures.iter().map(|id| MoveFixture::of(*id)).collect();
            for template in figures()? {
                let figure_id = self.figure_named(project_id, &template)?.id;
                let spec = MoveSpec::of(&format!("{name} – {}", template.name), figure_id, fixtures.clone())?;
                let movement = self.moves.create(project_id, spec)?;
                move_buttons.push(Button {
                    label: template.name.clone(),
                    composition_id: None,
                    move_id: Some(movement.id),
                    color: PartyCell::DEFAULT_COLOR.into(),
                    border_color: PartyCell::DEFAULT_BORDER.into(),
                });
                made_moves.push(movement);
            }
        }

        let (party_page, party_rows) = if request.party_buttons || request.gradients {
            let buttons = request.party_buttons;
            let gradients = request.gradients;
            self.add_party_rows(
                project_id,
                &name,
                if buttons { intensity_buttons } else { vec![] },
                if buttons { color_buttons } else { vec![] },
                if buttons { move_buttons } else { vec![] },
                if gradients { request.fixture_ids.clone() } else { vec![] },
                if gradients { mixing_fixtures } else { vec![] },
                if gradients { moving_fixtures } else { vec![] },
                request.party_page,
            )?
        } else {
            (None, vec![])
        };
        Ok(QuickSetupResult {
            name,
            looks: made_looks,
            compositions: made_compositions,
            moves: made_moves,
            presets: made_presets,
            party_page,
            party_rows,
            notes,
        })
    }

    fn mode_of(&self, fixture: &PatchedFixture) -> Option<Mode> {
        self.library.fixture_type(&fixture.spec.fixture_type_id)?.mode(&fixture.spec.mode_name).cloned()
    }

    fn look_with_composition(&self, project_id: i64, name: &str, content: Look) -> AppResult<(NamedLook, Composition)> {
        let spec = LookSpec::new(name, None, Some(folders::GENERATED))?;
        let look = self.projects.db().create(NamedLook { id: 0, project_id, spec, look: content })?;
        let spec = CompositionSpec::new(
            name,
            FADE_SECONDS,
            HOLD_SECONDS,
            PlayMode::Once,
            IntensityMode::Absolute,
            None,
            Some(folders::GENERATED),
        )?;
        let composition = self.compositions.create(project_id, spec, vec![CompositionStep::of(look.id)])?;
        Ok((look, composition))
    }

    /// A figure of the project with the name, made from the template if there is none yet.
    fn figure_named(&self, project_id: i64, template: &FigureSpec) -> AppResult<Figure> {
        if let Some(figure) =
            self.projects.figures(project_id)?.into_iter().find(|f| f.spec.name.eq_ignore_ascii_case(&template.name))
        {
            return Ok(figure);
        }
        let figure = self.projects.db().create(Figure { id: 0, project_id, spec: template.clone() })?;
        self.events.publish(StateTopic::Moves);
        Ok(figure)
    }

    /// Adds a row of buttons (name, intensities, colors, moves) and a row of gradients with a pan/tilt pad below
    /// the last used row of the chosen page – without a choice the first page with room, or a new page named after
    /// the setup if none has room. The buttons of each kind form a group with the gradient (or the pad, for moves)
    /// of the same kind, so only one of them is on. With a pad, the gradients are two rows high like the pad.
    #[allow(clippy::too_many_arguments)]
    fn add_party_rows(
        &self,
        project_id: i64,
        name: &str,
        intensity: Vec<Button>,
        colors: Vec<Button>,
        move_buttons: Vec<Button>,
        dimmer_fixtures: Vec<i64>,
        color_fixtures: Vec<i64>,
        pad_fixtures: Vec<i64>,
        target: PartyTarget,
    ) -> AppResult<(Option<usize>, Vec<u32>)> {
        let button_count = (intensity.len() + colors.len() + move_buttons.len()) as u32;
        let with_buttons = button_count > 0;
        let with_gradients = !dimmer_fixtures.is_empty() || !color_fixtures.is_empty() || !pad_fixtures.is_empty();
        if !with_buttons && !with_gradients {
            return Ok((None, vec![]));
        }
        let gradient_height = if pad_fixtures.is_empty() { 1 } else { PAD_SIZE };
        let row_count = u32::from(with_buttons) + if with_gradients { gradient_height } else { 0 };
        let dimmer_span = if dimmer_fixtures.is_empty() { 0 } else { (intensity.len() as u32).max(LEVELS.len() as u32) };
        let color_span = if color_fixtures.is_empty() { 0 } else { (colors.len() as u32).max(COLORS.len() as u32) };
        let pad_span = if pad_fixtures.is_empty() { 0 } else { PAD_SIZE };
        let needed = 1 + button_count.max(if with_gradients { dimmer_span + color_span + pad_span } else { 0 });
        if needed > PartyPage::MAX_SIZE {
            return Err(AppError::conflict(format!("A party page has at most {} columns", PartyPage::MAX_SIZE)));
        }
        let mut matrix = self.party_matrices.matrix(project_id)?;
        let label: String = name.chars().take(MAX_LABEL).collect();
        let plural = if row_count == 1 { "" } else { "s" };
        let fits = |page: &PartyPage| page.first_free_row() + row_count <= PartyPage::MAX_SIZE;
        let page_index = match target {
            PartyTarget::NewPage => None,
            PartyTarget::FirstWithRoom => matrix.pages.iter().position(fits),
            PartyTarget::Page(chosen) => match matrix.pages.get(chosen) {
                None => return Err(AppError::invalid(format!("the party matrix has no page {}", chosen + 1))),
                Some(page) if !fits(page) => {
                    return Err(AppError::conflict(format!(
                        "The page \"{}\" has no room for {row_count} more row{plural} – choose another page or a new one",
                        page.name
                    )));
                }
                Some(_) => Some(chosen),
            },
        };
        if page_index.is_none() && matrix.pages.len() >= PartyMatrix::MAX_PAGES {
            let what = if target == PartyTarget::NewPage {
                "The party matrix".to_string()
            } else {
                format!("The party matrix has no room for {row_count} more row{plural} and")
            };
            return Err(AppError::conflict(format!(
                "{what} already has {} pages – make room there first",
                PartyMatrix::MAX_PAGES
            )));
        }
        let index = page_index.unwrap_or(matrix.pages.len());
        let page = match page_index {
            Some(i) => matrix.pages[i].clone(),
            None => PartyPage {
                name: name.chars().take(PartyPage::MAX_NAME).collect(),
                rows: 1,
                columns: 1,
                separators: BTreeSet::new(),
                cells: vec![],
            },
        };
        let start = page.first_free_row();
        let group = unique_group(&matrix, name);
        let mut cells = page.cells.clone();
        let mut rows = Vec::new();
        let mut row = start;
        if with_buttons {
            cells.push(PartyCell::text(row, 0, &label));
            let mut column = 1;
            for (buttons, kind) in [(&intensity, "intensity"), (&colors, "color"), (&move_buttons, "move")] {
                for button in buttons {
                    cells.push(button.cell(row, column, format!("{group} – {kind}")));
                    column += 1;
                }
            }
            rows.push(row);
            row += 1;
        }
        if with_gradients {
            if !with_buttons {
                cells.push(PartyCell { row_span: gradient_height, ..PartyCell::text(row, 0, &label) });
            }
            let mut column = 1;
            let mut add = |span: u32, height: u32, kind: PartyFaderKind, fixtures: Vec<i64>, group_kind: &str| -> AppResult<()> {
                let fader = PartyFader::new(kind, fixtures)?;
                let mut cell = PartyCell::fader(row, column, span, height, fader);
                cell.group = Some(format!("{group} – {group_kind}"));
                cells.push(cell);
                column += span;
                Ok(())
            };
            if dimmer_span > 0 {
                add(dimmer_span, gradient_height, PartyFaderKind::Dimmer, dimmer_fixtures, "intensity")?;
            }
            if color_span > 0 {
                add(color_span, gradient_height, PartyFaderKind::Color, color_fixtures, "color")?;
            }
            if pad_span > 0 {
                add(pad_span, PAD_SIZE, PartyFaderKind::PanTilt, pad_fixtures, "move")?;
            }
            for _ in 0..gradient_height {
                rows.push(row);
                row += 1;
            }
        }
        let mut separators = page.separators.clone();
        if start > 0 {
            separators.insert(start);
        }
        let filled = PartyPage::new(&page.name, page.rows.max(row), page.columns.max(needed), separators, cells)?;
        if page_index.is_some() {
            matrix.pages[index] = filled;
        } else {
            matrix.pages.push(filled);
        }
        self.party_matrices.save(project_id, PartyMatrix::new(matrix.pages)?)?;
        Ok((Some(index), rows))
    }
}

/// The color palette: the five colors with the values each fixture needs for them (mixed or the closest wheel
/// slot; a color no fixture can show is left out), then the slots of color wheels none of the five took, e.g.
/// yellow or white – one entry per slot name.
pub fn palette(name: &str, fixture_colors: &[(i64, FixtureColors)]) -> Vec<PaletteEntry> {
    let mut entries = Vec::new();
    let mut taken: HashMap<i64, Vec<f64>> = HashMap::new();
    for (color_name, red, green, blue) in COLORS {
        let color = Color { red, green, blue };
        let mut values = BTreeMap::new();
        for (fixture_id, colors) in fixture_colors {
            if let Some(fixture_values) = colors.values_for(color) {
                values.insert(*fixture_id, fixture_values);
                if let Some(slot) = colors.slot_for(color) {
                    taken.entry(*fixture_id).or_default().push(slot.value);
                }
            }
        }
        if !values.is_empty() {
            entries.push(PaletteEntry { name: format!("{name} – {color_name}"), values, color: Some((color_name, color)) });
        }
    }
    let mut slot_order: Vec<String> = Vec::new();
    let mut slots: HashMap<String, (String, BTreeMap<i64, FixtureValues>)> = HashMap::new();
    let wheel = Attribute::of(ChannelFunction::ColorWheel);
    for (fixture_id, colors) in fixture_colors {
        for slot in colors.wheel_slots() {
            if taken.get(fixture_id).is_some_and(|t| t.contains(&slot.value)) {
                continue;
            }
            let key = slot.label.to_lowercase();
            if !slots.contains_key(&key) {
                slot_order.push(key.clone());
            }
            let entry = slots.entry(key).or_insert_with(|| (slot.label.clone(), BTreeMap::new()));
            entry.1.entry(*fixture_id).or_insert_with(|| FixtureValues::of([(wheel.clone(), slot.value)]));
        }
    }
    for key in slot_order {
        let (label, values) = slots.remove(&key).expect("collected above");
        entries.push(PaletteEntry { name: format!("{name} – {label}"), values, color: None });
    }
    entries
}

/// The name, or the name with a number if fields of the matrix already use it as their group.
fn unique_group(matrix: &PartyMatrix, name: &str) -> String {
    let used: HashSet<String> = matrix.placed_cells().filter_map(|(_, c)| c.group.clone()).collect();
    let taken = |base: &str| used.iter().any(|g| g.starts_with(&format!("{base} – ")));
    let mut candidate = name.to_string();
    let mut number = 2;
    while taken(&candidate) {
        candidate = format!("{name} {number}");
        number += 1;
    }
    candidate
}

/// One fixture: its name. Several: what their names have in common without trailing numbers ("PAR 1", "PAR 2" →
/// "PAR"), otherwise the first name.
pub fn base_name(fixtures: &[&PatchedFixture]) -> String {
    let first = fixtures[0].spec.name.clone();
    if fixtures.len() == 1 {
        return first;
    }
    let mut prefix: Vec<char> = first.chars().collect();
    for fixture in fixtures {
        let other: Vec<char> = fixture.spec.name.chars().collect();
        let length = prefix.iter().zip(other.iter()).take_while(|(a, b)| a == b).count();
        prefix.truncate(length);
    }
    let prefix: String = prefix.into_iter().collect();
    let trimmed = prefix
        .trim_end_matches(|c: char| c.is_whitespace() || c.is_ascii_digit() || matches!(c, '#' | '.' | '-' | '–'))
        .trim();
    if trimmed.is_empty() { first } else { trimmed.to_string() }
}

fn hex(red: f64, green: f64, blue: f64) -> String {
    let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", channel(red), channel(green), channel(blue))
}

/// Line (left and right around the middle), circle and a lying eight.
fn figures() -> AppResult<Vec<FigureSpec>> {
    let round = |f: &dyn Fn(f64) -> (f64, f64)| -> AppResult<Vec<FigurePoint>> {
        (0..ROUND_POINTS)
            .map(|i| {
                let (x, y) = f(2.0 * std::f64::consts::PI * i as f64 / ROUND_POINTS as f64);
                Ok(FigurePoint::new(x, y)?)
            })
            .collect()
    };
    Ok(vec![
        FigureSpec::new("Line", true, vec![FigurePoint::new(0.35, 0.5)?, FigurePoint::new(0.65, 0.5)?])?,
        FigureSpec::new("Circle", true, round(&|a| (0.5 + 0.15 * a.cos(), 0.5 + 0.15 * a.sin()))?)?,
        FigureSpec::new("Eight", true, round(&|a| (0.5 + 0.2 * a.sin(), 0.5 + 0.1 * (2.0 * a).sin()))?)?,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_domain::project::FixtureSpec;

    fn fixture(id: i64, name: &str) -> PatchedFixture {
        PatchedFixture { id, project_id: 1, spec: FixtureSpec::basic(name, "par", "3ch", 1, 1).unwrap() }
    }

    #[test]
    fn base_names() {
        let a = fixture(1, "PAR 1");
        let b = fixture(2, "PAR 2");
        let c = fixture(3, "Spot");
        assert_eq!(base_name(&[&a, &b]), "PAR");
        assert_eq!(base_name(&[&a, &c]), "PAR 1");
        assert_eq!(base_name(&[&c]), "Spot");
    }

    #[test]
    fn colors_as_hex() {
        assert_eq!(hex(1.0, 0.5, 0.0), "#ff8000");
    }
}
