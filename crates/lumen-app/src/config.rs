//! Settings of Lumen. They come from defaults, an optional YAML file (`config/lumen.yml`, or the one given with
//! `--config=<file>`) and `--name=value` arguments, later ones winning. The names are those of the YAML file joined
//! with dots, e.g. `--server.port=8099` or `--lumen.artnet.enabled=false`.

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_yaml_ng::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// address the server listens on unless network access is enabled
    pub address: Ipv4Addr,
    pub port: u16,
    /// accept connections from other devices regardless of the setting in the UI
    pub network_access: bool,
    pub fixture_library_dir: PathBuf,
    pub fixture_library_watch_interval: Duration,
    pub database_file: PathBuf,
    pub backup_dir: PathBuf,
    pub backup_keep: usize,
    /// the built web UI; none = API only
    pub web_dir: Option<PathBuf>,
    /// render loop rate (Art-Net allows at most 44 frames per second)
    pub output_rate_hz: u32,
    pub artnet: ArtNet,
    pub sacn: Sacn,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArtNet {
    pub enabled: bool,
    pub bind_address: Ipv4Addr,
    pub port: u16,
    pub broadcast_address: Ipv4Addr,
    pub listen_port: u16,
    pub poll_interval: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sacn {
    pub enabled: bool,
    pub bind_address: Ipv4Addr,
    pub port: u16,
    pub source_name: String,
    /// a UUID; empty = derived from the computer's name
    pub cid: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            address: Ipv4Addr::LOCALHOST,
            port: 8080,
            network_access: false,
            fixture_library_dir: "fixture-types".into(),
            fixture_library_watch_interval: Duration::from_secs(2),
            database_file: "data/lumen.sqlite".into(),
            backup_dir: "data/backups".into(),
            backup_keep: 30,
            web_dir: Some("lumen-frontend/dist".into()),
            output_rate_hz: 40,
            artnet: ArtNet {
                enabled: true,
                bind_address: Ipv4Addr::UNSPECIFIED,
                port: 6454,
                broadcast_address: Ipv4Addr::BROADCAST,
                listen_port: 6454,
                poll_interval: Duration::from_secs(3),
            },
            sacn: Sacn {
                enabled: true,
                bind_address: Ipv4Addr::UNSPECIFIED,
                port: 5568,
                source_name: "Lumen".into(),
                cid: String::new(),
            },
        }
    }
}

/// The YAML file used when no `--config` is given (if it exists).
pub const DEFAULT_FILE: &str = "config/lumen.yml";

impl Settings {
    /// Reads the settings from the command line arguments (without the program name).
    pub fn from_args(args: &[String]) -> Result<Self, String> {
        Self::from_args_with(BTreeMap::new(), args)
    }

    /// Like [`Settings::from_args`], with other defaults for some settings (e.g. the data folder of the desktop app).
    pub fn from_args_with(defaults: BTreeMap<String, String>, args: &[String]) -> Result<Self, String> {
        let mut values = BTreeMap::new();
        let mut file = None;
        for arg in args {
            let Some((name, value)) = arg.strip_prefix("--").and_then(|a| a.split_once('=')) else {
                return Err(format!("Expected --name=value, got '{arg}'"));
            };
            if name == "config" {
                file = Some(PathBuf::from(value));
            } else {
                values.insert(name.to_string(), value.to_string());
            }
        }
        let mut merged = defaults;
        match &file {
            Some(file) => merged.extend(read_file(file)?),
            None if Path::new(DEFAULT_FILE).exists() => merged.extend(read_file(Path::new(DEFAULT_FILE))?),
            None => {}
        }
        merged.extend(values);
        Self::from_values(&merged)
    }

    /// The settings with the given values (dotted names) instead of the defaults.
    pub fn from_values(values: &BTreeMap<String, String>) -> Result<Self, String> {
        let mut settings = Self::default();
        let mut errors = vec![];
        for (name, value) in values {
            if let Err(e) = settings.set(name, value) {
                errors.push(format!("{name}: {e}"));
            }
        }
        if errors.is_empty() { Ok(settings) } else { Err(errors.join("; ")) }
    }

    fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let value = value.trim();
        match name {
            "server.address" => self.address = ip(value)?,
            "server.port" => self.port = number(value)?,
            "lumen.network-access" => self.network_access = flag(value)?,
            "lumen.fixture-library-dir" => self.fixture_library_dir = value.into(),
            "lumen.fixture-library-watch-interval" => self.fixture_library_watch_interval = duration(value)?,
            "lumen.database-file" => self.database_file = value.into(),
            "lumen.backup.dir" => self.backup_dir = value.into(),
            "lumen.backup.keep" => self.backup_keep = number(value)?,
            "lumen.web-dir" => self.web_dir = if value.is_empty() { None } else { Some(value.into()) },
            "lumen.output.rate-hz" => self.output_rate_hz = number(value)?,
            "lumen.artnet.enabled" => self.artnet.enabled = flag(value)?,
            "lumen.artnet.bind-address" => self.artnet.bind_address = ip(value)?,
            "lumen.artnet.port" => self.artnet.port = number(value)?,
            "lumen.artnet.broadcast-address" => self.artnet.broadcast_address = ip(value)?,
            "lumen.artnet.listen-port" => self.artnet.listen_port = number(value)?,
            "lumen.artnet.poll-interval" => self.artnet.poll_interval = duration(value)?,
            "lumen.sacn.enabled" => self.sacn.enabled = flag(value)?,
            "lumen.sacn.bind-address" => self.sacn.bind_address = ip(value)?,
            "lumen.sacn.port" => self.sacn.port = number(value)?,
            "lumen.sacn.source-name" => self.sacn.source_name = value.into(),
            "lumen.sacn.cid" => {
                if !value.is_empty() {
                    uuid(value)?;
                }
                self.sacn.cid = value.into();
            }
            _ => return Err("unknown setting".into()),
        }
        Ok(())
    }

    /// Makes relative paths relative to `base`, e.g. the data folder of the desktop app.
    pub fn relative_to(mut self, base: &Path) -> Self {
        let resolve = |path: &mut PathBuf| {
            if path.is_relative() {
                *path = base.join(&*path);
            }
        };
        resolve(&mut self.database_file);
        resolve(&mut self.backup_dir);
        self
    }

    /// The sACN source id: the configured UUID, or one derived from the computer's name, so it stays the same
    /// across restarts (like Java's `UUID.nameUUIDFromBytes`, so receivers see the same source as before).
    pub fn sacn_cid(&self) -> [u8; 16] {
        if let Ok(cid) = uuid(&self.sacn.cid) {
            return cid;
        }
        let host = gethostname::gethostname().to_string_lossy().into_owned();
        name_uuid(format!("lumen-sacn:{host}").as_bytes())
    }
}

fn read_file(path: &Path) -> Result<BTreeMap<String, String>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let value: Value = serde_yaml_ng::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut values = BTreeMap::new();
    flatten("", &value, &mut values);
    Ok(values)
}

fn flatten(prefix: &str, value: &Value, into: &mut BTreeMap<String, String>) {
    match value {
        Value::Mapping(map) => {
            for (key, value) in map {
                let key = match key {
                    Value::String(s) => s.clone(),
                    other => serde_yaml_ng::to_string(other).unwrap_or_default().trim().to_string(),
                };
                let name = if prefix.is_empty() { key } else { format!("{prefix}.{key}") };
                flatten(&name, value, into);
            }
        }
        Value::Null => {
            into.insert(prefix.to_string(), String::new());
        }
        Value::String(s) => {
            into.insert(prefix.to_string(), s.clone());
        }
        other => {
            into.insert(prefix.to_string(), serde_yaml_ng::to_string(other).unwrap_or_default().trim().to_string());
        }
    }
}

fn ip(value: &str) -> Result<Ipv4Addr, String> {
    value.parse().map_err(|_| format!("'{value}' is not an IPv4 address"))
}

fn number<T: std::str::FromStr>(value: &str) -> Result<T, String> {
    value.parse().map_err(|_| format!("'{value}' is not a valid number"))
}

fn flag(value: &str) -> Result<bool, String> {
    match value.to_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(format!("'{value}' is not true or false")),
    }
}

/// `500ms`, `2s`, `1m` or plain milliseconds.
fn duration(value: &str) -> Result<Duration, String> {
    let invalid = || format!("'{value}' is not a duration like 500ms, 2s or 1m");
    let split = value.find(|c: char| !c.is_ascii_digit()).unwrap_or(value.len());
    let (amount, unit) = value.split_at(split);
    let amount: u64 = amount.parse().map_err(|_| invalid())?;
    match unit {
        "" | "ms" => Ok(Duration::from_millis(amount)),
        "s" => Ok(Duration::from_secs(amount)),
        "m" => Ok(Duration::from_secs(amount * 60)),
        _ => Err(invalid()),
    }
}

fn uuid(value: &str) -> Result<[u8; 16], String> {
    let hex: String = value.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("'{value}' is not a UUID"));
    }
    let mut bytes = [0u8; 16];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| format!("'{value}' is not a UUID"))?;
    }
    Ok(bytes)
}

/// A name-based UUID (version 3, MD5) of the bytes, as Java's `UUID.nameUUIDFromBytes`.
fn name_uuid(name: &[u8]) -> [u8; 16] {
    use md5::{Digest, Md5};
    let mut bytes: [u8; 16] = Md5::digest(name).into();
    bytes[6] = (bytes[6] & 0x0f) | 0x30;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn arguments_override_defaults() {
        let settings = Settings::from_args(&args(&[
            "--server.port=8099",
            "--lumen.artnet.enabled=false",
            "--lumen.artnet.poll-interval=500ms",
            "--lumen.database-file=data/test.db",
        ]))
        .unwrap();
        assert_eq!(settings.port, 8099);
        assert!(!settings.artnet.enabled);
        assert_eq!(settings.artnet.poll_interval, Duration::from_millis(500));
        assert_eq!(settings.database_file, PathBuf::from("data/test.db"));
        assert!(settings.sacn.enabled);
    }

    #[test]
    fn unknown_and_invalid_settings_are_rejected() {
        let error = Settings::from_args(&args(&["--server.prot=1", "--server.port=x"])).unwrap_err();
        assert!(error.contains("server.prot: unknown setting"), "{error}");
        assert!(error.contains("server.port: 'x' is not a valid number"), "{error}");
        assert!(Settings::from_args(&args(&["server.port"])).is_err());
    }

    #[test]
    fn yaml_file_is_flattened() {
        let dir = std::env::temp_dir().join(format!("lumen-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("lumen.yml");
        std::fs::write(&file, "server:\n  port: 9000\nlumen:\n  sacn:\n    enabled: false\n    cid: \"\"\n  backup:\n    keep: 5\n").unwrap();
        let settings = Settings::from_args(&args(&[&format!("--config={}", file.display()), "--server.port=9001"])).unwrap();
        assert_eq!(settings.port, 9001);
        assert!(!settings.sacn.enabled);
        assert_eq!(settings.backup_keep, 5);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cid_matches_java() {
        let cid = name_uuid(b"lumen-sacn:host");
        assert_eq!(cid[6] >> 4, 3);
        assert_eq!(cid[8] >> 6, 2);
        let configured = Settings::from_args(&args(&["--lumen.sacn.cid=12345678-1234-1234-1234-1234567890ab"])).unwrap();
        assert_eq!(configured.sacn_cid()[0..4], [0x12, 0x34, 0x56, 0x78]);
    }
}
