//! The fixture library: profiles as YAML files in a directory (with subdirectories), and import of fixtures from
//! the Open Fixture Library.

pub mod document;
pub mod ofl;

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use lumen_application::library::{Converted, FixtureTypeFiles, FixtureTypeSource, LoadResult, SourcedFixtureType};
use lumen_application::{AppError, AppResult};
use lumen_domain::library::{FixtureType, LibraryIssue};

fn is_yaml(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "yml" || e == "yaml")
}

/// All YAML files below a directory, sorted.
fn yaml_files(directory: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut result = Vec::new();
    let mut pending = vec![directory.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() && is_yaml(&entry.path()) {
                result.push(entry.path());
            }
        }
    }
    result.sort();
    Ok(result)
}

fn relative(directory: &Path, file: &Path) -> String {
    file.strip_prefix(directory).unwrap_or(file).to_string_lossy().into_owned()
}

/// Loads fixture types from all `*.yml`/`*.yaml` files of a directory (including subdirectories).
pub struct YamlFixtureTypeSource {
    directory: PathBuf,
}

impl YamlFixtureTypeSource {
    pub fn new(directory: impl Into<PathBuf>) -> Self {
        Self { directory: directory.into() }
    }
}

impl FixtureTypeSource for YamlFixtureTypeSource {
    fn load_all(&self) -> LoadResult {
        let directory_name = self.directory.display().to_string();
        if !self.directory.is_dir() {
            return LoadResult {
                fixture_types: vec![],
                issues: vec![LibraryIssue::warning(&directory_name, None, "Fixture library directory does not exist")],
            };
        }
        let mut fixture_types = Vec::new();
        let mut issues = Vec::new();
        let files = match yaml_files(&self.directory) {
            Ok(files) => files,
            Err(e) => {
                issues.push(LibraryIssue::error(&directory_name, None, format!("Directory is not readable: {e}")));
                vec![]
            }
        };
        for file in files {
            let source = relative(&self.directory, &file);
            let text = match std::fs::read_to_string(&file) {
                Ok(text) => text,
                Err(e) => {
                    issues.push(LibraryIssue::error(&source, None, format!("File is not readable: {e}")));
                    continue;
                }
            };
            if text.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with('#')) {
                issues.push(LibraryIssue::error(&source, None, "File is empty"));
                continue;
            }
            match serde_yaml_ng::from_str::<document::FixtureTypeDocument>(&text) {
                Ok(parsed) => {
                    let (fixture_type, found) = document::map(parsed, &source);
                    issues.extend(found);
                    if let Some(fixture_type) = fixture_type {
                        fixture_types.push(SourcedFixtureType { fixture_type, source });
                    }
                }
                Err(e) => issues.push(LibraryIssue::error(&source, None, describe(&e))),
            }
        }
        LoadResult { fixture_types, issues }
    }
}

fn describe(e: &serde_yaml_ng::Error) -> String {
    let line = e.location().map(|l| format!(" (line {})", l.line())).unwrap_or_default();
    let message = e.to_string();
    if let Some(rest) = message.strip_prefix("unknown field `")
        && let Some((field, _)) = rest.split_once('`')
    {
        return format!("Unknown field '{field}'{line}");
    }
    let message = message.split(" at line ").next().unwrap_or(&message).to_string();
    format!("Invalid YAML{line}: {message}")
}

/// Converts OFL fixtures and writes profiles as YAML files into the library directory.
pub struct YamlFixtureTypeFiles {
    directory: PathBuf,
}

impl YamlFixtureTypeFiles {
    pub fn new(directory: impl AsRef<Path>) -> Self {
        let directory = std::path::absolute(directory.as_ref()).unwrap_or_else(|_| directory.as_ref().to_path_buf());
        Self { directory }
    }

    /// The file of a source, which must stay inside the library.
    fn resolve(&self, source: &str) -> AppResult<PathBuf> {
        let path = Path::new(source);
        let inside = path.components().all(|c| matches!(c, Component::Normal(_)));
        if !inside || path.extension().is_none_or(|e| e != "yml") {
            return Err(AppError::invalid(format!("'{source}' is not a profile file in the library")));
        }
        Ok(self.directory.join(path))
    }
}

impl FixtureTypeFiles for YamlFixtureTypeFiles {
    fn convert_ofl(&self, json: &str, manufacturer: &str) -> AppResult<Converted> {
        ofl::convert(json, manufacturer)
    }

    fn save(&self, fixture_type: &FixtureType, source: &str, comment: &str) -> AppResult<()> {
        let file = self.resolve(source)?;
        let parent = file.parent().expect("a file in the library has a directory");
        let failed = |e: std::io::Error| AppError::Internal(format!("Writing {} failed: {e}", file.display()));
        std::fs::create_dir_all(parent).map_err(failed)?;
        // the library watcher must never see a half-written file
        let temp = parent.join(format!(".import-{}.tmp", std::process::id()));
        std::fs::write(&temp, document::write(fixture_type, comment)).map_err(failed)?;
        std::fs::rename(&temp, &file).map_err(failed)
    }

    fn exists(&self, source: &str) -> bool {
        self.resolve(source).is_ok_and(|f| f.exists())
    }
}

/// Notices added, changed and removed YAML files in the library directory (including subdirectories), by
/// comparing file times and sizes at a fixed interval. A change is reported once the files have stopped changing
/// for one interval, so a half-saved file is not loaded.
pub struct LibraryDirectoryWatcher {
    running: Arc<AtomicBool>,
}

fn snapshot(directory: &Path) -> BTreeMap<String, (u128, u64)> {
    let Ok(files) = yaml_files(directory) else { return BTreeMap::new() };
    files
        .iter()
        .filter_map(|file| {
            let metadata = std::fs::metadata(file).ok()?;
            let modified = metadata.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis();
            Some((relative(directory, file), (modified, metadata.len())))
        })
        .collect()
}

impl LibraryDirectoryWatcher {
    pub fn start(directory: PathBuf, interval: Duration, on_change: impl Fn() + Send + 'static) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let flag = running.clone();
        std::thread::Builder::new()
            .name("lumen-library-watcher".into())
            .spawn(move || {
                let mut reported = snapshot(&directory);
                let mut pending = None;
                while flag.load(Ordering::SeqCst) {
                    std::thread::sleep(interval);
                    let current = snapshot(&directory);
                    if current == reported {
                        pending = None;
                    } else if pending.as_ref() == Some(&current) {
                        reported = current;
                        pending = None;
                        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(&on_change)).is_err() {
                            log::warn!("Reloading the fixture library failed");
                        }
                    } else {
                        pending = Some(current); // still changing: wait one more interval
                    }
                }
            })
            .expect("library watcher thread could not be started");
        Self { running }
    }
}

impl Drop for LibraryDirectoryWatcher {
    fn drop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project_library() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixture-types")
    }

    #[test]
    fn loads_the_bundled_library_without_errors() {
        let result = YamlFixtureTypeSource::new(project_library()).load_all();
        let errors: Vec<_> = result.issues.iter().filter(|i| i.is_error()).collect();
        assert!(errors.is_empty(), "{errors:?}");
        assert!(result.fixture_types.len() > 5);
    }

    #[test]
    fn written_profiles_read_back_the_same() {
        let result = YamlFixtureTypeSource::new(project_library()).load_all();
        for sourced in result.fixture_types {
            let text = document::write(&sourced.fixture_type, "comment");
            let parsed = serde_yaml_ng::from_str(&text).unwrap();
            let (read, issues) = document::map(parsed, "x.yml");
            assert!(issues.is_empty(), "{issues:?}");
            assert_eq!(read.unwrap(), sourced.fixture_type, "{}", sourced.source);
        }
    }

    #[test]
    fn reports_unknown_fields_and_functions() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.yml"), "id: a\nmanufacturer: X\nmodel: A\ncategory: par\ncolour: red\n").unwrap();
        std::fs::write(
            dir.path().join("b.yml"),
            "id: b\nmanufacturer: X\nmodel: B\ncategory: par\nmodes:\n  - name: m\n    channels:\n      - function: laser\n",
        )
        .unwrap();
        let result = YamlFixtureTypeSource::new(dir.path()).load_all();
        let messages: Vec<&str> = result.issues.iter().map(|i| i.message.as_str()).collect();
        assert!(messages[0].starts_with("Unknown field 'colour'"), "{messages:?}");
        assert_eq!(messages[1], "Mode 'm': unknown function 'laser'");
        assert!(result.fixture_types.is_empty());
    }

    #[test]
    fn files_stay_inside_the_library() {
        let dir = tempfile::tempdir().unwrap();
        let files = YamlFixtureTypeFiles::new(dir.path());
        assert!(files.resolve("../x.yml").is_err());
        assert!(files.resolve("/etc/x.yml").is_err());
        assert!(files.resolve("a/x.yml").is_ok());
    }
}
