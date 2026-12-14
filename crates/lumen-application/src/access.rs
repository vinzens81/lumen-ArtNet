//! Protects setup against changes during a performance: with a PIN, a client has to unlock before it may change the
//! configuration, and entering show mode locks all clients again. Show operation (GO, master, blackout) is always
//! allowed. Also decides whether other devices in the network may connect.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD_NO_PAD;
use lumen_domain::output::OperatingMode;
use lumen_domain::time::{Clock, Instant};

use crate::events::{StateEvents, StateTopic};
use crate::party::ModeSource;
use crate::store::Db;
use crate::{AppError, AppResult};

const PIN_KEY: &str = "config_pin_hash";
const NETWORK_KEY: &str = "network_access";
pub const MAX_FAILURES: u32 = 5;
pub const BLOCK_TIME: Duration = Duration::from_secs(30);

/// Result of entering a PIN.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockResult {
    /// unlocked for the given lock epoch
    Unlocked(u64),
    WrongPin,
    /// too many wrong PINs; try again after the given time
    Blocked(Duration),
}

struct Failures {
    count: u32,
    blocked_until: Option<Instant>,
    last_mode: OperatingMode,
}

pub struct AccessService {
    db: Db,
    clock: Arc<dyn Clock>,
    events: Arc<StateEvents>,
    network_access_forced: bool,
    network_access_active: bool,
    epoch: AtomicU64,
    failures: Mutex<Failures>,
}

impl AccessService {
    /// `network_access_forced`: network access is switched on by configuration, regardless of the setting.
    pub fn new(
        db: Db,
        mode: ModeSource,
        clock: Arc<dyn Clock>,
        events: Arc<StateEvents>,
        network_access_forced: bool,
    ) -> Arc<Self> {
        let saved = setting_on(&db);
        let service = Arc::new(Self {
            db,
            clock,
            events: events.clone(),
            network_access_forced,
            network_access_active: network_access_forced || saved,
            epoch: AtomicU64::new(1),
            failures: Mutex::new(Failures { count: 0, blocked_until: None, last_mode: mode() }),
        });
        let weak: Weak<Self> = Arc::downgrade(&service);
        events.subscribe(move |topic| {
            if topic == StateTopic::Mode
                && let Some(service) = weak.upgrade()
            {
                service.mode_changed(mode());
            }
        });
        service
    }

    fn mode_changed(&self, current: OperatingMode) {
        let lock = {
            let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
            // leaving setup for show or party mode locks every client
            let lock = current != OperatingMode::Setup && failures.last_mode == OperatingMode::Setup;
            failures.last_mode = current;
            lock
        };
        if lock {
            self.lock_all();
        }
    }

    pub fn pin_set(&self) -> bool {
        matches!(self.db.setting(PIN_KEY), Ok(Some(_)))
    }

    /// Sets a PIN of 4–12 digits, or removes it with `None`. Locks all clients.
    pub fn set_pin(&self, pin: Option<&str>) -> AppResult<()> {
        match pin {
            Some(pin) => {
                if !(4..=12).contains(&pin.len()) || !pin.chars().all(|c| c.is_ascii_digit()) {
                    return Err(AppError::invalid("The PIN must have 4 to 12 digits"));
                }
                self.db.put_setting(PIN_KEY, Some(&pin_hash::hash(pin)))?;
            }
            None => self.db.put_setting(PIN_KEY, None)?,
        }
        self.lock_all();
        Ok(())
    }

    /// Checks the PIN. After several wrong PINs, checking is blocked for a while.
    pub fn unlock(&self, pin: &str) -> AppResult<UnlockResult> {
        let now = self.clock.now();
        let stored = self.db.setting(PIN_KEY)?;
        let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = failures.blocked_until
            && now < until
        {
            return Ok(UnlockResult::Blocked(until.duration_since(now)));
        }
        if stored.as_deref().is_none_or(|hash| pin_hash::matches(pin, hash)) {
            failures.count = 0;
            return Ok(UnlockResult::Unlocked(self.lock_epoch()));
        }
        failures.count += 1;
        if failures.count >= MAX_FAILURES {
            failures.count = 0;
            failures.blocked_until = Some(now + BLOCK_TIME);
            return Ok(UnlockResult::Blocked(BLOCK_TIME));
        }
        Ok(UnlockResult::WrongPin)
    }

    /// Increases whenever all clients are locked (show mode started, PIN changed). A client is unlocked as long as
    /// it unlocked during the current epoch.
    pub fn lock_epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    /// Locks every client, e.g. on request of one of them.
    pub fn lock_all(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        self.events.publish(StateTopic::Access);
    }

    /// Whether the server should accept connections from other devices (takes effect after a restart).
    pub fn network_access(&self) -> bool {
        setting_on(&self.db)
    }

    pub fn set_network_access(&self, enabled: bool) -> AppResult<()> {
        self.db.put_setting(NETWORK_KEY, Some(if enabled { "true" } else { "false" }))?;
        self.events.publish(StateTopic::Access);
        Ok(())
    }

    /// Whether the running server accepts connections from other devices.
    pub fn network_access_active(&self) -> bool {
        self.network_access_active
    }

    pub fn network_access_forced(&self) -> bool {
        self.network_access_forced
    }
}

fn setting_on(db: &Db) -> bool {
    matches!(db.setting(NETWORK_KEY), Ok(Some(v)) if v == "true")
}

/// Salted PBKDF2 hash of the configuration PIN, stored as `pbkdf2-sha256$<iterations>$<salt>$<hash>`.
mod pin_hash {
    use super::*;

    const PREFIX: &str = "pbkdf2-sha256";
    const ITERATIONS: u32 = 210_000;

    fn derive(pin: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
        let mut out = [0u8; 32];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pin.as_bytes(), salt, iterations, &mut out);
        out
    }

    pub fn hash(pin: &str) -> String {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).expect("no random numbers available");
        format!(
            "{PREFIX}${ITERATIONS}${}${}",
            STANDARD_NO_PAD.encode(salt),
            STANDARD_NO_PAD.encode(derive(pin, &salt, ITERATIONS))
        )
    }

    pub fn matches(pin: &str, stored: &str) -> bool {
        let parts: Vec<&str> = stored.split('$').collect();
        if parts.len() != 4 || parts[0] != PREFIX {
            return false;
        }
        let (Ok(iterations), Ok(salt), Ok(expected)) =
            (parts[1].parse::<u32>(), STANDARD_NO_PAD.decode(parts[2]), STANDARD_NO_PAD.decode(parts[3]))
        else {
            return false;
        };
        let actual = derive(pin, &salt, iterations);
        // constant time comparison
        expected.len() == actual.len() && expected.iter().zip(actual.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn hashes_match_only_their_pin() {
            let stored = hash("1234");
            assert!(matches("1234", &stored));
            assert!(!matches("1235", &stored));
            assert!(!matches("1234", "garbage"));
        }
    }
}
