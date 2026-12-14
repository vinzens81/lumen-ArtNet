//! The persistence port: a small document store. Every entity is kept as one JSON document with its id and the id
//! of what it belongs to (its project, or for look revisions its look). Rules that reach over several entities –
//! deleting a project with everything in it, removing a fixture from groups – live in the services, so a storage
//! adapter only has to keep documents.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;

use lumen_domain::composition::Composition;
use lumen_domain::look::{LookRevision, NamedLook};
use lumen_domain::movement::{Figure, Move};
use lumen_domain::preset::Preset;
use lumen_domain::project::{Group, PatchedFixture, Project, Universe};
use lumen_domain::scene::Scene;

use crate::{AppError, AppResult};

/// The kinds of documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Project,
    Universe,
    Fixture,
    Group,
    Look,
    /// owner: the look
    LookRevision,
    Composition,
    Scene,
    Preset,
    Figure,
    Move,
    /// one document per project (id = project id)
    Faders,
    /// one document per project (id = project id)
    ExpectedNodes,
    /// one document per project (id = project id)
    PartyMatrix,
    /// one document per project (id = project id)
    PlaybackState,
}

impl Kind {
    pub const ALL: [Kind; 15] = [
        Kind::Project,
        Kind::Universe,
        Kind::Fixture,
        Kind::Group,
        Kind::Look,
        Kind::LookRevision,
        Kind::Composition,
        Kind::Scene,
        Kind::Preset,
        Kind::Figure,
        Kind::Move,
        Kind::Faders,
        Kind::ExpectedNodes,
        Kind::PartyMatrix,
        Kind::PlaybackState,
    ];

    /// Stored name of the kind.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Project => "project",
            Kind::Universe => "universe",
            Kind::Fixture => "fixture",
            Kind::Group => "group",
            Kind::Look => "look",
            Kind::LookRevision => "look_revision",
            Kind::Composition => "composition",
            Kind::Scene => "scene",
            Kind::Preset => "preset",
            Kind::Figure => "figure",
            Kind::Move => "move",
            Kind::Faders => "faders",
            Kind::ExpectedNodes => "expected_nodes",
            Kind::PartyMatrix => "party_matrix",
            Kind::PlaybackState => "playback_state",
        }
    }
}

/// A stored document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub id: i64,
    /// the project (or look) the document belongs to
    pub owner: i64,
    pub data: String,
}

/// A binary file, e.g. the floor plan image of a stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blob {
    pub content_type: String,
    pub data: Vec<u8>,
}

/// Keeps documents, settings and files. Implementations must be safe to call from several threads.
pub trait Store: Send + Sync {
    /// Stores a new document under a fresh id; `data` receives the id.
    fn insert(&self, kind: Kind, owner: i64, data: &dyn Fn(i64) -> String) -> AppResult<i64>;
    /// Creates or replaces a document under a known id.
    fn put(&self, kind: Kind, id: i64, owner: i64, data: &str) -> AppResult<()>;
    fn get(&self, kind: Kind, id: i64) -> AppResult<Option<Record>>;
    /// Documents of an owner (all documents of the kind for `None`), by id.
    fn list(&self, kind: Kind, owner: Option<i64>) -> AppResult<Vec<Record>>;
    fn delete(&self, kind: Kind, id: i64) -> AppResult<()>;
    /// Deletes all documents of a kind that belong to an owner.
    fn delete_owned(&self, kind: Kind, owner: i64) -> AppResult<()>;

    fn setting(&self, key: &str) -> AppResult<Option<String>>;
    /// `None` removes the setting.
    fn put_setting(&self, key: &str, value: Option<&str>) -> AppResult<()>;

    fn blob(&self, key: &str) -> AppResult<Option<Blob>>;
    /// `None` removes the file.
    fn put_blob(&self, key: &str, blob: Option<&Blob>) -> AppResult<()>;
}

/// An entity kept as a document.
pub trait Entity: Serialize + DeserializeOwned + Clone {
    const KIND: Kind;
    /// Name in messages, e.g. "Universe".
    const NAME: &'static str;
    fn id(&self) -> i64;
    fn owner(&self) -> i64;
    /// The same entity with a new id, for [`Db::create`].
    fn with_id(self, id: i64) -> Self;
}

macro_rules! entity {
    ($type:ty, $kind:ident, $name:literal, $owner:ident) => {
        impl Entity for $type {
            const KIND: Kind = Kind::$kind;
            const NAME: &'static str = $name;
            fn id(&self) -> i64 {
                self.id
            }
            fn owner(&self) -> i64 {
                self.$owner
            }
            fn with_id(mut self, id: i64) -> Self {
                self.id = id;
                self
            }
        }
    };
}

entity!(Project, Project, "Project", id);
entity!(Universe, Universe, "Universe", project_id);
entity!(PatchedFixture, Fixture, "Fixture", project_id);
entity!(Group, Group, "Group", project_id);
entity!(NamedLook, Look, "Look", project_id);
entity!(LookRevision, LookRevision, "Revision", look_id);
entity!(Composition, Composition, "Composition", project_id);
entity!(Scene, Scene, "Scene", project_id);
entity!(Preset, Preset, "Preset", project_id);
entity!(Figure, Figure, "Figure", project_id);
entity!(Move, Move, "Move", project_id);

/// Typed access to the store.
#[derive(Clone)]
pub struct Db(Arc<dyn Store>);

impl Db {
    pub fn new(store: Arc<dyn Store>) -> Self {
        Self(store)
    }

    /// A database in memory, for tests and trying things out.
    pub fn in_memory() -> Self {
        Self(Arc::new(MemoryStore::default()))
    }

    pub fn store(&self) -> &Arc<dyn Store> {
        &self.0
    }

    /// Entities of an owner, in the order they were created.
    pub fn all<T: Entity>(&self, owner: i64) -> AppResult<Vec<T>> {
        self.0.list(T::KIND, Some(owner))?.iter().map(|r| Ok(serde_json::from_str(&r.data)?)).collect()
    }

    /// All entities of a kind.
    pub fn every<T: Entity>(&self) -> AppResult<Vec<T>> {
        self.0.list(T::KIND, None)?.iter().map(|r| Ok(serde_json::from_str(&r.data)?)).collect()
    }

    pub fn find<T: Entity>(&self, id: i64) -> AppResult<Option<T>> {
        match self.0.get(T::KIND, id)? {
            Some(record) => Ok(Some(serde_json::from_str(&record.data)?)),
            None => Ok(None),
        }
    }

    /// The entity if it belongs to the owner, otherwise "… does not exist in project …".
    pub fn require<T: Entity>(&self, owner: i64, id: i64) -> AppResult<T> {
        match self.find::<T>(id)? {
            Some(entity) if entity.owner() == owner => Ok(entity),
            _ => Err(AppError::not_found(format!("{} {id} does not exist in project {owner}", T::NAME))),
        }
    }

    /// Stores a new entity; its id is replaced by a fresh one.
    pub fn create<T: Entity>(&self, entity: T) -> AppResult<T> {
        let owner = entity.owner();
        // serializing fails only for data that can never be stored; find out before taking an id
        serde_json::to_string(&entity)?;
        let id = self.0.insert(T::KIND, owner, &|id| {
            serde_json::to_string(&entity.clone().with_id(id)).expect("serializable a moment ago")
        })?;
        Ok(entity.with_id(id))
    }

    pub fn save<T: Entity>(&self, entity: &T) -> AppResult<()> {
        self.0.put(T::KIND, entity.id(), entity.owner(), &serde_json::to_string(entity)?)
    }

    pub fn delete<T: Entity>(&self, id: i64) -> AppResult<()> {
        self.0.delete(T::KIND, id)
    }

    /// The document of a project, e.g. its party matrix.
    pub fn doc<T: DeserializeOwned>(&self, kind: Kind, project_id: i64) -> AppResult<Option<T>> {
        match self.0.get(kind, project_id)? {
            Some(record) => Ok(Some(serde_json::from_str(&record.data)?)),
            None => Ok(None),
        }
    }

    pub fn put_doc<T: Serialize>(&self, kind: Kind, project_id: i64, value: &T) -> AppResult<()> {
        self.0.put(kind, project_id, project_id, &serde_json::to_string(value)?)
    }

    pub fn setting(&self, key: &str) -> AppResult<Option<String>> {
        self.0.setting(key)
    }

    pub fn put_setting(&self, key: &str, value: Option<&str>) -> AppResult<()> {
        self.0.put_setting(key, value)
    }
}

/// Keeps everything in memory.
#[derive(Default)]
pub struct MemoryStore {
    state: Mutex<MemoryState>,
}

#[derive(Default)]
struct MemoryState {
    next_id: HashMap<Kind, i64>,
    records: HashMap<Kind, BTreeMap<i64, Record>>,
    settings: HashMap<String, String>,
    blobs: HashMap<String, Blob>,
}

impl MemoryStore {
    fn state(&self) -> std::sync::MutexGuard<'_, MemoryState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Store for MemoryStore {
    fn insert(&self, kind: Kind, owner: i64, data: &dyn Fn(i64) -> String) -> AppResult<i64> {
        let mut state = self.state();
        let next = state.next_id.entry(kind).or_insert(1);
        let id = *next;
        *next += 1;
        let record = Record { id, owner, data: data(id) };
        state.records.entry(kind).or_default().insert(id, record);
        Ok(id)
    }

    fn put(&self, kind: Kind, id: i64, owner: i64, data: &str) -> AppResult<()> {
        let mut state = self.state();
        let next = state.next_id.entry(kind).or_insert(1);
        *next = (*next).max(id + 1);
        state.records.entry(kind).or_default().insert(id, Record { id, owner, data: data.to_string() });
        Ok(())
    }

    fn get(&self, kind: Kind, id: i64) -> AppResult<Option<Record>> {
        Ok(self.state().records.get(&kind).and_then(|r| r.get(&id)).cloned())
    }

    fn list(&self, kind: Kind, owner: Option<i64>) -> AppResult<Vec<Record>> {
        Ok(self
            .state()
            .records
            .get(&kind)
            .map(|records| records.values().filter(|r| owner.is_none_or(|o| r.owner == o)).cloned().collect())
            .unwrap_or_default())
    }

    fn delete(&self, kind: Kind, id: i64) -> AppResult<()> {
        if let Some(records) = self.state().records.get_mut(&kind) {
            records.remove(&id);
        }
        Ok(())
    }

    fn delete_owned(&self, kind: Kind, owner: i64) -> AppResult<()> {
        if let Some(records) = self.state().records.get_mut(&kind) {
            records.retain(|_, r| r.owner != owner);
        }
        Ok(())
    }

    fn setting(&self, key: &str) -> AppResult<Option<String>> {
        Ok(self.state().settings.get(key).cloned())
    }

    fn put_setting(&self, key: &str, value: Option<&str>) -> AppResult<()> {
        let mut state = self.state();
        match value {
            Some(value) => state.settings.insert(key.to_string(), value.to_string()),
            None => state.settings.remove(key),
        };
        Ok(())
    }

    fn blob(&self, key: &str) -> AppResult<Option<Blob>> {
        Ok(self.state().blobs.get(key).cloned())
    }

    fn put_blob(&self, key: &str, blob: Option<&Blob>) -> AppResult<()> {
        let mut state = self.state();
        match blob {
            Some(blob) => state.blobs.insert(key.to_string(), blob.clone()),
            None => state.blobs.remove(key),
        };
        Ok(())
    }
}
