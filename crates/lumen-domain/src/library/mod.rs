//! The fixture library: what a fixture model can do, independent of any project.

mod attribute;
mod channel;
mod fixture_type;
mod validator;

pub use attribute::{Attribute, AttributeGroup};
pub use channel::{ChannelDefinition, ChannelFunction, ChannelRange, FadeBehavior};
pub use fixture_type::{FixtureCategory, FixtureType, LibraryIssue, Mode, PhysicalProperties};
pub use validator::{validate_fixture_type, DMX_UNIVERSE_SIZE};
