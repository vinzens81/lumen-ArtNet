//! How the desktop app runs Lumen: with its window on this computer, or only for the devices in the network. The
//! start window asks; "Remember my choice" saves the answer in the data folder, so the next start skips the question
//! until "Ask at Next Start" forgets it again.

use std::io;
use std::path::{Path, PathBuf};

/// File in the data folder with the remembered choice.
pub const FILE: &str = "start-mode";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    /// the whole interface in a window on this computer
    Window,
    /// no interface here: network access on, operated from tablets, phones and other computers
    Network,
}

impl StartMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::Network => "network",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text.trim() {
            "window" => Some(Self::Window),
            "network" => Some(Self::Network),
            _ => None,
        }
    }
}

fn file(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// The remembered choice; `None` when the start window should ask (nothing saved, or the file is unreadable).
pub fn remembered(data_dir: &Path) -> Option<StartMode> {
    std::fs::read_to_string(file(data_dir)).ok().and_then(|text| StartMode::parse(&text))
}

pub fn remember(data_dir: &Path, mode: StartMode) -> io::Result<()> {
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(file(data_dir), format!("{}\n", mode.as_str()))
}

/// Forgets the choice: the next start asks again.
pub fn forget(data_dir: &Path) -> io::Result<()> {
    match std::fs::remove_file(file(data_dir)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_when_nothing_is_remembered() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(remembered(dir.path()), None);
    }

    #[test]
    fn remembers_and_forgets_the_choice() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("Lumen");
        remember(&data, StartMode::Network).unwrap();
        assert_eq!(remembered(&data), Some(StartMode::Network));
        remember(&data, StartMode::Window).unwrap();
        assert_eq!(remembered(&data), Some(StartMode::Window));
        forget(&data).unwrap();
        assert_eq!(remembered(&data), None);
        forget(&data).unwrap();
    }

    #[test]
    fn an_unknown_choice_asks_again() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(FILE), "fullscreen\n").unwrap();
        assert_eq!(remembered(dir.path()), None);
    }

    #[test]
    fn modes_round_trip() {
        for mode in [StartMode::Window, StartMode::Network] {
            assert_eq!(StartMode::parse(mode.as_str()), Some(mode));
        }
    }
}
