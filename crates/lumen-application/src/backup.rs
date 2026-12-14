//! Backups of the whole database: automatically when show mode starts and when another project is activated, plus on
//! request.

use std::sync::{Arc, Mutex, Weak};

use lumen_domain::output::OperatingMode;
use lumen_domain::time::Instant;

use crate::events::{StateEvents, StateTopic};
use crate::party::ModeSource;
use crate::playback::BackgroundWriter;
use crate::project::Projects;
use crate::AppResult;

/// A copy of the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub name: String,
    pub created_at: Instant,
    pub size_bytes: u64,
}

/// Consistent copies of the whole database; old copies are removed automatically.
pub trait DatabaseBackups: Send + Sync {
    /// `reason`: short word for the file name, e.g. `startup` or `show`.
    fn create(&self, reason: &str) -> AppResult<Backup>;
    /// Existing backups, newest first.
    fn list(&self) -> AppResult<Vec<Backup>>;
    /// Where backups are stored, for display.
    fn location(&self) -> String;
}

struct Seen {
    mode: OperatingMode,
    active_project: Option<i64>,
}

pub struct BackupService {
    backups: Arc<dyn DatabaseBackups>,
    projects: Projects,
    mode: ModeSource,
    writer: Arc<BackgroundWriter>,
    seen: Mutex<Seen>,
}

impl BackupService {
    pub fn new(
        backups: Arc<dyn DatabaseBackups>,
        projects: Projects,
        mode: ModeSource,
        writer: Arc<BackgroundWriter>,
        events: &StateEvents,
    ) -> Arc<Self> {
        let active_project = projects.active().ok().flatten().map(|p| p.id);
        let service = Arc::new(Self {
            backups,
            projects,
            seen: Mutex::new(Seen { mode: mode(), active_project }),
            mode,
            writer,
        });
        let weak: Weak<Self> = Arc::downgrade(&service);
        events.subscribe(move |topic| {
            if let Some(service) = weak.upgrade() {
                service.changed(topic);
            }
        });
        service
    }

    fn changed(&self, topic: StateTopic) {
        let mut seen = self.seen.lock().unwrap_or_else(|e| e.into_inner());
        match topic {
            StateTopic::Mode => {
                let current = (self.mode)();
                if current == OperatingMode::Show && seen.mode != OperatingMode::Show {
                    self.backup_in_background("show");
                }
                seen.mode = current;
            }
            StateTopic::Projects => {
                let current = self.projects.active().ok().flatten().map(|p| p.id);
                if current.is_some() && current != seen.active_project {
                    self.backup_in_background("project");
                }
                seen.active_project = current;
            }
            _ => {}
        }
    }

    /// Creates a backup without waiting; failures are only logged.
    pub fn backup_in_background(&self, reason: &str) {
        let backups = self.backups.clone();
        let reason = reason.to_string();
        self.writer.execute(move || match backups.create(&reason) {
            Ok(backup) => log::info!("Database backup {} created", backup.name),
            Err(e) => log::warn!("Database backup ({reason}) failed: {e}"),
        });
    }

    /// Newest first.
    pub fn backups(&self) -> AppResult<Vec<Backup>> {
        self.backups.list()
    }

    pub fn location(&self) -> String {
        self.backups.location()
    }

    pub fn create_backup(&self) -> AppResult<Backup> {
        self.backups.create("manual")
    }
}
