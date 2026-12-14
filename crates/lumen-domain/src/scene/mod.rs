//! Scenes: the third level of the show, the cue list.

pub mod move_in_dark;
mod number;
mod script;
mod timing;

use std::collections::HashSet;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use move_in_dark::MoveInDark;
pub use number::SceneNumber;
pub use script::{parse_markers, Marker};
pub use timing::{FadeCurve, SceneTiming, SectionTiming};

use crate::composition::KeyMode;
use crate::project::ProjectId;
use crate::{DomainResult, Validation};

pub type SceneId = i64;

fn in_range(duration: &Duration) -> bool {
    *duration <= SceneTiming::MAX
}

fn out_of_range(field: &str) -> String {
    format!("{field} must be between 0 and 10 minutes")
}

/// Editable properties of a scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSpec {
    pub number: SceneNumber,
    pub name: String,
    /// note for the operator, e.g. "GO on: '…and then the sun rose'"
    pub cue_note: Option<String>,
    /// if set, the next scene starts automatically this long after the fade-in has finished
    #[serde(with = "crate::time::option_duration_millis")]
    pub auto_follow: Option<Duration>,
    /// fade times of the GO into this scene
    pub timing: SceneTiming,
    /// text spoken on stage during this scene, empty if none; `**…**` marks stage directions
    pub script: String,
}

impl SceneSpec {
    pub const MAX_AUTO_FOLLOW: Duration = Duration::from_secs(3600);
    /// About 50 printed pages – far more than one scene needs.
    pub const MAX_SCRIPT_LENGTH: usize = 100_000;

    pub fn new(
        number: SceneNumber,
        name: &str,
        cue_note: Option<&str>,
        auto_follow: Option<Duration>,
        timing: SceneTiming,
        script: &str,
    ) -> DomainResult<Self> {
        Validation::new()
            .require_text(name, "name")
            .require(
                auto_follow.is_none_or(|d| !d.is_zero() && d <= Self::MAX_AUTO_FOLLOW),
                "autoFollow must be between 0 and 60 minutes",
            )
            .require(
                script.encode_utf16().count() <= Self::MAX_SCRIPT_LENGTH,
                format!("script must have at most {} characters", Self::MAX_SCRIPT_LENGTH),
            )
            .finish()?;
        Ok(Self {
            number,
            name: name.trim().to_string(),
            cue_note: cue_note.map(str::trim).filter(|n| !n.is_empty()).map(str::to_string),
            auto_follow,
            timing,
            script: script.replace("\r\n", "\n").replace('\r', "\n").trim().to_string(),
        })
    }

    /// A scene with the project's fade times and without text.
    pub fn simple(number: SceneNumber, name: &str) -> DomainResult<Self> {
        Self::new(number, name, None, None, SceneTiming::default(), "")
    }
}

/// A composition used in a scene, with the settings of this use.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneComposition {
    pub composition_id: i64,
    /// how strongly the composition shows in this scene (0–1)
    pub level: f64,
    /// multiplies the tempo (2 = twice as fast)
    pub speed_factor: f64,
    /// start from the beginning at GO, even if the composition already runs in the scene before
    pub restart: bool,
    /// how long it fades in at GO (after the delay of the scene), none = the scene's fade-in
    #[serde(with = "crate::time::option_duration_millis")]
    pub fade_in: Option<Duration>,
    /// how long it fades out when it leaves the stage, none = the fade-out of that transition
    #[serde(with = "crate::time::option_duration_millis")]
    pub fade_out: Option<Duration>,
}

impl SceneComposition {
    pub fn new(
        composition_id: i64,
        level: f64,
        speed_factor: f64,
        restart: bool,
        fade_in: Option<Duration>,
        fade_out: Option<Duration>,
    ) -> DomainResult<Self> {
        Validation::new()
            .require((0.0..=1.0).contains(&level), "level must be between 0 and 1")
            .require((0.05..=20.0).contains(&speed_factor), "speedFactor must be between 0.05 and 20")
            .require(fade_in.as_ref().is_none_or(in_range), out_of_range("fadeIn"))
            .require(fade_out.as_ref().is_none_or(in_range), out_of_range("fadeOut"))
            .finish()?;
        Ok(Self { composition_id, level, speed_factor, restart, fade_in, fade_out })
    }

    /// Full level, normal speed, continuing.
    pub fn of(composition_id: i64) -> Self {
        Self { composition_id, level: 1.0, speed_factor: 1.0, restart: false, fade_in: None, fade_out: None }
    }
}

/// A look used directly in a scene (or a part of it), without a composition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneLook {
    pub look_id: i64,
    /// how strongly the look shows (0–1)
    pub level: f64,
}

impl SceneLook {
    pub fn new(look_id: i64, level: f64) -> DomainResult<Self> {
        Validation::new().require((0.0..=1.0).contains(&level), "level must be between 0 and 1").finish()?;
        Ok(Self { look_id, level })
    }

    pub fn of(look_id: i64) -> Self {
        Self { look_id, level: 1.0 }
    }
}

/// A move used in a scene (or a part of it): where its fixtures point while the scene is on stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SceneMove {
    pub move_id: i64,
}

impl SceneMove {
    pub fn of(move_id: i64) -> Self {
        Self { move_id }
    }
}

/// An extra key of a scene: switches a composition or a move on and off over the scene while it is on stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneKey {
    /// key 1–8
    pub slot: u32,
    /// the composition it plays; exactly one of composition and move
    pub composition_id: Option<i64>,
    pub move_id: Option<i64>,
    pub mode: KeyMode,
    /// time to fade in and out (0 = at once)
    #[serde(with = "crate::time::duration_millis")]
    pub fade: Duration,
}

impl SceneKey {
    pub const SLOTS: u32 = 8;
    pub const MAX_FADE: Duration = Duration::from_secs(600);

    pub fn new(
        slot: i64,
        composition_id: Option<i64>,
        move_id: Option<i64>,
        mode: KeyMode,
        fade: Duration,
    ) -> DomainResult<Self> {
        Validation::new()
            .require(
                (1..=Self::SLOTS as i64).contains(&slot),
                format!("slot must be between 1 and {}, was {slot}", Self::SLOTS),
            )
            .require(fade <= Self::MAX_FADE, "fade must be between 0 and 10 minutes")
            .require(
                composition_id.is_some() != move_id.is_some(),
                format!("key {slot} plays either a composition or a move"),
            )
            .finish()?;
        Ok(Self { slot: slot as u32, composition_id, move_id, mode, fade })
    }

    /// Whether the key plays the composition.
    pub fn plays(&self, composition: i64) -> bool {
        self.composition_id == Some(composition)
    }
}

/// The light of a part of a scene: from a marker in the script (`//## Marker (info)##`) to the next. Every part
/// stands on its own – what should stay on over the whole scene is chosen again for each part.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SceneSection {
    /// the name of the marker in the script
    pub marker: String,
    pub compositions: Vec<SceneComposition>,
    /// applied first, the compositions over them
    pub looks: Vec<SceneLook>,
    /// where the pan/tilt fixtures point; on the same fixture a later move wins
    pub moves: Vec<SceneMove>,
    /// fade times of the change into the part, none = the scene's
    pub timing: SectionTiming,
}

impl SceneSection {
    pub fn new(
        marker: &str,
        compositions: Vec<SceneComposition>,
        looks: Vec<SceneLook>,
        moves: Vec<SceneMove>,
        timing: SectionTiming,
    ) -> DomainResult<Self> {
        validate_parts(&compositions, &looks, &moves, &format!("the part {marker}"))?;
        Ok(Self { marker: marker.to_string(), compositions, looks, moves, timing })
    }

    pub fn empty(marker: &str) -> Self {
        Self {
            marker: marker.to_string(),
            compositions: Vec::new(),
            looks: Vec::new(),
            moves: Vec::new(),
            timing: SectionTiming::NONE,
        }
    }

    /// Nothing chosen: the part is dark and fades with the times of the scene.
    pub fn is_empty(&self) -> bool {
        self.compositions.is_empty() && self.looks.is_empty() && self.moves.is_empty() && self.timing.is_none()
    }
}

fn validate_parts(
    compositions: &[SceneComposition],
    looks: &[SceneLook],
    moves: &[SceneMove],
    place: &str,
) -> DomainResult<()> {
    let mut composition_ids = HashSet::new();
    let mut look_ids = HashSet::new();
    let mut move_ids = HashSet::new();
    Validation::new()
        .require(
            compositions.iter().all(|c| composition_ids.insert(c.composition_id)),
            format!("a composition is in {place} twice"),
        )
        .require(looks.iter().all(|l| look_ids.insert(l.look_id)), format!("a look is in {place} twice"))
        .require(moves.iter().all(|m| move_ids.insert(m.move_id)), format!("a move is in {place} twice"))
        .finish()
}

/// The third level of the show: a set of compositions (and looks) that run side by side from GO, and the extra
/// keys usable while the scene is on stage. Fixtures in none of them are dark in it. Light markers in the script
/// split the scene into parts with light of their own ([`Scene::sections`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub id: SceneId,
    pub project_id: ProjectId,
    pub spec: SceneSpec,
    /// in order: on the same attribute a later one wins (intensity: the highest)
    pub compositions: Vec<SceneComposition>,
    pub keys: Vec<SceneKey>,
    /// looks used directly, applied before the compositions
    pub looks: Vec<SceneLook>,
    /// where the pan/tilt fixtures point, applied after the compositions
    pub moves: Vec<SceneMove>,
    /// the light of the parts after the markers of the script, by marker name; a marker without one is dark
    pub sections: Vec<SceneSection>,
}

impl Scene {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: SceneId,
        project_id: ProjectId,
        spec: SceneSpec,
        compositions: Vec<SceneComposition>,
        keys: Vec<SceneKey>,
        looks: Vec<SceneLook>,
        moves: Vec<SceneMove>,
        sections: Vec<SceneSection>,
    ) -> DomainResult<Self> {
        validate_parts(&compositions, &looks, &moves, "the scene")?;
        let mut slots = HashSet::new();
        let mut markers = HashSet::new();
        Validation::new()
            .require(keys.iter().all(|k| slots.insert(k.slot)), "a key is used twice")
            .require(sections.iter().all(|s| markers.insert(s.marker.clone())), "a marker has two parts")
            .finish()?;
        Ok(Self { id, project_id, spec, compositions, keys, looks, moves, sections })
    }

    /// A scene without compositions and keys yet.
    pub fn bare(id: SceneId, project_id: ProjectId, spec: SceneSpec) -> Self {
        Self {
            id,
            project_id,
            spec,
            compositions: Vec::new(),
            keys: Vec::new(),
            looks: Vec::new(),
            moves: Vec::new(),
            sections: Vec::new(),
        }
    }

    /// The light of the part after a marker; empty (dark) if none is chosen.
    pub fn section(&self, marker: &str) -> SceneSection {
        self.sections.iter().find(|s| s.marker == marker).cloned().unwrap_or_else(|| SceneSection::empty(marker))
    }

    /// The scene with other compositions, looks and moves at its start (before the first marker).
    pub fn with_start(
        &self,
        compositions: Vec<SceneComposition>,
        looks: Vec<SceneLook>,
        moves: Vec<SceneMove>,
    ) -> DomainResult<Scene> {
        Scene::new(self.id, self.project_id, self.spec.clone(), compositions, self.keys.clone(), looks, moves, self.sections.clone())
    }

    /// The scene with the light of a part replaced (an empty part is dropped).
    pub fn with_section(&self, section: SceneSection) -> Scene {
        let mut sections: Vec<SceneSection> =
            self.sections.iter().filter(|s| s.marker != section.marker).cloned().collect();
        if !section.is_empty() {
            sections.push(section);
        }
        Scene { sections, ..self.clone() }
    }

    /// Whether the move plays anywhere in the scene: at its start, in a part after a marker or on a key.
    pub fn contains_move(&self, move_id: i64) -> bool {
        self.moves.iter().any(|m| m.move_id == move_id)
            || self.sections.iter().any(|s| s.moves.iter().any(|m| m.move_id == move_id))
            || self.keys.iter().any(|k| k.move_id == Some(move_id))
    }

    /// Whether the composition plays anywhere in the scene (start or a part after a marker).
    pub fn contains(&self, composition_id: i64) -> bool {
        self.compositions.iter().any(|c| c.composition_id == composition_id)
            || self.sections.iter().any(|s| s.compositions.iter().any(|c| c.composition_id == composition_id))
    }

    /// Whether the look is used directly anywhere in the scene.
    pub fn contains_look(&self, look_id: i64) -> bool {
        self.looks.iter().any(|l| l.look_id == look_id)
            || self.sections.iter().any(|s| s.looks.iter().any(|l| l.look_id == look_id))
    }
}
