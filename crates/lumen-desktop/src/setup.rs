//! The data of the desktop app: database, backups and fixture library in the user's data folder, the log in the
//! user's log folder. The fixture profiles shipped with Lumen are copied into the library on every start: new ones
//! are added, unchanged ones updated, and those the user changed are kept, with the shipped version next to them.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq)]
pub struct DesktopSetup {
    pub data_dir: PathBuf,
    pub log_dir: PathBuf,
}

/// Remembers which version of each shipped profile was installed.
pub const MANIFEST: &str = ".bundled-profiles.properties";
/// Suffix of the shipped version of a profile the user changed.
pub const SHIPPED_SUFFIX: &str = ".shipped";

#[derive(Debug, Default, PartialEq)]
pub struct Profiles {
    pub copied: Vec<String>,
    pub updated: Vec<String>,
    pub kept: Vec<String>,
}

impl DesktopSetup {
    /// The folders of the operating system (as in `std::env::consts::OS`), the same as in the Java version:
    /// `~/Library/Application Support/Lumen` on macOS, `%APPDATA%\Lumen` on Windows, `~/.local/share/lumen` elsewhere.
    pub fn for_user(home: &Path, os: &str) -> Self {
        let (data, log) = match os {
            "macos" => ("Library/Application Support/Lumen", "Library/Logs/Lumen"),
            "windows" => ("AppData/Roaming/Lumen", "AppData/Local/Lumen/Logs"),
            _ => (".local/share/lumen", ".local/state/lumen"),
        };
        Self { data_dir: home.join(data), log_dir: home.join(log) }
    }

    pub fn fixture_library(&self) -> PathBuf {
        self.data_dir.join("fixture-types")
    }

    pub fn log_file(&self) -> PathBuf {
        self.log_dir.join("lumen.log")
    }

    /// Defaults for the server settings; arguments and the config file can still change them. The database has a
    /// name of its own, so the Java version's `lumen.db` in the same folder stays untouched.
    pub fn settings(&self) -> BTreeMap<String, String> {
        [
            ("lumen.database-file", self.data_dir.join("lumen.sqlite")),
            ("lumen.backup.dir", self.data_dir.join("backups")),
            ("lumen.fixture-library-dir", self.fixture_library()),
        ]
        .into_iter()
        .map(|(name, path)| (name.to_string(), path.display().to_string()))
        .collect()
    }

    /// Creates the folders and installs the shipped profiles.
    pub fn prepare(&self, bundled_library: &Path) -> io::Result<Profiles> {
        std::fs::create_dir_all(&self.data_dir)?;
        std::fs::create_dir_all(&self.log_dir)?;
        std::fs::create_dir_all(self.fixture_library())?;
        if bundled_library.is_dir() { install(bundled_library, &self.fixture_library()) } else { Ok(Profiles::default()) }
    }
}

fn files(dir: &Path, base: &Path, into: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files(&path, base, into)?;
        } else if path.is_file() {
            into.push(path.strip_prefix(base).map(Path::to_path_buf).unwrap_or(path));
        }
    }
    Ok(())
}

fn sha256(file: &Path) -> io::Result<String> {
    Ok(Sha256::digest(std::fs::read(file)?).iter().map(|b| format!("{b:02x}")).collect())
}

fn read_manifest(file: &Path) -> BTreeMap<String, String> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.replace("\\:", ":").replace("\\ ", " "), v.trim().to_string()))
        .collect()
}

fn write_manifest(file: &Path, manifest: &BTreeMap<String, String>) -> io::Result<()> {
    let mut text = String::from("#Fixture profiles shipped with Lumen, as installed – do not edit\n");
    for (key, hash) in manifest {
        text.push_str(&format!("{}={hash}\n", key.replace(' ', "\\ ").replace(':', "\\:")));
    }
    std::fs::write(file, text)
}

/// Copies the shipped profiles from `from` into the library `to`.
pub fn install(from: &Path, to: &Path) -> io::Result<Profiles> {
    let manifest_file = to.join(MANIFEST);
    let mut manifest = read_manifest(&manifest_file);
    let mut shipped_files = vec![];
    files(from, from, &mut shipped_files)?;
    shipped_files.sort();
    let mut profiles = Profiles::default();
    for relative in shipped_files {
        let key = relative.to_string_lossy().replace('\\', "/");
        let source = from.join(&relative);
        let target = to.join(&relative);
        let shipped = sha256(&source)?;
        let shipped_copy = target.with_file_name(format!(
            "{}{SHIPPED_SUFFIX}",
            target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        ));
        if !target.exists() {
            if manifest.contains_key(&key) {
                continue; // installed before and deleted by the user
            }
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&source, &target)?;
            profiles.copied.push(key.clone());
        } else {
            let current = sha256(&target)?;
            if current == shipped {
                let _ = std::fs::remove_file(&shipped_copy);
            } else if manifest.get(&key) == Some(&current) {
                std::fs::copy(&source, &target)?;
                profiles.updated.push(key.clone());
            } else {
                // changed by the user (or installed before versions were remembered): keep it
                std::fs::copy(&source, &shipped_copy)?;
                profiles.kept.push(key);
                continue;
            }
        }
        manifest.insert(key, shipped);
    }
    write_manifest(&manifest_file, &manifest)?;
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn new_profiles_are_copied_unchanged_updated_and_changed_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (shipped, library) = (dir.path().join("shipped"), dir.path().join("library"));
        write(&shipped.join("acme/par.yaml"), "v1");
        write(&shipped.join("acme/spot.yaml"), "v1");
        write(&shipped.join("acme/wash.yaml"), "v1");
        let first = install(&shipped, &library).unwrap();
        assert_eq!(first.copied, ["acme/par.yaml", "acme/spot.yaml", "acme/wash.yaml"]);

        write(&library.join("acme/spot.yaml"), "mine");
        std::fs::remove_file(library.join("acme/wash.yaml")).unwrap();
        write(&shipped.join("acme/par.yaml"), "v2");
        write(&shipped.join("acme/spot.yaml"), "v2");
        let second = install(&shipped, &library).unwrap();
        assert_eq!(second, Profiles { copied: vec![], updated: vec!["acme/par.yaml".into()], kept: vec!["acme/spot.yaml".into()] });
        assert_eq!(std::fs::read_to_string(library.join("acme/par.yaml")).unwrap(), "v2");
        assert_eq!(std::fs::read_to_string(library.join("acme/spot.yaml")).unwrap(), "mine");
        assert_eq!(std::fs::read_to_string(library.join("acme/spot.yaml.shipped")).unwrap(), "v2");
        assert!(!library.join("acme/wash.yaml").exists(), "a profile the user deleted stays deleted");
    }

    #[test]
    fn folders_per_operating_system() {
        let home = Path::new("/home/someone");
        let folders = |os| {
            let setup = DesktopSetup::for_user(home, os);
            (setup.data_dir.clone(), setup.log_file())
        };
        assert_eq!(
            folders("macos"),
            (home.join("Library/Application Support/Lumen"), home.join("Library/Logs/Lumen/lumen.log"))
        );
        assert_eq!(folders("windows"), (home.join("AppData/Roaming/Lumen"), home.join("AppData/Local/Lumen/Logs/lumen.log")));
        assert_eq!(folders("linux"), (home.join(".local/share/lumen"), home.join(".local/state/lumen/lumen.log")));
        let database = home.join("Library/Application Support/Lumen/lumen.sqlite").display().to_string();
        assert_eq!(DesktopSetup::for_user(home, "macos").settings()["lumen.database-file"], database);
    }
}
