//! The fixture library: loaded from a source (e.g. YAML files), validated, kept in memory.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use lumen_domain::library::{validate_fixture_type, FixtureType, LibraryIssue};

use crate::events::{PatchListeners, StateEvents, StateTopic};
use crate::{AppError, AppResult};

/// A loaded fixture type with its origin (e.g. file name) for understandable error messages.
#[derive(Debug, Clone)]
pub struct SourcedFixtureType {
    pub fixture_type: FixtureType,
    pub source: String,
}

/// Result of loading the fixture library.
#[derive(Debug, Clone, Default)]
pub struct LoadResult {
    pub fixture_types: Vec<SourcedFixtureType>,
    pub issues: Vec<LibraryIssue>,
}

/// Source of fixture descriptions, e.g. a directory of YAML files.
pub trait FixtureTypeSource: Send + Sync {
    /// Loads all fixture types. Faulty entries are returned as issues.
    fn load_all(&self) -> LoadResult;
}

/// A fixture of another library converted to a Lumen fixture type.
#[derive(Debug, Clone)]
pub struct Converted {
    pub fixture_type: FixtureType,
    /// what got lost or simplified in the conversion
    pub warnings: Vec<String>,
}

/// Fixture type files of the library: converting profiles of other libraries and saving new profiles.
pub trait FixtureTypeFiles: Send + Sync {
    /// Converts a fixture of the Open Fixture Library ("OFL JSON" download).
    fn convert_ofl(&self, json: &str, manufacturer: &str) -> AppResult<Converted>;
    /// Writes a profile into the library, `source` relative to it, `comment` at the top of the file.
    fn save(&self, fixture_type: &FixtureType, source: &str, comment: &str) -> AppResult<()>;
    fn exists(&self, source: &str) -> bool;
}

#[derive(Default)]
struct Snapshot {
    types: HashMap<String, Arc<FixtureType>>,
    sources: HashMap<String, String>,
    issues: Vec<LibraryIssue>,
}

/// Loads the fixture library, validates it and keeps the latest valid state in memory.
pub struct FixtureLibrary {
    source: Box<dyn FixtureTypeSource>,
    snapshot: RwLock<Arc<Snapshot>>,
}

impl FixtureLibrary {
    pub fn new(source: Box<dyn FixtureTypeSource>) -> Self {
        Self { source, snapshot: RwLock::new(Arc::new(Snapshot::default())) }
    }

    /// A library of fixed fixture types, for tests.
    pub fn of(types: Vec<FixtureType>) -> Self {
        struct Fixed(Vec<FixtureType>);
        impl FixtureTypeSource for Fixed {
            fn load_all(&self) -> LoadResult {
                LoadResult {
                    fixture_types: self
                        .0
                        .iter()
                        .map(|t| SourcedFixtureType { fixture_type: t.clone(), source: format!("{}.yml", t.id) })
                        .collect(),
                    issues: vec![],
                }
            }
        }
        let library = Self::new(Box::new(Fixed(types)));
        library.reload();
        library
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshot.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Reloads the library. Fixture types with errors are skipped, warnings are only reported.
    pub fn reload(&self) {
        let result = self.source.load_all();
        let mut issues = result.issues;
        let mut snapshot = Snapshot::default();
        for sourced in result.fixture_types {
            let fixture_type = sourced.fixture_type;
            let type_issues = validate_fixture_type(&fixture_type, &sourced.source);
            let failed = type_issues.iter().any(LibraryIssue::is_error);
            issues.extend(type_issues);
            if failed {
                continue;
            }
            if let Some(existing) = snapshot.sources.get(&fixture_type.id) {
                issues.push(LibraryIssue::error(
                    &sourced.source,
                    Some(&fixture_type.id),
                    format!("id '{}' is already defined in {existing}, entry ignored", fixture_type.id),
                ));
                continue;
            }
            snapshot.sources.insert(fixture_type.id.clone(), sourced.source);
            snapshot.types.insert(fixture_type.id.clone(), Arc::new(fixture_type));
        }
        snapshot.issues = issues;
        *self.snapshot.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(snapshot);
    }

    /// All loaded fixture types, sorted by manufacturer and model.
    pub fn fixture_types(&self) -> Vec<Arc<FixtureType>> {
        let mut types: Vec<_> = self.snapshot().types.values().cloned().collect();
        types.sort_by_key(|t| (t.manufacturer.to_lowercase(), t.model.to_lowercase()));
        types
    }

    pub fn fixture_type(&self, id: &str) -> Option<Arc<FixtureType>> {
        self.snapshot().types.get(id).cloned()
    }

    /// Issues of the last load.
    pub fn issues(&self) -> Vec<LibraryIssue> {
        self.snapshot().issues.clone()
    }

    /// File of a loaded fixture type, relative to the library.
    pub fn source_of(&self, id: &str) -> Option<String> {
        self.snapshot().sources.get(id).cloned()
    }
}

/// Reloads the fixture library while Lumen is running: the output picks up the new channel layout and all clients
/// refresh the library.
pub struct LibraryReloader {
    library: Arc<FixtureLibrary>,
    patch: Arc<PatchListeners>,
    events: Arc<StateEvents>,
    lock: Mutex<()>,
}

impl LibraryReloader {
    pub fn new(library: Arc<FixtureLibrary>, patch: Arc<PatchListeners>, events: Arc<StateEvents>) -> Self {
        Self { library, patch, events, lock: Mutex::new(()) }
    }

    pub fn reload(&self) {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        self.library.reload();
        log::info!(
            "Fixture library reloaded: {} fixture types, {} issues",
            self.library.fixture_types().len(),
            self.library.issues().len()
        );
        self.patch.patch_changed();
        self.events.publish(StateTopic::Library);
    }
}

/// A fixture imported from another library.
#[derive(Debug, Clone)]
pub struct ImportResult {
    pub fixture_type: FixtureType,
    /// the new file, relative to the library
    pub source: String,
    /// what got lost or simplified, and warnings of the library check
    pub warnings: Vec<String>,
}

/// Adds profiles from other fixture libraries to the Lumen library.
pub struct FixtureImport {
    files: Box<dyn FixtureTypeFiles>,
    library: Arc<FixtureLibrary>,
    reloader: Arc<LibraryReloader>,
    today: Box<dyn Fn() -> String + Send + Sync>,
}

impl FixtureImport {
    /// `today` gives the date written into imported files, e.g. `2026-12-14`.
    pub fn new(
        files: Box<dyn FixtureTypeFiles>,
        library: Arc<FixtureLibrary>,
        reloader: Arc<LibraryReloader>,
        today: Box<dyn Fn() -> String + Send + Sync>,
    ) -> Self {
        Self { files, library, reloader, today }
    }

    /// Converts a fixture of the Open Fixture Library and saves it as a profile in the library.
    pub fn import_ofl(&self, json: &str, manufacturer: &str, replace: bool) -> AppResult<ImportResult> {
        let converted = self.files.convert_ofl(json, manufacturer)?;
        let fixture_type = converted.fixture_type;
        let issues = validate_fixture_type(&fixture_type, "import");
        let errors: Vec<String> = issues.iter().filter(|i| i.is_error()).map(|i| i.message.clone()).collect();
        if !errors.is_empty() {
            return Err(AppError::Invalid(errors));
        }
        let source = self
            .library
            .source_of(&fixture_type.id)
            .unwrap_or_else(|| format!("{}/{}.yml", folder(&fixture_type.manufacturer), fixture_type.id));
        if !replace && (self.library.fixture_type(&fixture_type.id).is_some() || self.files.exists(&source)) {
            return Err(AppError::conflict(format!(
                "The library already has a profile with id '{}' ({source}) – replace it or rename the fixture",
                fixture_type.id
            )));
        }
        let comment = format!(
            "Imported from the Open Fixture Library on {}\nhttps://open-fixture-library.org – check the channels before using it on stage",
            (self.today)()
        );
        self.files.save(&fixture_type, &source, &comment)?;
        self.reloader.reload();
        let mut warnings = converted.warnings;
        warnings.extend(issues.into_iter().map(|i| i.message));
        Ok(ImportResult { fixture_type, source, warnings })
    }
}

/// Folder of a manufacturer in the library: "Robe Lighting" → "robe-lighting".
fn folder(manufacturer: &str) -> String {
    let mut folder = String::new();
    for c in manufacturer.chars().flat_map(fold_accent) {
        if c.is_ascii_alphanumeric() {
            folder.push(c.to_ascii_lowercase());
        } else if !folder.ends_with('-') {
            folder.push('-');
        }
    }
    let folder = folder.trim_matches('-').to_string();
    if folder.is_empty() { "imported".into() } else { folder }
}

/// Removes accents from common Latin letters.
fn fold_accent(c: char) -> Vec<char> {
    let base = match c {
        'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => 'a',
        'À' | 'Á' | 'Â' | 'Ã' | 'Ä' | 'Å' => 'A',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => 'o',
        'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ö' | 'Ø' => 'O',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'ç' => 'c',
        'ñ' => 'n',
        other => other,
    };
    vec![base]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_of_manufacturers() {
        assert_eq!(folder("Robe Lighting"), "robe-lighting");
        assert_eq!(folder("Élation  Pro!"), "elation-pro");
        assert_eq!(folder("!!"), "imported");
    }
}
