//! Domain model of Lumen. Plain Rust: no I/O, no networking, no web or persistence frameworks.
//!
//! Only `serde` derives are used, so that adapters can store and send domain values without mirroring every type;
//! the REST API still has DTOs of its own in the web adapter.

pub mod composition;
pub mod error;
pub mod folders;
pub mod library;
pub mod look;
pub mod movement;
pub mod output;
pub mod party;
pub mod playback;
pub mod preset;
pub mod project;
pub mod scene;
pub mod time;

pub use error::{DomainError, DomainResult, Validation};

/// Severity of an issue in the fixture library or the patch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IssueSeverity {
    /// The affected fixture type or file is not loaded.
    Error,
    /// The fixture type is loaded but should be fixed.
    Warning,
}
