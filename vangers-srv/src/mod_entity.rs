// Generic, server-owned entity records for modded content.
//
// The legacy Vanject map remains the protocol-6 representation. This store is
// the extensible path: stable type names, server-assigned ids with generations,
// bounded typed state and explicit world/owner visibility. The server stores
// and relays these records; it does not execute mod gameplay.

use std::collections::{BTreeSet, HashMap};

use crate::game_config::{FieldValue, GameConfigField};

pub const MAX_ENTITY_TYPES: usize = 256;
pub const MAX_ENTITIES: usize = 4096;
pub const MAX_STATE_FIELDS: usize = 64;
pub const MAX_SCHEMA_FIELDS: usize = 64;
pub const MAX_TYPE_NAME_LEN: usize = 96;
pub const MAX_FIELD_NAME_LEN: usize = 96;
pub const MAX_FIELD_TEXT_LEN: usize = 256;
// The relay keeps a bounded diagnostic/replay window. Older events are folded
// into a compact base snapshot so the live entity set and id allocation stay
// reconstructible without unbounded memory growth.
pub const MAX_RETAINED_EVENTS: usize = 4096;
const COMPACT_RETAIN_EVENTS: usize = MAX_RETAINED_EVENTS / 2;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

fn hash_u8(hash: &mut u64, value: u8) {
    hash_bytes(hash, &[value]);
}

fn hash_u32(hash: &mut u64, value: u32) {
    hash_bytes(hash, &value.to_le_bytes());
}

fn hash_u64(hash: &mut u64, value: u64) {
    hash_bytes(hash, &value.to_le_bytes());
}

fn hash_u16(hash: &mut u64, value: u16) {
    hash_bytes(hash, &value.to_le_bytes());
}

fn hash_string(hash: &mut u64, value: &str) {
    hash_u16(hash, value.len() as u16);
    hash_bytes(hash, value.as_bytes());
}

fn hash_entity(hash: &mut u64, entity: &ModEntity) {
    hash_u32(hash, entity.id.index);
    hash_u16(hash, entity.id.generation);
    hash_u16(hash, entity.type_symbol);
    hash_u16(hash, entity.type_version);
    hash_u8(hash, entity.owner);
    hash_u16(hash, entity.world);
    hash_bytes(hash, &entity.x.to_le_bytes());
    hash_bytes(hash, &entity.y.to_le_bytes());
    hash_bytes(hash, &entity.radius.to_le_bytes());
    hash_u32(hash, entity.revision);
    let mut state = entity.state.clone();
    state.sort_by(|a, b| a.name.cmp(&b.name));
    hash_u16(hash, state.len() as u16);
    for field in &state {
        hash_string(hash, &field.name);
        hash_u8(hash, field.value.type_tag());
        hash_bytes(hash, &field.value.as_i64().to_le_bytes());
        hash_string(hash, field.value.as_text());
    }
}

fn hash_event(hash: &mut u64, event: &EntityEvent) {
    hash_u64(hash, event.seq);
    hash_u8(hash, event.kind as u8);
    hash_entity(hash, &event.entity);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct EntityId {
    pub index: u32,
    pub generation: u16,
}

impl EntityId {
    pub fn to_u64(self) -> u64 {
        (u64::from(self.generation) << 32) | u64::from(self.index)
    }

    pub fn from_u64(value: u64) -> Self {
        Self {
            index: value as u32,
            generation: (value >> 32) as u16,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityFieldType {
    Int,
    Bool,
    Text,
}

impl EntityFieldType {
    fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Int),
            2 => Some(Self::Bool),
            3 => Some(Self::Text),
            _ => None,
        }
    }

    fn tag(self) -> u8 {
        match self {
            Self::Int => 1,
            Self::Bool => 2,
            Self::Text => 3,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Bool => "bool",
            Self::Text => "text",
        }
    }
}

/// Declarative field of a type state schema. The relay validates entity state
/// against it without interpreting the value as gameplay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityFieldSchema {
    pub name: String,
    pub field_type: EntityFieldType,
    /// Inclusive range for `Int` fields.
    pub min_value: i64,
    pub max_value: i64,
    /// Maximum UTF-8 byte length for `Text` fields.
    pub max_text: u16,
    pub required: bool,
    /// Opaque values keep their wire type but are not range/length checked by
    /// the relay; only the owning client interprets them.
    pub opaque: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityType {
    pub name: String,
    pub version: u16,
    pub flags: u8,
    /// Hash of the actual type definition (model, behaviour, sensors, ...).
    /// Peers must agree on it as well as on the name/version.
    pub content_hash: u64,
    /// Declarative state schema. Empty keeps the legacy untyped state limits;
    /// a non-empty schema makes relay validation strict.
    pub state_schema: Vec<EntityFieldSchema>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityTypeRegistry {
    types: Vec<EntityType>,
    by_name: HashMap<String, u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, ::thiserror::Error)]
pub enum EntityTypeError {
    #[error("too many entity types")]
    TooManyTypes,
    #[error("entity type name is empty or too long")]
    InvalidName,
    #[error("entity type `{0}` has an invalid state schema: {1}")]
    InvalidSchema(String, String),
    #[error("duplicate entity type `{0}`")]
    Duplicate(String),
}

impl EntityTypeRegistry {
    /// Builds a sealed registry. Symbols are assigned in sorted-name order so
    /// every peer derives the same table from the same names.
    pub fn seal(mut types: Vec<EntityType>) -> Result<Self, EntityTypeError> {
        if types.len() > MAX_ENTITY_TYPES {
            return Err(EntityTypeError::TooManyTypes);
        }
        for entity_type in &types {
            if entity_type.name.is_empty()
                || entity_type.name.len() > MAX_TYPE_NAME_LEN
                || entity_type.name.as_bytes().contains(&0)
            {
                return Err(EntityTypeError::InvalidName);
            }
            if entity_type.state_schema.len() > MAX_SCHEMA_FIELDS {
                return Err(EntityTypeError::InvalidSchema(
                    entity_type.name.clone(),
                    "too many fields".to_owned(),
                ));
            }
            let mut names = BTreeSet::new();
            for field in &entity_type.state_schema {
                if field.name.is_empty()
                    || field.name.len() > MAX_FIELD_NAME_LEN
                    || field.name.as_bytes().contains(&0)
                {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        "field name is empty or too long".to_owned(),
                    ));
                }
                if !names.insert(field.name.as_str()) {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        format!("duplicate field `{}`", field.name),
                    ));
                }
                if field.max_text == 0 || usize::from(field.max_text) > MAX_FIELD_TEXT_LEN {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        format!("field `{}` has an invalid text limit", field.name),
                    ));
                }
                if field.min_value > field.max_value {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        format!("field `{}` has an inverted range", field.name),
                    ));
                }
            }
        }
        types.sort_by(|a, b| a.name.cmp(&b.name));
        let mut by_name = HashMap::with_capacity(types.len());
        for (symbol, entity_type) in types.iter().enumerate() {
            if by_name
                .insert(entity_type.name.clone(), symbol as u16)
                .is_some()
            {
                return Err(EntityTypeError::Duplicate(entity_type.name.clone()));
            }
        }
        Ok(Self { types, by_name })
    }

    pub fn symbol(&self, name: &str) -> Option<u16> {
        self.by_name.get(name).copied()
    }

    pub fn hash(&self) -> u64 {
        let mut hash = FNV_OFFSET;
        hash_u16(&mut hash, self.types.len() as u16);
        for entity_type in &self.types {
            hash_string(&mut hash, &entity_type.name);
            hash_u16(&mut hash, entity_type.version);
            hash_u8(&mut hash, entity_type.flags);
            hash_bytes(&mut hash, &entity_type.content_hash.to_le_bytes());
            hash_u16(&mut hash, entity_type.state_schema.len() as u16);
            for field in &entity_type.state_schema {
                hash_string(&mut hash, &field.name);
                hash_u8(&mut hash, field.field_type.tag());
                hash_bytes(&mut hash, &field.min_value.to_le_bytes());
                hash_bytes(&mut hash, &field.max_value.to_le_bytes());
                hash_u16(&mut hash, field.max_text);
                let flags = u8::from(field.required) | (u8::from(field.opaque) << 1);
                hash_u8(&mut hash, flags);
            }
        }
        hash
    }

    pub fn same_content(&self, other: &Self) -> bool {
        self.types == other.types
    }

    pub fn get(&self, symbol: u16) -> Option<&EntityType> {
        self.types.get(symbol as usize)
    }

    pub fn len(&self) -> usize {
        self.types.len()
    }

    pub fn is_empty(&self) -> bool {
        self.types.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModEntity {
    pub id: EntityId,
    pub type_symbol: u16,
    pub type_version: u16,
    pub owner: u8,
    pub world: u16,
    pub x: i32,
    pub y: i32,
    pub radius: i16,
    pub revision: u32,
    pub state: Vec<GameConfigField>,
    /// Creation sequence used for idempotent retries. Not sent over the wire.
    pub client_seq: u32,
}

/// Replication visibility declared in entity state. `World` is the default and
/// keeps the historical relay behaviour. `Owner`, `Team` and `Global` are
/// cross-world so shared timers and per-player progress survive world changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    World,
    Owner,
    Team,
    Global,
}

impl ModEntity {
    pub fn visibility(&self) -> Visibility {
        for field in &self.state {
            if field.name != "visibility" {
                continue;
            }
            if let FieldValue::Text(text) = &field.value {
                return match text.as_str() {
                    "owner" => Visibility::Owner,
                    "team" => Visibility::Team,
                    "global" => Visibility::Global,
                    _ => Visibility::World,
                };
            }
        }
        Visibility::World
    }

    /// Explicit team override. `None` means "use the owner's player color".
    pub fn team(&self) -> Option<u8> {
        for field in &self.state {
            if field.name != "team" {
                continue;
            }
            if let FieldValue::Int(value) = field.value {
                if (0..=31).contains(&value) {
                    return Some(value as u8);
                }
            }
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityEventKind {
    Create = 1,
    Update = 2,
    Delete = 3,
}

/// One applied entity mutation. Delete keeps the removed record so a replay
/// can reconstruct generations and the pre-delete state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityEvent {
    pub seq: u64,
    pub kind: EntityEventKind,
    pub entity: ModEntity,
}

#[derive(Debug, Clone, PartialEq, Eq, ::thiserror::Error)]
pub enum EntityStoreError {
    #[error("unknown entity type symbol {0}")]
    UnknownType(u16),
    #[error("entity type version mismatch: expected {expected}, got {actual}")]
    TypeVersion { expected: u16, actual: u16 },
    #[error("unknown entity {0:?}")]
    UnknownEntity(EntityId),
    #[error("entity store is full")]
    Full,
    #[error("entity state has too many fields: {0}")]
    TooManyFields(usize),
    #[error("entity state contains a duplicate field `{0}`")]
    DuplicateField(String),
    #[error("entity state field `{0}` is not declared by the type schema")]
    UnknownField(String),
    #[error("entity state field `{field}` must be {expected}")]
    FieldTypeMismatch {
        field: String,
        expected: &'static str,
    },
    #[error("entity state field `{0}` is out of range")]
    FieldOutOfRange(String),
    #[error("entity state field `{0}` text is too long")]
    FieldTextTooLong(String),
    #[error("required entity state field `{0}` is missing")]
    MissingRequiredField(String),
    #[error("invalid entity visibility `{0}`")]
    InvalidVisibility(String),
    #[error("invalid entity team `{0}`")]
    InvalidTeam(i64),
}

#[derive(Debug, Clone)]
pub struct EntityStore {
    next_index: u32,
    free_indices: Vec<u32>,
    generations: HashMap<u32, u16>,
    entities: HashMap<EntityId, ModEntity>,
    client_sequences: HashMap<(u8, u32), EntityId>,
    events: Vec<EntityEvent>,
    next_event_seq: u64,
    event_hash: u64,
    retained_base: Option<Box<EntityStore>>,
    dropped_events: u64,
}

impl Default for EntityStore {
    fn default() -> Self {
        Self {
            next_index: 0,
            free_indices: Vec::new(),
            generations: HashMap::new(),
            entities: HashMap::new(),
            client_sequences: HashMap::new(),
            events: Vec::new(),
            next_event_seq: 0,
            event_hash: FNV_OFFSET,
            retained_base: None,
            dropped_events: 0,
        }
    }
}

impl EntityStore {
    pub fn len(&self) -> usize {
        self.entities.len()
    }

    pub fn create(
        &mut self,
        types: &EntityTypeRegistry,
        type_symbol: u16,
        type_version: u16,
        owner: u8,
        world: u16,
        x: i32,
        y: i32,
        radius: i16,
        state: Vec<GameConfigField>,
    ) -> Result<EntityId, EntityStoreError> {
        if self.entities.len() >= MAX_ENTITIES {
            return Err(EntityStoreError::Full);
        }
        let entity_type = types
            .get(type_symbol)
            .ok_or(EntityStoreError::UnknownType(type_symbol))?;
        if entity_type.version != type_version {
            return Err(EntityStoreError::TypeVersion {
                expected: entity_type.version,
                actual: type_version,
            });
        }
        validate_state(types, type_symbol, &state)?;
        validate_visibility(&state)?;

        let index = self.free_indices.pop().unwrap_or_else(|| {
            let index = self.next_index;
            self.next_index = self
                .next_index
                .checked_add(1)
                .expect("entity index space exhausted");
            index
        });
        let generation = self.generations.entry(index).or_insert(1);
        let id = EntityId {
            index,
            generation: *generation,
        };
        self.entities.insert(
            id,
            ModEntity {
                id,
                type_symbol,
                type_version,
                owner,
                world,
                x,
                y,
                radius,
                revision: 1,
                state,
                client_seq: 0,
            },
        );
        let entity = self
            .entities
            .get(&id)
            .expect("entity was just inserted")
            .clone();
        self.append_event(EntityEventKind::Create, entity);
        Ok(id)
    }

    /// Idempotent create used by the network path. A retry with the same
    /// (owner, client_seq) returns the existing live entity instead of
    /// creating a duplicate checkpoint or progress record.
    #[allow(clippy::too_many_arguments)]
    pub fn create_sequenced(
        &mut self,
        types: &EntityTypeRegistry,
        client_seq: u32,
        type_symbol: u16,
        type_version: u16,
        owner: u8,
        world: u16,
        x: i32,
        y: i32,
        radius: i16,
        state: Vec<GameConfigField>,
    ) -> Result<EntityId, EntityStoreError> {
        if client_seq != 0 {
            if let Some(existing) = self.client_sequences.get(&(owner, client_seq)).copied() {
                if self.entities.contains_key(&existing) {
                    return Ok(existing);
                }
            }
        }
        let id = self.create(
            types,
            type_symbol,
            type_version,
            owner,
            world,
            x,
            y,
            radius,
            state,
        )?;
        if client_seq != 0 {
            if let Some(entity) = self.entities.get_mut(&id) {
                entity.client_seq = client_seq;
            }
            self.client_sequences.insert((owner, client_seq), id);
        }
        Ok(id)
    }

    pub fn update(
        &mut self,
        types: &EntityTypeRegistry,
        id: EntityId,
        revision: u32,
        x: i32,
        y: i32,
        radius: i16,
        state: Vec<GameConfigField>,
    ) -> Result<u32, EntityStoreError> {
        let stored = self
            .entities
            .get(&id)
            .ok_or(EntityStoreError::UnknownEntity(id))?;
        if revision != stored.revision {
            return Err(EntityStoreError::UnknownEntity(id));
        }
        validate_state(types, stored.type_symbol, &state)?;
        validate_visibility(&state)?;
        let entity = self
            .entities
            .get_mut(&id)
            .expect("entity was checked above");
        entity.x = x;
        entity.y = y;
        entity.radius = radius;
        entity.state = state;
        entity.revision = entity.revision.saturating_add(1);
        let (revision, snapshot) = (entity.revision, entity.clone());
        self.append_event(EntityEventKind::Update, snapshot);
        Ok(revision)
    }

    pub fn delete(&mut self, id: EntityId) -> Option<ModEntity> {
        let entity = self.entities.remove(&id)?;
        if entity.client_seq != 0 {
            self.client_sequences
                .remove(&(entity.owner, entity.client_seq));
        }
        let generation = self.generations.entry(id.index).or_insert(1);
        *generation = generation.saturating_add(1);
        self.free_indices.push(id.index);
        self.append_event(EntityEventKind::Delete, entity.clone());
        Some(entity)
    }

    pub fn get(&self, id: EntityId) -> Option<&ModEntity> {
        self.entities.get(&id)
    }

    /// Clones every entity owned by `owner`. Cleanup uses this to keep the
    /// visibility metadata after the records are removed.
    pub fn owned_by(&self, owner: u8) -> Vec<ModEntity> {
        self.entities
            .values()
            .filter(|entity| entity.owner == owner)
            .cloned()
            .collect()
    }

    /// Removes entities owned by a leaving player. World-owned entities stay.
    pub fn remove_owned_by(&mut self, owner: u8) -> Vec<EntityId> {
        self.remove_owned_by_where(owner, |_| true)
    }

    /// Removes entities owned by a leaving player that match `remove`.
    /// A policy-aware caller keeps host/shared entities while cleaning up
    /// self-owned state.
    pub fn remove_owned_by_where<F>(&mut self, owner: u8, remove: F) -> Vec<EntityId>
    where
        F: Fn(&ModEntity) -> bool,
    {
        let ids = self
            .entities
            .values()
            .filter(|entity| entity.owner == owner && remove(entity))
            .map(|entity| entity.id)
            .collect::<Vec<_>>();
        for id in &ids {
            self.delete(*id);
        }
        ids
    }

    pub fn snapshot(&self, world: u16) -> Vec<&ModEntity> {
        let mut result = self
            .entities
            .values()
            .filter(|entity| entity.world == world)
            .collect::<Vec<_>>();
        result.sort_by_key(|entity| entity.id);
        result
    }

    pub fn all(&self) -> Vec<&ModEntity> {
        let mut result = self.entities.values().collect::<Vec<_>>();
        result.sort_by_key(|entity| entity.id);
        result
    }

    pub fn indices(&self) -> BTreeSet<u32> {
        self.entities.keys().map(|id| id.index).collect()
    }

    pub fn event_log(&self) -> &[EntityEvent] {
        &self.events
    }

    pub fn retained_event_count(&self) -> usize {
        self.events.len()
    }

    pub fn dropped_event_count(&self) -> u64 {
        self.dropped_events
    }

    pub fn event_hash(&self) -> u64 {
        self.event_hash
    }

    pub fn next_event_seq(&self) -> u64 {
        self.next_event_seq
    }

    /// Hash a whole event stream without mutating a store. Useful for replay
    /// validation and diagnostics.
    pub fn hash_events(events: &[EntityEvent]) -> u64 {
        let mut hash = FNV_OFFSET;
        for event in events {
            hash_event(&mut hash, event);
        }
        hash
    }

    /// Rebuilds a store from a complete event log. Generations include deleted
    /// records so subsequent id allocation matches the original.
    pub fn replay(events: &[EntityEvent]) -> Self {
        let mut store = Self::default();
        for event in events {
            store.apply_event(event);
            store.next_index = store
                .next_index
                .max(event.entity.id.index.saturating_add(1));
        }
        store.rebuild_indices();
        store.events = events.to_vec();
        store.next_event_seq = events.last().map(|event| event.seq).unwrap_or(0);
        store.event_hash = Self::hash_events(events);
        store
    }

    /// Rebuilds the live store from the compact base plus the retained event
    /// window. The rolling hash still covers the dropped prefix.
    pub fn replay_retained(&self) -> Self {
        let mut store = self
            .retained_base
            .as_ref()
            .map(|base| (**base).clone())
            .unwrap_or_default();
        for event in &self.events {
            store.apply_event(event);
            store.next_index = store
                .next_index
                .max(event.entity.id.index.saturating_add(1));
            hash_event(&mut store.event_hash, event);
            store.next_event_seq = event.seq;
        }
        store.rebuild_indices();
        store.events = self.events.clone();
        store.dropped_events = self.dropped_events;
        store.retained_base = None;
        store
    }

    fn apply_event(&mut self, event: &EntityEvent) {
        match event.kind {
            EntityEventKind::Create | EntityEventKind::Update => {
                self.entities.insert(event.entity.id, event.entity.clone());
            }
            EntityEventKind::Delete => {
                self.entities.remove(&event.entity.id);
            }
        }
        let generation = self.generations.entry(event.entity.id.index).or_insert(1);
        *generation = (*generation).max(event.entity.id.generation);
    }

    fn append_event(&mut self, kind: EntityEventKind, entity: ModEntity) {
        self.next_event_seq = self.next_event_seq.saturating_add(1);
        let event = EntityEvent {
            seq: self.next_event_seq,
            kind,
            entity,
        };
        hash_event(&mut self.event_hash, &event);
        self.events.push(event);
        if self.events.len() > MAX_RETAINED_EVENTS {
            self.compact_events();
        }
    }

    /// Folds the oldest events into the compact base and keeps a recent window.
    /// Compaction runs in batches so replay index rebuilding stays amortized.
    fn compact_events(&mut self) {
        let retain = COMPACT_RETAIN_EVENTS.min(MAX_RETAINED_EVENTS);
        let drop_count = self.events.len().saturating_sub(retain);
        if drop_count == 0 {
            return;
        }
        let mut base = self.retained_base.take().unwrap_or_default();
        base.events.clear();
        base.retained_base = None;
        for event in &self.events[..drop_count] {
            base.apply_event(event);
            base.next_index = base.next_index.max(event.entity.id.index.saturating_add(1));
            hash_event(&mut base.event_hash, event);
            base.next_event_seq = event.seq;
        }
        base.rebuild_indices();
        self.dropped_events = self.dropped_events.saturating_add(drop_count as u64);
        self.retained_base = Some(base);
        self.events.drain(..drop_count);
    }

    fn rebuild_indices(&mut self) {
        self.free_indices = (0..self.next_index)
            .filter(|index| !self.entities.keys().any(|id| id.index == *index))
            .collect();
        self.free_indices.sort_unstable();
        self.client_sequences.clear();
        for entity in self.entities.values() {
            if entity.client_seq != 0 {
                self.client_sequences
                    .insert((entity.owner, entity.client_seq), entity.id);
            }
        }
    }
}

fn validate_visibility(state: &[GameConfigField]) -> Result<(), EntityStoreError> {
    for field in state {
        match field.name.as_str() {
            "visibility" => match &field.value {
                FieldValue::Text(text)
                    if text == "world" || text == "owner" || text == "team" || text == "global" => {
                }
                FieldValue::Text(text) => {
                    return Err(EntityStoreError::InvalidVisibility(text.clone()));
                }
                _ => {
                    return Err(EntityStoreError::InvalidVisibility("<non-text>".to_owned()));
                }
            },
            "team" => match &field.value {
                FieldValue::Int(value) if (0..=31).contains(value) => {}
                FieldValue::Int(value) => return Err(EntityStoreError::InvalidTeam(*value)),
                _ => return Err(EntityStoreError::InvalidTeam(-1)),
            },
            _ => {}
        }
    }
    Ok(())
}

fn validate_state(
    types: &EntityTypeRegistry,
    type_symbol: u16,
    state: &[GameConfigField],
) -> Result<(), EntityStoreError> {
    if state.len() > MAX_STATE_FIELDS {
        return Err(EntityStoreError::TooManyFields(state.len()));
    }
    let mut names = BTreeSet::new();
    for field in state {
        if field.name.is_empty()
            || field.name.len() > MAX_FIELD_NAME_LEN
            || field.name.as_bytes().contains(&0)
        {
            return Err(EntityStoreError::DuplicateField(field.name.clone()));
        }
        if !names.insert(field.name.as_str()) {
            return Err(EntityStoreError::DuplicateField(field.name.clone()));
        }
    }
    let entity_type = types
        .get(type_symbol)
        .ok_or(EntityStoreError::UnknownType(type_symbol))?;
    if entity_type.state_schema.is_empty() {
        return Ok(());
    }
    for field in state {
        let schema = entity_type
            .state_schema
            .iter()
            .find(|schema| schema.name == field.name)
            .ok_or_else(|| EntityStoreError::UnknownField(field.name.clone()))?;
        let matches_type = matches!(
            (&field.value, schema.field_type),
            (FieldValue::Int(_), EntityFieldType::Int)
                | (FieldValue::Bool(_), EntityFieldType::Bool)
                | (FieldValue::Text(_), EntityFieldType::Text)
        );
        if !matches_type {
            return Err(EntityStoreError::FieldTypeMismatch {
                field: field.name.clone(),
                expected: schema.field_type.name(),
            });
        }
        if schema.opaque {
            continue;
        }
        match &field.value {
            FieldValue::Int(value) if *value < schema.min_value || *value > schema.max_value => {
                return Err(EntityStoreError::FieldOutOfRange(field.name.clone()));
            }
            FieldValue::Text(value) if value.len() > usize::from(schema.max_text) => {
                return Err(EntityStoreError::FieldTextTooLong(field.name.clone()));
            }
            _ => {}
        }
    }
    for schema in &entity_type.state_schema {
        if schema.required && !names.contains(schema.name.as_str()) {
            return Err(EntityStoreError::MissingRequiredField(schema.name.clone()));
        }
    }
    Ok(())
}

pub mod codec {
    use super::*;

    pub const CAPABILITY: &[u8] = b"VANGERS-ENTITIES/3";

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct EntityCreateRequest {
        pub client_seq: u32,
        pub type_symbol: u16,
        pub type_version: u16,
        pub world: u16,
        pub x: i32,
        pub y: i32,
        pub radius: i16,
        pub state: Vec<GameConfigField>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct EntityUpdateRequest {
        pub id: EntityId,
        pub revision: u32,
        pub x: i32,
        pub y: i32,
        pub radius: i16,
        pub state: Vec<GameConfigField>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct EntityDeleteRequest {
        pub id: EntityId,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct EntityTypeAck {
        pub status: u8,
        pub count: u16,
        pub hash: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, ::thiserror::Error)]
    pub enum CodecError {
        #[error("payload is truncated")]
        Truncated,
        #[error("value is out of range")]
        OutOfRange,
        #[error("trailing bytes")]
        TrailingBytes,
        #[error("unknown field type tag {0}")]
        UnknownFieldType(u8),
        #[error("too many fields: {0}")]
        TooManyFields(usize),
        #[error("invalid entity type registry: {0}")]
        InvalidTypes(String),
    }

    pub fn serialize_types(registry: &EntityTypeRegistry) -> Vec<u8> {
        let mut out = Vec::new();
        put_u16(&mut out, registry.types.len() as u16);
        for entity_type in &registry.types {
            put_string(&mut out, &entity_type.name);
            put_u16(&mut out, entity_type.version);
            out.push(entity_type.flags);
            put_u64(&mut out, entity_type.content_hash);
            put_schema(&mut out, &entity_type.state_schema);
        }
        out
    }

    pub fn parse_types(data: &[u8]) -> Result<EntityTypeRegistry, CodecError> {
        let mut cursor = Cursor::new(data);
        let count = cursor.u16()? as usize;
        if count > MAX_ENTITY_TYPES {
            return Err(CodecError::TooManyFields(count));
        }
        let mut types = Vec::with_capacity(count);
        for _ in 0..count {
            let name = cursor.string(MAX_TYPE_NAME_LEN)?;
            let version = cursor.u16()?;
            let flags = cursor.u8()?;
            let content_hash = cursor.u64()?;
            let state_schema = cursor.schema()?;
            types.push(EntityType {
                name,
                version,
                flags,
                content_hash,
                state_schema,
            });
        }
        cursor.finish()?;
        EntityTypeRegistry::seal(types).map_err(|error| CodecError::InvalidTypes(error.to_string()))
    }

    pub fn serialize_type_ack(ack: EntityTypeAck) -> Vec<u8> {
        let mut out = Vec::with_capacity(11);
        out.push(ack.status);
        put_u16(&mut out, ack.count);
        put_u64(&mut out, ack.hash);
        out
    }

    pub fn parse_type_ack(data: &[u8]) -> Result<EntityTypeAck, CodecError> {
        let mut cursor = Cursor::new(data);
        let status = cursor.u8()?;
        let count = cursor.u16()?;
        let hash = cursor.u64()?;
        cursor.finish()?;
        Ok(EntityTypeAck {
            status,
            count,
            hash,
        })
    }

    pub fn serialize_create(request: &EntityCreateRequest) -> Vec<u8> {
        let mut out = Vec::new();
        put_u32(&mut out, request.client_seq);
        put_u16(&mut out, request.type_symbol);
        put_u16(&mut out, request.type_version);
        put_u16(&mut out, request.world);
        put_i32(&mut out, request.x);
        put_i32(&mut out, request.y);
        put_i16(&mut out, request.radius);
        put_fields(&mut out, &request.state);
        out
    }

    pub fn parse_create(data: &[u8]) -> Result<EntityCreateRequest, CodecError> {
        let mut cursor = Cursor::new(data);
        let client_seq = cursor.u32()?;
        let type_symbol = cursor.u16()?;
        let type_version = cursor.u16()?;
        let world = cursor.u16()?;
        let x = cursor.i32()?;
        let y = cursor.i32()?;
        let radius = cursor.i16()?;
        let state = cursor.fields()?;
        cursor.finish()?;
        Ok(EntityCreateRequest {
            client_seq,
            type_symbol,
            type_version,
            world,
            x,
            y,
            radius,
            state,
        })
    }

    pub fn serialize_update(request: &EntityUpdateRequest) -> Vec<u8> {
        let mut out = Vec::new();
        put_u64(&mut out, request.id.to_u64());
        put_u32(&mut out, request.revision);
        put_i32(&mut out, request.x);
        put_i32(&mut out, request.y);
        put_i16(&mut out, request.radius);
        put_fields(&mut out, &request.state);
        out
    }

    pub fn parse_update(data: &[u8]) -> Result<EntityUpdateRequest, CodecError> {
        let mut cursor = Cursor::new(data);
        let id = EntityId::from_u64(cursor.u64()?);
        let revision = cursor.u32()?;
        let x = cursor.i32()?;
        let y = cursor.i32()?;
        let radius = cursor.i16()?;
        let state = cursor.fields()?;
        cursor.finish()?;
        Ok(EntityUpdateRequest {
            id,
            revision,
            x,
            y,
            radius,
            state,
        })
    }

    pub fn serialize_delete(request: EntityDeleteRequest) -> Vec<u8> {
        request.id.to_u64().to_le_bytes().to_vec()
    }

    pub fn parse_delete(data: &[u8]) -> Result<EntityDeleteRequest, CodecError> {
        let mut cursor = Cursor::new(data);
        let id = EntityId::from_u64(cursor.u64()?);
        cursor.finish()?;
        Ok(EntityDeleteRequest { id })
    }

    pub fn serialize_entity(entity: &ModEntity) -> Vec<u8> {
        let mut out = Vec::new();
        put_u64(&mut out, entity.id.to_u64());
        put_u16(&mut out, entity.type_symbol);
        put_u16(&mut out, entity.type_version);
        out.push(entity.owner);
        put_u16(&mut out, entity.world);
        put_i32(&mut out, entity.x);
        put_i32(&mut out, entity.y);
        put_i16(&mut out, entity.radius);
        put_u32(&mut out, entity.revision);
        put_fields(&mut out, &entity.state);
        out
    }

    pub fn parse_entity(data: &[u8]) -> Result<ModEntity, CodecError> {
        let mut cursor = Cursor::new(data);
        let id = EntityId::from_u64(cursor.u64()?);
        let type_symbol = cursor.u16()?;
        let type_version = cursor.u16()?;
        let owner = cursor.u8()?;
        let world = cursor.u16()?;
        let x = cursor.i32()?;
        let y = cursor.i32()?;
        let radius = cursor.i16()?;
        let revision = cursor.u32()?;
        let state = cursor.fields()?;
        cursor.finish()?;
        Ok(ModEntity {
            id,
            type_symbol,
            type_version,
            owner,
            world,
            x,
            y,
            radius,
            revision,
            state,
            client_seq: 0,
        })
    }

    fn put_fields(out: &mut Vec<u8>, fields: &[GameConfigField]) {
        put_u16(out, fields.len() as u16);
        for field in fields {
            put_string(out, &field.name);
            out.push(field.value.type_tag());
            put_u64(out, field.value.as_i64() as u64);
            put_string(out, field.value.as_text());
        }
    }

    fn put_schema(out: &mut Vec<u8>, schema: &[EntityFieldSchema]) {
        put_u16(out, schema.len() as u16);
        for field in schema {
            put_string(out, &field.name);
            out.push(field.field_type.tag());
            out.extend_from_slice(&field.min_value.to_le_bytes());
            out.extend_from_slice(&field.max_value.to_le_bytes());
            put_u16(out, field.max_text);
            let flags = u8::from(field.required) | (u8::from(field.opaque) << 1);
            out.push(flags);
        }
    }

    fn put_string(out: &mut Vec<u8>, value: &str) {
        put_u16(out, value.len() as u16);
        out.extend_from_slice(value.as_bytes());
    }

    fn put_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_u64(out: &mut Vec<u8>, value: u64) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_i16(out: &mut Vec<u8>, value: i16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_i32(out: &mut Vec<u8>, value: i32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    struct Cursor<'a> {
        data: &'a [u8],
        offset: usize,
    }

    impl<'a> Cursor<'a> {
        fn new(data: &'a [u8]) -> Self {
            Self { data, offset: 0 }
        }

        fn finish(&self) -> Result<(), CodecError> {
            if self.offset == self.data.len() {
                Ok(())
            } else {
                Err(CodecError::TrailingBytes)
            }
        }

        fn bytes(&mut self, len: usize) -> Result<&'a [u8], CodecError> {
            let end = self.offset.checked_add(len).ok_or(CodecError::OutOfRange)?;
            if end > self.data.len() {
                return Err(CodecError::Truncated);
            }
            let result = &self.data[self.offset..end];
            self.offset = end;
            Ok(result)
        }

        fn u8(&mut self) -> Result<u8, CodecError> {
            Ok(self.bytes(1)?[0])
        }

        fn u16(&mut self) -> Result<u16, CodecError> {
            let bytes = self.bytes(2)?;
            Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
        }

        fn u32(&mut self) -> Result<u32, CodecError> {
            let bytes = self.bytes(4)?;
            Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        }

        fn u64(&mut self) -> Result<u64, CodecError> {
            let bytes = self.bytes(8)?;
            Ok(u64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]))
        }

        fn i16(&mut self) -> Result<i16, CodecError> {
            Ok(self.u16()? as i16)
        }

        fn i32(&mut self) -> Result<i32, CodecError> {
            Ok(self.u32()? as i32)
        }

        fn string(&mut self, max: usize) -> Result<String, CodecError> {
            let len = self.u16()? as usize;
            if len > max {
                return Err(CodecError::OutOfRange);
            }
            let bytes = self.bytes(len)?;
            std::str::from_utf8(bytes)
                .map(ToOwned::to_owned)
                .map_err(|_| CodecError::OutOfRange)
        }

        fn fields(&mut self) -> Result<Vec<GameConfigField>, CodecError> {
            let count = self.u16()? as usize;
            if count > MAX_STATE_FIELDS {
                return Err(CodecError::TooManyFields(count));
            }
            let mut fields = Vec::with_capacity(count);
            for _ in 0..count {
                let name = self.string(MAX_FIELD_NAME_LEN)?;
                let tag = self.u8()?;
                let int_value = self.u64()? as i64;
                let text = self.string(MAX_FIELD_TEXT_LEN)?;
                let value = match tag {
                    1 => FieldValue::Int(int_value),
                    2 => FieldValue::Bool(int_value != 0),
                    3 => FieldValue::Text(text),
                    other => return Err(CodecError::UnknownFieldType(other)),
                };
                fields.push(GameConfigField { name, value });
            }
            Ok(fields)
        }

        fn schema(&mut self) -> Result<Vec<EntityFieldSchema>, CodecError> {
            let count = self.u16()? as usize;
            if count > MAX_SCHEMA_FIELDS {
                return Err(CodecError::TooManyFields(count));
            }
            let mut schema = Vec::with_capacity(count);
            for _ in 0..count {
                let name = self.string(MAX_FIELD_NAME_LEN)?;
                let tag = self.u8()?;
                let field_type =
                    EntityFieldType::from_tag(tag).ok_or(CodecError::UnknownFieldType(tag))?;
                let min_value = self.u64()? as i64;
                let max_value = self.u64()? as i64;
                let max_text = self.u16()?;
                let flags = self.u8()?;
                schema.push(EntityFieldSchema {
                    name,
                    field_type,
                    min_value,
                    max_value,
                    max_text,
                    required: flags & 0x01 != 0,
                    opaque: flags & 0x02 != 0,
                });
            }
            Ok(schema)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_config::{FieldValue, GameConfigField};

    fn types() -> EntityTypeRegistry {
        EntityTypeRegistry::seal(vec![
            EntityType {
                name: "example:snake_checkpoint".to_owned(),
                version: 1,
                flags: 0,
                content_hash: 0x1111,
                state_schema: vec![
                    EntityFieldSchema {
                        name: "index".to_owned(),
                        field_type: EntityFieldType::Int,
                        min_value: 0,
                        max_value: 100,
                        max_text: 256,
                        required: true,
                        opaque: false,
                    },
                    EntityFieldSchema {
                        name: "label".to_owned(),
                        field_type: EntityFieldType::Text,
                        min_value: 0,
                        max_value: 0,
                        max_text: 8,
                        required: false,
                        opaque: false,
                    },
                    EntityFieldSchema {
                        name: "active".to_owned(),
                        field_type: EntityFieldType::Bool,
                        min_value: 0,
                        max_value: 1,
                        max_text: 256,
                        required: false,
                        opaque: false,
                    },
                ],
            },
            EntityType {
                name: "example:beacon".to_owned(),
                version: 1,
                flags: 0,
                content_hash: 0x2222,
                state_schema: Vec::new(),
            },
        ])
        .unwrap()
    }

    fn state(value: i64) -> Vec<GameConfigField> {
        vec![GameConfigField {
            name: "index".to_owned(),
            value: FieldValue::Int(value),
        }]
    }

    #[test]
    fn symbols_are_sorted_and_deterministic() {
        let registry = types();
        assert_eq!(registry.symbol("example:beacon"), Some(0));
        assert_eq!(registry.symbol("example:snake_checkpoint"), Some(1));
    }

    #[test]
    fn create_update_delete_and_generation_reuse() {
        let registry = types();
        let mut store = EntityStore::default();
        let id = store
            .create(&registry, 0, 1, 3, 1, 10, 20, 4, state(7))
            .unwrap();
        assert_eq!(id.generation, 1);
        assert_eq!(store.snapshot(1).len(), 1);

        let revision = store.update(&registry, id, 1, 11, 21, 4, state(8)).unwrap();
        assert_eq!(revision, 2);
        assert_eq!(store.get(id).unwrap().x, 11);

        store.delete(id);
        assert!(store.get(id).is_none());
        let reused = store
            .create(&registry, 0, 1, 3, 1, 0, 0, 4, state(9))
            .unwrap();
        assert_eq!(reused.index, id.index);
        assert_eq!(reused.generation, 2);
        assert!(store.get(id).is_none());
        assert!(store.get(reused).is_some());
    }

    #[test]
    fn repeated_client_sequence_reuses_the_live_entity() {
        let registry = types();
        let mut store = EntityStore::default();
        let first = store
            .create_sequenced(&registry, 7, 1, 1, 3, 1, 10, 20, 4, state(1))
            .unwrap();
        let retry = store
            .create_sequenced(&registry, 7, 1, 1, 3, 1, 999, 999, 4, state(2))
            .unwrap();
        assert_eq!(first, retry);
        assert_eq!(store.snapshot(1).len(), 1);
        assert_eq!(store.get(first).unwrap().x, 10);

        let different = store
            .create_sequenced(&registry, 8, 1, 1, 3, 1, 30, 40, 4, state(3))
            .unwrap();
        assert_ne!(first, different);
        assert_eq!(store.snapshot(1).len(), 2);
    }

    #[test]
    fn type_content_hash_changes_the_registry_hash() {
        let registry = types();
        let mut changed = registry.clone();
        changed.types[0].content_hash ^= 1;
        assert!(!changed.same_content(&registry));
        assert_ne!(changed.hash(), registry.hash());
    }

    #[test]
    fn state_schema_changes_registry_content_and_hash() {
        let registry = types();
        let mut changed = registry.clone();
        changed.types[1].state_schema[0].max_value = 101;
        assert!(!changed.same_content(&registry));
        assert_ne!(changed.hash(), registry.hash());
    }

    #[test]
    fn schema_validation_rejects_bad_state_without_mutating_the_store() {
        let registry = types();
        let mut store = EntityStore::default();

        let missing = Vec::new();
        assert_eq!(
            store.create(&registry, 1, 1, 1, 1, 0, 0, 1, missing),
            Err(EntityStoreError::MissingRequiredField("index".to_owned()))
        );

        let wrong_type = vec![GameConfigField {
            name: "index".to_owned(),
            value: FieldValue::Text("one".to_owned()),
        }];
        assert!(matches!(
            store.create(&registry, 1, 1, 1, 1, 0, 0, 1, wrong_type),
            Err(EntityStoreError::FieldTypeMismatch { .. })
        ));

        assert!(matches!(
            store.create(&registry, 1, 1, 1, 1, 0, 0, 1, state(101)),
            Err(EntityStoreError::FieldOutOfRange(_))
        ));

        let mut long_text = state(1);
        long_text.push(GameConfigField {
            name: "label".to_owned(),
            value: FieldValue::Text("123456789".to_owned()),
        });
        assert!(matches!(
            store.create(&registry, 1, 1, 1, 1, 0, 0, 1, long_text),
            Err(EntityStoreError::FieldTextTooLong(_))
        ));

        let mut unknown = state(1);
        unknown.push(GameConfigField {
            name: "other".to_owned(),
            value: FieldValue::Int(1),
        });
        assert!(matches!(
            store.create(&registry, 1, 1, 1, 1, 0, 0, 1, unknown),
            Err(EntityStoreError::UnknownField(_))
        ));

        let mut valid = state(1);
        valid.push(GameConfigField {
            name: "label".to_owned(),
            value: FieldValue::Text("ok".to_owned()),
        });
        valid.push(GameConfigField {
            name: "active".to_owned(),
            value: FieldValue::Bool(true),
        });
        let id = store
            .create(&registry, 1, 1, 1, 1, 10, 20, 1, valid)
            .unwrap();
        assert!(matches!(
            store.update(&registry, id, 1, 10, 20, 1, state(101)),
            Err(EntityStoreError::FieldOutOfRange(_))
        ));
        assert_eq!(store.get(id).unwrap().state[0].value, FieldValue::Int(1));
        assert_eq!(store.get(id).unwrap().revision, 1);
    }

    #[test]
    fn seal_rejects_invalid_state_schemas() {
        let entity = |schema| EntityType {
            name: "example:bad".to_owned(),
            version: 1,
            flags: 0,
            content_hash: 0,
            state_schema: schema,
        };
        let field = |name: &str, min_value, max_value, max_text| EntityFieldSchema {
            name: name.to_owned(),
            field_type: EntityFieldType::Int,
            min_value,
            max_value,
            max_text,
            required: false,
            opaque: false,
        };

        assert!(matches!(
            EntityTypeRegistry::seal(vec![entity(vec![
                field("same", 0, 1, 256),
                field("same", 0, 1, 256),
            ])]),
            Err(EntityTypeError::InvalidSchema(_, _))
        ));
        assert!(matches!(
            EntityTypeRegistry::seal(vec![entity(vec![field("inverted", 2, 1, 256)])]),
            Err(EntityTypeError::InvalidSchema(_, _))
        ));
        assert!(matches!(
            EntityTypeRegistry::seal(vec![entity(vec![field("empty_text", 0, 1, 0)])]),
            Err(EntityTypeError::InvalidSchema(_, _))
        ));
    }

    #[test]
    fn rejects_unknown_type_version_and_duplicate_fields() {
        let registry = types();
        let mut store = EntityStore::default();
        assert_eq!(
            store.create(&registry, 99, 1, 1, 1, 0, 0, 1, state(1)),
            Err(EntityStoreError::UnknownType(99))
        );
        assert_eq!(
            store.create(&registry, 0, 2, 1, 1, 0, 0, 1, state(1)),
            Err(EntityStoreError::TypeVersion {
                expected: 1,
                actual: 2
            })
        );
        let duplicate = vec![
            GameConfigField {
                name: "same".to_owned(),
                value: FieldValue::Int(1),
            },
            GameConfigField {
                name: "same".to_owned(),
                value: FieldValue::Int(2),
            },
        ];
        assert!(matches!(
            store.create(&registry, 0, 1, 1, 1, 0, 0, 1, duplicate),
            Err(EntityStoreError::DuplicateField(_))
        ));
    }

    #[test]
    fn cross_language_fixture_hash_is_stable() {
        let registry = EntityTypeRegistry::seal(vec![
            EntityType {
                name: "example:beacon".to_owned(),
                version: 1,
                flags: 1,
                content_hash: 0x1111_2222_3333_4444,
                state_schema: Vec::new(),
            },
            EntityType {
                name: "example:snake_checkpoint".to_owned(),
                version: 2,
                flags: 0,
                content_hash: 0x0123_4567_89ab_cdef,
                state_schema: vec![
                    EntityFieldSchema {
                        name: "mode".to_owned(),
                        field_type: EntityFieldType::Text,
                        min_value: 0,
                        max_value: 0,
                        max_text: 96,
                        required: true,
                        opaque: true,
                    },
                    EntityFieldSchema {
                        name: "checkpoint_index".to_owned(),
                        field_type: EntityFieldType::Int,
                        min_value: 0,
                        max_value: 63,
                        max_text: 256,
                        required: false,
                        opaque: false,
                    },
                ],
            },
        ])
        .unwrap();
        // Must match `network_entity_test.cpp`; the same fixture guards the
        // aggregate handshake hash and wire bytes across the C++ and Rust
        // implementations.
        assert_eq!(registry.hash(), 0x8098_8d32_ff49_10f9);
        assert_eq!(
            codec::serialize_types(&registry),
            from_hex(
                "02000e006578616d706c653a626561636f6e0100014444333322221111000018006578616d706c653a736e616b655f636865636b706f696e74020000efcdab8967452301020004006d6f646503000000000000000000000000000000006000031000636865636b706f696e745f696e6465780100000000000000003f00000000000000000100"
            )
        );
    }

    fn from_hex(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| {
                u8::from_str_radix(std::str::from_utf8(pair).expect("ascii"), 16)
                    .expect("valid hex")
            })
            .collect()
    }

    #[test]
    fn codec_roundtrips_type_registry_and_entity_record() {
        let registry = types();
        let parsed_registry = codec::parse_types(&codec::serialize_types(&registry)).unwrap();
        assert!(parsed_registry.same_content(&registry));
        assert_eq!(parsed_registry.hash(), registry.hash());

        let mut store = EntityStore::default();
        let id = store
            .create(&registry, 0, 1, 3, 1, 10, 20, 4, state(7))
            .unwrap();
        let entity = store.get(id).unwrap();
        let parsed_entity = codec::parse_entity(&codec::serialize_entity(entity)).unwrap();
        assert_eq!(&parsed_entity, entity);

        let ack = codec::EntityTypeAck {
            status: 1,
            count: 2,
            hash: registry.hash(),
        };
        assert_eq!(
            codec::parse_type_ack(&codec::serialize_type_ack(ack)).unwrap(),
            ack
        );
    }

    #[test]
    fn snapshot_filters_world_and_owner_cleanup_keeps_world_entities() {
        let registry = types();
        let mut store = EntityStore::default();
        let player = store
            .create(&registry, 0, 1, 3, 1, 0, 0, 1, state(1))
            .unwrap();
        let world = store
            .create(&registry, 1, 1, 0, 1, 0, 0, 1, state(2))
            .unwrap();
        let other_world = store
            .create(&registry, 1, 1, 0, 2, 0, 0, 1, state(3))
            .unwrap();

        assert_eq!(store.snapshot(1).len(), 2);
        assert_eq!(store.snapshot(2).len(), 1);
        let removed = store.remove_owned_by(3);
        assert_eq!(removed, vec![player]);
        assert!(store.get(world).is_some());
        assert!(store.get(other_world).is_some());
    }

    #[test]
    fn event_log_replays_to_the_same_state_and_hash() {
        let registry = types();
        let mut store = EntityStore::default();
        let first = store
            .create(&registry, 1, 1, 1, 3, 10, 20, 4, state(1))
            .unwrap();
        store
            .update(&registry, first, 1, 11, 21, 4, state(2))
            .unwrap();
        let second = store
            .create(&registry, 0, 1, 2, 3, 30, 40, 4, state(3))
            .unwrap();
        store.delete(first).unwrap();

        let events = store.event_log().to_vec();
        assert_eq!(events.len(), 4);
        let replayed = EntityStore::replay(&events);
        assert_eq!(replayed.event_hash(), store.event_hash());
        assert_eq!(replayed.len(), store.len());
        assert_eq!(replayed.get(second), store.get(second));
        assert!(replayed.get(first).is_none());
        assert_eq!(replayed.event_log(), store.event_log());
    }

    #[test]
    fn event_log_hash_detects_divergence() {
        let registry = types();
        let mut store = EntityStore::default();
        store
            .create(&registry, 1, 1, 1, 3, 10, 20, 4, state(1))
            .unwrap();
        let mut events = store.event_log().to_vec();
        events[0].entity.x += 1;
        assert_ne!(EntityStore::hash_events(&events), store.event_hash());
    }

    #[test]
    fn bounded_event_log_replays_from_the_retained_window() {
        let registry = types();
        let mut store = EntityStore::default();
        let id = store
            .create(&registry, 1, 1, 1, 3, 10, 20, 4, state(0))
            .unwrap();
        let mut revision = 1;
        for i in 0..(MAX_RETAINED_EVENTS + 32) {
            revision = store
                .update(
                    &registry,
                    id,
                    revision,
                    i as i32,
                    20,
                    4,
                    state((i % 100) as i64),
                )
                .unwrap();
        }

        assert!(store.retained_event_count() <= MAX_RETAINED_EVENTS);
        assert!(store.dropped_event_count() > 0);
        assert_eq!(
            store.retained_event_count() as u64 + store.dropped_event_count(),
            (MAX_RETAINED_EVENTS + 33) as u64
        );

        let replayed = store.replay_retained();
        assert_eq!(replayed.event_hash(), store.event_hash());
        assert_eq!(replayed.len(), store.len());
        assert_eq!(replayed.get(id), store.get(id));
        assert_eq!(replayed.event_log(), store.event_log());
        assert_eq!(replayed.dropped_event_count(), store.dropped_event_count());
        assert_eq!(
            replayed.next_event_seq(),
            store.next_event_seq(),
            "retained replay keeps the event sequence"
        );
    }

    #[test]
    fn bounded_event_log_preserves_id_generation_after_delete() {
        let registry = types();
        let mut store = EntityStore::default();
        let mut id = store
            .create(&registry, 1, 1, 1, 3, 10, 20, 4, state(0))
            .unwrap();
        for i in 0..(MAX_RETAINED_EVENTS / 2 + 8) {
            store.delete(id).unwrap();
            id = store
                .create(&registry, 1, 1, 1, 3, i as i32, 20, 4, state(0))
                .unwrap();
        }
        assert!(store.dropped_event_count() > 0);

        let mut replayed = store.replay_retained();
        let live_next = store
            .create(&registry, 1, 1, 1, 3, 99, 20, 4, state(0))
            .unwrap();
        let replay_next = replayed
            .create(&registry, 1, 1, 1, 3, 99, 20, 4, state(0))
            .unwrap();
        assert_eq!(replay_next, live_next);
        assert_eq!(replayed.get(replay_next), store.get(live_next));
    }
}
