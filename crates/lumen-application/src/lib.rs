//! Lumen use cases and ports. Depends only on the domain; knows no framework, no database and no network.

pub mod composition;
pub mod error;
pub mod events;
pub mod library;
pub mod look;
pub mod movement;
pub mod output;
pub mod party;
pub mod playback;
pub mod preset;
pub mod preview;
pub mod project;
pub mod scene;
pub mod store;

pub use error::{AppError, AppResult};
