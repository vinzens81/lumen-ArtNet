use std::sync::{Arc, RwLock};

/// Areas of the application state that clients may need to refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StateTopic {
    /// Project list or project settings changed.
    Projects,
    /// Universes, fixtures or groups of the active project changed.
    Patch,
    /// Scenes of the active project changed.
    Scenes,
    /// Looks of the active project changed.
    Looks,
    /// Programmer values changed.
    Programmer,
    /// Art-Net nodes appeared, changed or went offline.
    Nodes,
    /// Playback position, fades or pause changed.
    Playback,
    /// Setup/show mode changed.
    Mode,
    /// Grand master or blackout changed.
    Output,
    /// New measurement of render loop and output (every second).
    Health,
    /// PIN or network access changed, or all clients were locked.
    Access,
    /// The fixture library was reloaded.
    Library,
    /// Compositions of the active project changed.
    Compositions,
    /// The stage preview of the composition editor started or stopped.
    StagePreview,
    /// Fields of the party matrix were switched on or off.
    Party,
    /// The party matrix of the active project changed.
    PartyMatrix,
    /// Presets of the active project were added, changed or removed.
    Presets,
    /// The fader setup of the active project changed.
    Faders,
    /// Figures or moves of the active project changed.
    Moves,
}

impl StateTopic {
    /// Name as the clients know it, e.g. `STAGE_PREVIEW`.
    pub fn id(self) -> &'static str {
        match self {
            StateTopic::Projects => "PROJECTS",
            StateTopic::Patch => "PATCH",
            StateTopic::Scenes => "SCENES",
            StateTopic::Looks => "LOOKS",
            StateTopic::Programmer => "PROGRAMMER",
            StateTopic::Nodes => "NODES",
            StateTopic::Playback => "PLAYBACK",
            StateTopic::Mode => "MODE",
            StateTopic::Output => "OUTPUT",
            StateTopic::Health => "HEALTH",
            StateTopic::Access => "ACCESS",
            StateTopic::Library => "LIBRARY",
            StateTopic::Compositions => "COMPOSITIONS",
            StateTopic::StagePreview => "STAGE_PREVIEW",
            StateTopic::Party => "PARTY",
            StateTopic::PartyMatrix => "PARTY_MATRIX",
            StateTopic::Presets => "PRESETS",
            StateTopic::Faders => "FADERS",
            StateTopic::Moves => "MOVES",
        }
    }
}

type Subscriber = Arc<dyn Fn(StateTopic) + Send + Sync>;

/// Publishes state changes to subscribers, e.g. the WebSocket adapter that keeps all clients in sync. Subscribers
/// are called synchronously and must return quickly; a panicking subscriber does not stop the others.
#[derive(Default)]
pub struct StateEvents {
    subscribers: RwLock<Vec<Subscriber>>,
}

impl StateEvents {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn subscribe(&self, subscriber: impl Fn(StateTopic) + Send + Sync + 'static) {
        self.subscribers.write().unwrap_or_else(|e| e.into_inner()).push(Arc::new(subscriber));
    }

    pub fn publish(&self, topic: StateTopic) {
        let subscribers = self.subscribers.read().unwrap_or_else(|e| e.into_inner()).clone();
        for subscriber in subscribers {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| subscriber(topic))).is_err() {
                log::warn!("State subscriber failed for {topic:?}");
            }
        }
    }
}

type Listener = Arc<dyn Fn() + Send + Sync>;

/// Notified after the active project or its patch may have changed, e.g. to reload the output engine.
#[derive(Default)]
pub struct PatchListeners {
    listeners: RwLock<Vec<Listener>>,
}

impl PatchListeners {
    pub fn add(&self, listener: impl Fn() + Send + Sync + 'static) {
        self.listeners.write().unwrap_or_else(|e| e.into_inner()).push(Arc::new(listener));
    }

    pub fn patch_changed(&self) {
        let listeners = self.listeners.read().unwrap_or_else(|e| e.into_inner()).clone();
        for listener in listeners {
            listener();
        }
    }
}
