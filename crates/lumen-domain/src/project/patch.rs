use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{FixtureId, GroupId, Position, PositionLimits, ProjectId, StageShape, Universe, UniverseId};
use crate::library::{FixtureType, Mode};
use crate::{DomainResult, IssueSeverity, Validation};

pub const MAX_ADDRESS: u32 = 512;

/// Editable properties of a patched fixture.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixtureSpec {
    pub name: String,
    /// short name for the stage view, e.g. "FL"
    pub short_name: Option<String>,
    /// reference into the fixture library
    pub fixture_type_id: String,
    pub mode_name: String,
    /// universe within the project
    pub universe_id: UniverseId,
    /// DMX start address (1–512)
    pub address: u32,
    pub position: Option<Position>,
    pub sort_order: i32,
    /// how the fixture is drawn in the stage view
    pub stage_shape: StageShape,
    /// allowed range of pan and tilt in the show, none = no limit
    pub limits: Option<PositionLimits>,
}

impl FixtureSpec {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        name: &str,
        short_name: Option<&str>,
        fixture_type_id: &str,
        mode_name: &str,
        universe_id: UniverseId,
        address: i64,
        position: Option<Position>,
        sort_order: i32,
        stage_shape: StageShape,
        limits: Option<PositionLimits>,
    ) -> DomainResult<Self> {
        Validation::new()
            .require_text(name, "name")
            .require_text(fixture_type_id, "fixtureTypeId")
            .require_text(mode_name, "mode")
            .require(universe_id > 0, "universeId is missing")
            .require_range(address, 1, MAX_ADDRESS as i64, "address")
            .finish()?;
        Ok(Self {
            name: name.trim().to_string(),
            short_name: short_name.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string),
            fixture_type_id: fixture_type_id.to_string(),
            mode_name: mode_name.to_string(),
            universe_id,
            address: address as u32,
            position,
            sort_order,
            stage_shape,
            limits,
        })
    }

    /// A fixture without position, shape or limits.
    pub fn basic(name: &str, fixture_type_id: &str, mode_name: &str, universe_id: UniverseId, address: i64) -> DomainResult<Self> {
        Self::new(name, None, fixture_type_id, mode_name, universe_id, address, None, 0, StageShape::default(), None)
    }
}

/// A concrete fixture in the project: fixture type from the library plus universe, address and position.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PatchedFixture {
    pub id: FixtureId,
    pub project_id: ProjectId,
    pub spec: FixtureSpec,
}

/// Named set of fixtures, e.g. "Front light".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub id: GroupId,
    pub project_id: ProjectId,
    pub spec: GroupSpec,
}

/// Editable properties of a group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroupSpec {
    pub name: String,
    /// display color in the format `#rrggbb`
    pub color: Option<String>,
    pub sort_order: i32,
    /// members in display order
    pub fixture_ids: Vec<FixtureId>,
}

pub fn is_hex_color(color: &str) -> bool {
    color.len() == 7 && color.starts_with('#') && color[1..].bytes().all(|b| b.is_ascii_hexdigit())
}

impl GroupSpec {
    pub fn new(name: &str, color: Option<&str>, sort_order: i32, fixture_ids: Vec<FixtureId>) -> DomainResult<Self> {
        let mut distinct = fixture_ids.clone();
        distinct.sort_unstable();
        distinct.dedup();
        Validation::new()
            .require_text(name, "name")
            .require(color.is_none_or(is_hex_color), "color must have the format #rrggbb")
            .require(distinct.len() == fixture_ids.len(), "fixtureIds contains duplicates")
            .finish()?;
        Ok(Self { name: name.trim().to_string(), color: color.map(str::to_string), sort_order, fixture_ids })
    }
}

/// Issue in the patch, e.g. an address overlap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PatchIssue {
    pub severity: IssueSeverity,
    /// affected fixtures (both in case of an overlap)
    pub fixture_ids: Vec<FixtureId>,
    /// affected universes
    pub universe_ids: Vec<UniverseId>,
    pub message: String,
}

impl PatchIssue {
    fn fixture_error(message: String, fixture_ids: Vec<FixtureId>) -> Self {
        Self { severity: IssueSeverity::Error, fixture_ids, universe_ids: Vec::new(), message }
    }

    fn universe_warning(message: String, universe_ids: Vec<UniverseId>) -> Self {
        Self { severity: IssueSeverity::Warning, fixture_ids: Vec::new(), universe_ids, message }
    }
}

struct Footprint<'a> {
    fixture: &'a PatchedFixture,
    universe: &'a Universe,
    first: u32,
    last: u32,
}

/// Validates the patch of a project against the fixture library: missing types/modes, address range and overlaps.
/// A faulty patch may be saved; the issues are displayed.
pub fn validate_patch<'a>(
    universes: &[Universe],
    fixtures: &[PatchedFixture],
    library: impl Fn(&str) -> Option<&'a FixtureType>,
) -> Vec<PatchIssue> {
    let mut issues = Vec::new();
    issues.extend(duplicate_port_addresses(universes));
    issues.extend(duplicate_sacn_universes(universes));
    let by_id: HashMap<UniverseId, &Universe> = universes.iter().map(|u| (u.id, u)).collect();
    let mut footprints = Vec::new();
    for fixture in fixtures {
        let spec = &fixture.spec;
        let Some(universe) = by_id.get(&spec.universe_id) else {
            issues.push(PatchIssue::fixture_error(format!("'{}': universe does not exist", spec.name), vec![fixture.id]));
            continue;
        };
        let Some(mode) = resolve_mode(fixture, &library, &mut issues) else {
            continue;
        };
        let last = spec.address + mode.dmx_channel_count() as u32 - 1;
        if last > MAX_ADDRESS {
            issues.push(PatchIssue::fixture_error(
                format!(
                    "'{}': occupies channels {}–{last} and exceeds 512 in {}",
                    spec.name,
                    spec.address,
                    universe.display_name()
                ),
                vec![fixture.id],
            ));
        }
        footprints.push(Footprint { fixture, universe, first: spec.address, last: last.min(MAX_ADDRESS) });
    }
    issues.extend(overlaps(footprints));
    issues
}

fn resolve_mode<'a>(
    fixture: &PatchedFixture,
    library: &impl Fn(&str) -> Option<&'a FixtureType>,
    issues: &mut Vec<PatchIssue>,
) -> Option<&'a Mode> {
    let spec = &fixture.spec;
    let Some(fixture_type) = library(&spec.fixture_type_id) else {
        issues.push(PatchIssue::fixture_error(
            format!("'{}': fixture type '{}' is not in the fixture library", spec.name, spec.fixture_type_id),
            vec![fixture.id],
        ));
        return None;
    };
    let mode = fixture_type.mode(&spec.mode_name);
    if mode.is_none() {
        issues.push(PatchIssue::fixture_error(
            format!("'{}': fixture type '{}' has no mode '{}'", spec.name, spec.fixture_type_id, spec.mode_name),
            vec![fixture.id],
        ));
    }
    mode
}

fn overlaps(footprints: Vec<Footprint>) -> Vec<PatchIssue> {
    let mut issues = Vec::new();
    let mut by_universe: Vec<(UniverseId, Vec<Footprint>)> = Vec::new();
    for footprint in footprints {
        let id = footprint.universe.id;
        match by_universe.iter_mut().find(|(u, _)| *u == id) {
            Some((_, list)) => list.push(footprint),
            None => by_universe.push((id, vec![footprint])),
        }
    }
    for (_, mut sorted) in by_universe {
        sorted.sort_by_key(|f| f.first);
        for i in 0..sorted.len() {
            let mut j = i + 1;
            while j < sorted.len() && sorted[j].first <= sorted[i].last {
                let (a, b) = (&sorted[i], &sorted[j]);
                issues.push(PatchIssue::fixture_error(
                    format!(
                        "'{}' and '{}' overlap in {} (channels {}–{})",
                        a.fixture.spec.name,
                        b.fixture.spec.name,
                        a.universe.display_name(),
                        b.first,
                        a.last.min(b.last)
                    ),
                    vec![a.fixture.id, b.fixture.id],
                ));
                j += 1;
            }
        }
    }
    issues
}

fn duplicate_port_addresses(universes: &[Universe]) -> Vec<PatchIssue> {
    let mut issues = Vec::new();
    let mut seen: HashMap<u16, &Universe> = HashMap::new();
    for universe in universes.iter().filter(|u| u.spec.protocol.sends_art_net()) {
        let art_net = universe.spec.art_net;
        if let Some(existing) = seen.get(&art_net.port_address()) {
            issues.push(PatchIssue::universe_warning(
                format!(
                    "{} and {} both send to Art-Net {art_net}",
                    existing.display_name(),
                    universe.display_name()
                ),
                vec![existing.id, universe.id],
            ));
        } else {
            seen.insert(art_net.port_address(), universe);
        }
    }
    issues
}

fn duplicate_sacn_universes(universes: &[Universe]) -> Vec<PatchIssue> {
    let mut issues = Vec::new();
    let mut seen: HashMap<u16, &Universe> = HashMap::new();
    for universe in universes.iter().filter(|u| u.spec.protocol.sends_sacn()) {
        let number = universe.spec.sacn.universe;
        if let Some(existing) = seen.get(&number) {
            issues.push(PatchIssue::universe_warning(
                format!(
                    "{} and {} both send to sACN universe {number}",
                    existing.display_name(),
                    universe.display_name()
                ),
                vec![existing.id, universe.id],
            ));
        } else {
            seen.insert(number, universe);
        }
    }
    issues
}
