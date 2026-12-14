//! Folders sort lists of looks and compositions; they mean nothing else.

/// Where things go unless told otherwise.
pub const MANUAL: &str = "Manual";
/// Where quick setup puts what it makes.
pub const GENERATED: &str = "Auto generated";
pub const MAX_LENGTH: usize = 40;

/// The folder without surrounding blanks; none or a blank one is [`MANUAL`].
pub fn normalize(folder: Option<&str>) -> String {
    match folder.map(str::trim) {
        Some(f) if !f.is_empty() => f.to_string(),
        _ => MANUAL.to_string(),
    }
}
