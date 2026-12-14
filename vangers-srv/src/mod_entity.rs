// Generic, server-owned object records for modded content
// (VANGERS-OBJECTS/4).
//
// The legacy Vanject map remains the protocol-6 representation. This store is
// the extensible path: stable object type names, server-assigned ids with
// generations, bounded typed properties, top-level visibility/team and
// explicit slot access. The server stores and relays these records; it does
// not execute mod gameplay.

use std::collections::{BTreeSet, HashMap};

use crate::game_config::{FieldValue, GameConfigField};

pub const MAX_ENTITY_TYPES: usize = 256;
pub const MAX_ENTITIES: usize = 4096;
pub const MAX_STATE_FIELDS: usize = 64;
pub const MAX_SCHEMA_FIELDS: usize = 64;
pub const MAX_TYPE_NAME_LEN: usize = 96;
pub const MAX_FIELD_NAME_LEN: usize = 96;
pub const MAX_FIELD_TEXT_LEN: usize = 256;
pub const MAX_REGISTRY_BYTES: usize = 32767;
// The relay keeps a bounded diagnostic/replay window. Older events are folded
// into a compact base snapshot so the live entity set and id allocation stay
// reconstructible without unbounded memory growth.
pub const MAX_RETAINED_EVENTS: usize = 4096;
const COMPACT_RETAIN_EVENTS: usize = MAX_RETAINED_EVENTS / 2;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn normalize_hash(hash: u64) -> u64 {
    if hash == 0 { 1 } else { hash }
}

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

fn hash_u8(hash: &mut u64, value: u8) {
    hash_bytes(hash, &[value]);
}

fn hash_u16(hash: &mut u64, value: u16) {
    hash_bytes(hash, &value.to_le_bytes());
}

fn hash_u32(hash: &mut u64, value: u32) {
    hash_bytes(hash, &value.to_le_bytes());
}

fn hash_u64(hash: &mut u64, value: u64) {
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
    hash_u8(hash, entity.visible_to.tag());
    match entity.team {
        Some(team) => {
            hash_u8(hash, 1);
            hash_u8(hash, team);
        }
        None => hash_u8(hash, 0),
    }
    let mut properties = entity.properties.clone();
    properties.sort_by(|a, b| a.name.cmp(&b.name));
    hash_u16(hash, properties.len() as u16);
    for property in &properties {
        hash_string(hash, &property.name);
        hash_u8(hash, property.value.type_tag());
        hash_bytes(hash, &property.value.as_i64().to_le_bytes());
        hash_string(hash, property.value.as_text());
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
    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::Int),
            2 => Some(Self::Bool),
            3 => Some(Self::Text),
            _ => None,
        }
    }

    pub fn tag(self) -> u8 {
        match self {
            Self::Int => 1,
            Self::Bool => 2,
            Self::Text => 3,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Int => "int",
            Self::Bool => "bool",
            Self::Text => "text",
        }
    }
}

/// Declarative property of a sealed object type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityFieldSchema {
    pub name: String,
    pub field_type: EntityFieldType,
    /// Inclusive range for `Int` properties.
    pub min_value: i64,
    pub max_value: i64,
    /// Maximum UTF-8 byte length for `Text` properties.
    pub max_text: u16,
    pub required: bool,
    /// Opaque values keep their wire type but are not range/length checked by
    /// the relay; only the owning client interprets them.
    pub opaque: bool,
}

/// Top-level object visibility (VANGERS-OBJECTS/4 wire values 1..4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Visibility {
    SameWorld = 1,
    Owner = 2,
    Team = 3,
    Everyone = 4,
}

impl Visibility {
    pub fn from_tag(tag: u8) -> Option<Self> {
        match tag {
            1 => Some(Self::SameWorld),
            2 => Some(Self::Owner),
            3 => Some(Self::Team),
            4 => Some(Self::Everyone),
            _ => None,
        }
    }

    pub fn tag(self) -> u8 {
        self as u8
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "same_world" | "world" => Some(Self::SameWorld),
            "owner" => Some(Self::Owner),
            "team" => Some(Self::Team),
            "everyone" | "global" => Some(Self::Everyone),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SameWorld => "same_world",
            Self::Owner => "owner",
            Self::Team => "team",
            Self::Everyone => "everyone",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityType {
    pub name: String,
    pub version: u16,
    pub visible_to: Visibility,
    pub team: Option<u8>,
    /// FNV-1a over the normalized ObjectTypeRecord without this field.
    pub content_hash: u64,
    /// Declarative property schema. Empty keeps the declared untyped limits;
    /// a non-empty schema makes relay validation strict.
    pub properties: Vec<EntityFieldSchema>,
}

fn schema_flags(property: &EntityFieldSchema) -> u8 {
    u8::from(property.required) | (u8::from(property.opaque) << 1)
}

fn hash_property(hash: &mut u64, property: &EntityFieldSchema) {
    hash_string(hash, &property.name);
    hash_u8(hash, property.field_type.tag());
    match property.field_type {
        EntityFieldType::Int => {
            hash_u64(hash, property.min_value as u64);
            hash_u64(hash, property.max_value as u64);
        }
        EntityFieldType::Text => hash_u16(hash, property.max_text),
        EntityFieldType::Bool => {}
    }
    hash_u8(hash, schema_flags(property));
}

pub fn compute_object_type_content_hash(entity_type: &EntityType) -> u64 {
    let mut properties = entity_type.properties.clone();
    properties.sort_by(|a, b| a.name.cmp(&b.name));
    let mut hash = FNV_OFFSET;
    hash_string(&mut hash, &entity_type.name);
    hash_u16(&mut hash, entity_type.version);
    hash_u8(&mut hash, entity_type.visible_to.tag());
    match entity_type.team {
        Some(team) => {
            hash_u8(&mut hash, 1);
            hash_u8(&mut hash, team);
        }
        None => hash_u8(&mut hash, 0),
    }
    hash_u16(&mut hash, properties.len() as u16);
    for property in &properties {
        hash_property(&mut hash, property);
    }
    normalize_hash(hash)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityTypeRegistry {
    types: Vec<EntityType>,
    by_name: HashMap<String, u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, ::thiserror::Error)]
pub enum EntityTypeError {
    #[error("too many object types")]
    TooManyTypes,
    #[error("object type name is empty or too long")]
    InvalidName,
    #[error("object type `{0}` has an invalid property schema: {1}")]
    InvalidSchema(String, String),
    #[error("duplicate object type `{0}`")]
    Duplicate(String),
    #[error("object type `{name}` content_hash is {declared:016x}, expected {expected:016x}")]
    InvalidContentHash {
        name: String,
        declared: u64,
        expected: u64,
    },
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
            if entity_type.properties.len() > MAX_SCHEMA_FIELDS {
                return Err(EntityTypeError::InvalidSchema(
                    entity_type.name.clone(),
                    "too many properties".to_owned(),
                ));
            }
            let mut names = BTreeSet::new();
            for property in &entity_type.properties {
                if property.name.is_empty()
                    || property.name.len() > MAX_FIELD_NAME_LEN
                    || property.name.as_bytes().contains(&0)
                {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        "property name is empty or too long".to_owned(),
                    ));
                }
                if !names.insert(property.name.as_str()) {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        format!("duplicate property `{}`", property.name),
                    ));
                }
                if property.max_text == 0 || usize::from(property.max_text) > MAX_FIELD_TEXT_LEN {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        format!(
                            "property `{}` has an invalid max_text {}",
                            property.name, property.max_text
                        ),
                    ));
                }
                if property.field_type == EntityFieldType::Int
                    && property.min_value > property.max_value
                {
                    return Err(EntityTypeError::InvalidSchema(
                        entity_type.name.clone(),
                        format!(
                            "property `{}` has an inverted range {}..{}",
                            property.name, property.min_value, property.max_value
                        ),
                    ));
                }
            }
            let expected = compute_object_type_content_hash(entity_type);
            if entity_type.content_hash != expected {
                return Err(EntityTypeError::InvalidContentHash {
                    name: entity_type.name.clone(),
                    declared: entity_type.content_hash,
                    expected,
                });
            }
        }
        types.sort_by(|a, b| a.name.cmp(&b.name));
        for entity_type in &mut types {
            entity_type.properties.sort_by(|a, b| a.name.cmp(&b.name));
        }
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
            hash_u8(&mut hash, entity_type.visible_to.tag());
            match entity_type.team {
                Some(team) => {
                    hash_u8(&mut hash, 1);
                    hash_u8(&mut hash, team);
                }
                None => hash_u8(&mut hash, 0),
            }
            hash_u64(&mut hash, entity_type.content_hash);
            let mut properties = entity_type.properties.clone();
            properties.sort_by(|a, b| a.name.cmp(&b.name));
            hash_u16(&mut hash, properties.len() as u16);
            for property in &properties {
                hash_property(&mut hash, property);
            }
        }
        normalize_hash(hash)
    }

    pub fn same_content(&self, other: &Self) -> bool {
        self.types == other.types
    }

    /// Names the first differing object type/field for mismatch diagnostics.
    pub fn mismatch_detail(&self, other: &Self) -> Option<String> {
        if self.same_content(other) {
            return None;
        }
        let mut left = self.types.iter().peekable();
        let mut right = other.types.iter().peekable();
        while left.peek().is_some() || right.peek().is_some() {
            match (left.peek(), right.peek()) {
                (Some(a), Some(b)) if a.name == b.name => {
                    if a != b {
                        if a.version != b.version {
                            return Some(format!(
                                "object type `{}` version expected {}, got {}",
                                a.name, a.version, b.version
                            ));
                        }
                        if a.visible_to != b.visible_to {
                            return Some(format!(
                                "object type `{}` visible_to expected {}, got {}",
                                a.name,
                                a.visible_to.name(),
                                b.visible_to.name()
                            ));
                        }
                        if a.team != b.team {
                            return Some(format!(
                                "object type `{}` team differs: expected {:?}, got {:?}",
                                a.name, a.team, b.team
                            ));
                        }
                        if a.content_hash != b.content_hash {
                            return Some(format!(
                                "object type `{}` content_hash expected {:016x}, got {:016x}",
                                a.name, a.content_hash, b.content_hash
                            ));
                        }
                        if a.properties != b.properties {
                            let field = a
                                .properties
                                .iter()
                                .zip(b.properties.iter())
                                .find(|(x, y)| x != y)
                                .map(|(x, _)| x.name.clone())
                                .or_else(|| {
                                    a.properties
                                        .iter()
                                        .find(|x| !b.properties.iter().any(|y| y.name == x.name))
                                        .map(|x| x.name.clone())
                                })
                                .or_else(|| {
                                    b.properties
                                        .iter()
                                        .find(|y| !a.properties.iter().any(|x| x.name == y.name))
                                        .map(|y| y.name.clone())
                                })
                                .unwrap_or_else(|| "<schema>".to_owned());
                            return Some(format!(
                                "object type `{}` property `{}` schema differs",
                                a.name, field
                            ));
                        }
                    }
                    left.next();
                    right.next();
                }
                (Some(a), Some(b)) => {
                    if a.name < b.name {
                        return Some(format!("object type `{}` is missing on the server", a.name));
                    }
                    return Some(format!("object type `{}` is missing on the client", b.name));
                }
                (Some(a), None) => {
                    return Some(format!("object type `{}` is missing on the server", a.name));
                }
                (None, Some(b)) => {
                    return Some(format!("object type `{}` is missing on the client", b.name));
                }
                (None, None) => break,
            }
        }
        Some("object registry content differs".to_owned())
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
    pub visible_to: Visibility,
    pub team: Option<u8>,
    pub properties: Vec<GameConfigField>,
    /// Creation sequence used for idempotent retries. Not sent over the wire
    /// inside the record; ENTITY_CREATED carries it as a separate prefix.
    pub client_seq: u32,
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
    #[error("unknown object type symbol {0}")]
    UnknownType(u16),
    #[error("object type version mismatch: expected {expected}, got {actual}")]
    TypeVersion { expected: u16, actual: u16 },
    #[error("unknown object {0:?}")]
    UnknownEntity(EntityId),
    #[error("stale revision: expected {expected}, got {actual}")]
    StaleRevision { expected: u32, actual: u32 },
    #[error("object store is full")]
    Full,
    #[error("object has too many properties: {0}")]
    TooManyFields(usize),
    #[error("object contains a duplicate property `{0}`")]
    DuplicateField(String),
    #[error("object property name `{0}` is empty or too long")]
    InvalidFieldName(String),
    #[error("object property `{0}` is not declared by the type schema")]
    UnknownField(String),
    #[error("object property `{field}` must be {expected}")]
    FieldTypeMismatch {
        field: String,
        expected: &'static str,
    },
    #[error("object property `{0}` is out of range")]
    FieldOutOfRange(String),
    #[error("object property `{0}` text is too long")]
    FieldTextTooLong(String),
    #[error("required object property `{0}` is missing")]
    MissingRequiredField(String),
}

impl EntityStoreError {
    /// Stable wire rejection code from docs/spec/mod-api/08-multiplayer.md.
    pub fn rejection_code(&self) -> &'static str {
        match self {
            Self::UnknownType(_) | Self::TypeVersion { .. } => "unknown_object_type",
            Self::UnknownEntity(_) => "object_not_found",
            Self::StaleRevision { .. } => "stale_revision",
            Self::Full | Self::TooManyFields(_) => "limit_exceeded",
            Self::DuplicateField(_)
            | Self::InvalidFieldName(_)
            | Self::UnknownField(_)
            | Self::FieldTypeMismatch { .. }
            | Self::FieldOutOfRange(_)
            | Self::FieldTextTooLong(_)
            | Self::MissingRequiredField(_) => "property_violation",
        }
    }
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

    #[allow(clippy::too_many_arguments)]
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
        visible_to: Visibility,
        team: Option<u8>,
        mut properties: Vec<GameConfigField>,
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
        validate_properties(types, type_symbol, &properties)?;
        properties.sort_by(|a, b| a.name.cmp(&b.name));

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
                visible_to,
                team,
                properties,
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
    /// `(owner, client_seq)` returns the existing live entity instead of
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
        visible_to: Visibility,
        team: Option<u8>,
        properties: Vec<GameConfigField>,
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
            visible_to,
            team,
            properties,
        )?;
        if client_seq != 0 {
            if let Some(entity) = self.entities.get_mut(&id) {
                entity.client_seq = client_seq;
            }
            self.client_sequences.insert((owner, client_seq), id);
        }
        Ok(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        types: &EntityTypeRegistry,
        id: EntityId,
        revision: u32,
        x: i32,
        y: i32,
        radius: i16,
        visible_to: Visibility,
        team: Option<u8>,
        mut properties: Vec<GameConfigField>,
    ) -> Result<u32, EntityStoreError> {
        let stored = self
            .entities
            .get(&id)
            .ok_or(EntityStoreError::UnknownEntity(id))?;
        if revision != stored.revision {
            return Err(EntityStoreError::StaleRevision {
                expected: stored.revision,
                actual: revision,
            });
        }
        validate_properties(types, stored.type_symbol, &properties)?;
        properties.sort_by(|a, b| a.name.cmp(&b.name));
        let entity = self
            .entities
            .get_mut(&id)
            .expect("entity was checked above");
        entity.x = x;
        entity.y = y;
        entity.radius = radius;
        entity.visible_to = visible_to;
        entity.team = team;
        entity.properties = properties;
        entity.revision = entity.revision.saturating_add(1);
        let (revision, snapshot) = (entity.revision, entity.clone());
        self.append_event(EntityEventKind::Update, snapshot);
        Ok(revision)
    }

    pub fn delete(&mut self, id: EntityId) -> Option<ModEntity> {
        let entity = self.entities.remove(&id)?;
        if entity.client_seq != 0
            && self
                .client_sequences
                .get(&(entity.owner, entity.client_seq))
                == Some(&id)
        {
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

fn validate_properties(
    types: &EntityTypeRegistry,
    type_symbol: u16,
    properties: &[GameConfigField],
) -> Result<(), EntityStoreError> {
    if properties.len() > MAX_STATE_FIELDS {
        return Err(EntityStoreError::TooManyFields(properties.len()));
    }
    let mut names = BTreeSet::new();
    for property in properties {
        if property.name.is_empty()
            || property.name.len() > MAX_FIELD_NAME_LEN
            || property.name.as_bytes().contains(&0)
        {
            return Err(EntityStoreError::InvalidFieldName(property.name.clone()));
        }
        if !names.insert(property.name.as_str()) {
            return Err(EntityStoreError::DuplicateField(property.name.clone()));
        }
    }
    let entity_type = types
        .get(type_symbol)
        .ok_or(EntityStoreError::UnknownType(type_symbol))?;
    if entity_type.properties.is_empty() {
        return Ok(());
    }
    for property in properties {
        let schema = entity_type
            .properties
            .iter()
            .find(|schema| schema.name == property.name)
            .ok_or_else(|| EntityStoreError::UnknownField(property.name.clone()))?;
        let matches_type = matches!(
            (&property.value, schema.field_type),
            (FieldValue::Int(_), EntityFieldType::Int)
                | (FieldValue::Bool(_), EntityFieldType::Bool)
                | (FieldValue::Text(_), EntityFieldType::Text)
        );
        if !matches_type {
            return Err(EntityStoreError::FieldTypeMismatch {
                field: property.name.clone(),
                expected: schema.field_type.name(),
            });
        }
        if schema.opaque {
            continue;
        }
        match &property.value {
            FieldValue::Int(value) if *value < schema.min_value || *value > schema.max_value => {
                return Err(EntityStoreError::FieldOutOfRange(property.name.clone()));
            }
            FieldValue::Text(value) if value.len() > usize::from(schema.max_text) => {
                return Err(EntityStoreError::FieldTextTooLong(property.name.clone()));
            }
            _ => {}
        }
    }
    for schema in &entity_type.properties {
        if schema.required && !names.contains(schema.name.as_str()) {
            return Err(EntityStoreError::MissingRequiredField(schema.name.clone()));
        }
    }
    Ok(())
}

pub mod codec {
    use super::*;

    pub const CAPABILITY: &[u8] = b"VANGERS-OBJECTS/4";

    pub const REJECTION_CREATE: u8 = 1;
    pub const REJECTION_UPDATE: u8 = 2;
    pub const REJECTION_DELETE: u8 = 3;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct EntityCreateRequest {
        pub client_seq: u32,
        pub type_symbol: u16,
        pub type_version: u16,
        pub world: u16,
        pub x: i32,
        pub y: i32,
        pub radius: i16,
        pub visible_to: Visibility,
        pub team: Option<u8>,
        pub properties: Vec<GameConfigField>,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct EntityUpdateRequest {
        pub id: EntityId,
        pub revision: u32,
        pub x: i32,
        pub y: i32,
        pub radius: i16,
        pub visible_to: Visibility,
        pub team: Option<u8>,
        pub properties: Vec<GameConfigField>,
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

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct ObjectRejection {
        pub operation: u8,
        pub client_seq: u32,
        pub object_id: u64,
        pub code: String,
        pub message: String,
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
        #[error("invalid object visibility/team metadata")]
        InvalidMeta,
    }

    pub fn serialize_types(registry: &EntityTypeRegistry) -> Vec<u8> {
        let mut out = Vec::new();
        put_u16(&mut out, registry.types.len() as u16);
        for entity_type in &registry.types {
            put_string(&mut out, &entity_type.name);
            put_u16(&mut out, entity_type.version);
            out.push(entity_type.visible_to.tag());
            match entity_type.team {
                Some(team) => {
                    out.push(1);
                    out.push(team);
                }
                None => out.push(0),
            }
            let mut properties = entity_type.properties.clone();
            properties.sort_by(|a, b| a.name.cmp(&b.name));
            put_schema(&mut out, &properties);
            put_u64(&mut out, entity_type.content_hash);
        }
        if out.len() > MAX_REGISTRY_BYTES {
            return Vec::new();
        }
        out
    }

    pub fn parse_types(data: &[u8]) -> Result<EntityTypeRegistry, CodecError> {
        if data.len() > MAX_REGISTRY_BYTES {
            return Err(CodecError::OutOfRange);
        }
        let mut cursor = Cursor::new(data);
        let count = cursor.u16()? as usize;
        if count > MAX_ENTITY_TYPES {
            return Err(CodecError::TooManyFields(count));
        }
        let mut types = Vec::with_capacity(count);
        for index in 0..count {
            let name = cursor.string(MAX_TYPE_NAME_LEN)?;
            let version = cursor.u16()?;
            let visibility_tag = cursor.u8()?;
            let visible_to = Visibility::from_tag(visibility_tag).ok_or_else(|| {
                CodecError::InvalidTypes(format!(
                    "object type `{name}` has invalid visible_to {visibility_tag}"
                ))
            })?;
            let has_team = cursor.u8()?;
            let team = match has_team {
                0 => None,
                1 => Some(cursor.u8()?),
                other => {
                    return Err(CodecError::InvalidTypes(format!(
                        "object type `{name}` has invalid team presence byte {other}"
                    )));
                }
            };
            let properties = cursor.schema(index)?;
            let content_hash = cursor.u64()?;
            types.push(EntityType {
                name,
                version,
                visible_to,
                team,
                content_hash,
                properties,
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
        put_object_meta(&mut out, request.visible_to, request.team);
        put_properties(&mut out, &request.properties);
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
        let (visible_to, team) = cursor.object_meta()?;
        let properties = cursor.fields()?;
        cursor.finish()?;
        Ok(EntityCreateRequest {
            client_seq,
            type_symbol,
            type_version,
            world,
            x,
            y,
            radius,
            visible_to,
            team,
            properties,
        })
    }

    pub fn serialize_update(request: &EntityUpdateRequest) -> Vec<u8> {
        let mut out = Vec::new();
        put_u64(&mut out, request.id.to_u64());
        put_u32(&mut out, request.revision);
        put_i32(&mut out, request.x);
        put_i32(&mut out, request.y);
        put_i16(&mut out, request.radius);
        put_object_meta(&mut out, request.visible_to, request.team);
        put_properties(&mut out, &request.properties);
        out
    }

    pub fn parse_update(data: &[u8]) -> Result<EntityUpdateRequest, CodecError> {
        let mut cursor = Cursor::new(data);
        let id = EntityId::from_u64(cursor.u64()?);
        let revision = cursor.u32()?;
        let x = cursor.i32()?;
        let y = cursor.i32()?;
        let radius = cursor.i16()?;
        let (visible_to, team) = cursor.object_meta()?;
        let properties = cursor.fields()?;
        cursor.finish()?;
        Ok(EntityUpdateRequest {
            id,
            revision,
            x,
            y,
            radius,
            visible_to,
            team,
            properties,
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
        put_object_meta(&mut out, entity.visible_to, entity.team);
        put_properties(&mut out, &entity.properties);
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
        let (visible_to, team) = cursor.object_meta()?;
        let properties = cursor.fields()?;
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
            visible_to,
            team,
            properties,
            client_seq: 0,
        })
    }

    /// ENTITY_CREATED payload in VANGERS-OBJECTS/4: u32 client_seq followed by
    /// the full object record.
    pub fn serialize_created(client_seq: u32, entity: &ModEntity) -> Vec<u8> {
        let record = serialize_entity(entity);
        let mut out = Vec::with_capacity(4 + record.len());
        put_u32(&mut out, client_seq);
        out.extend_from_slice(&record);
        out
    }

    pub fn parse_created(data: &[u8]) -> Result<(u32, ModEntity), CodecError> {
        if data.len() < 4 {
            return Err(CodecError::Truncated);
        }
        let client_seq = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        let entity = parse_entity(&data[4..])?;
        Ok((client_seq, entity))
    }

    pub fn serialize_rejected(rejection: &ObjectRejection) -> Vec<u8> {
        if !(1..=3).contains(&rejection.operation)
            || rejection.code.len() > 64
            || rejection.message.len() > 256
            || rejection.code.as_bytes().contains(&0)
            || rejection.message.as_bytes().contains(&0)
        {
            return Vec::new();
        }
        let mut out = Vec::new();
        out.push(rejection.operation);
        put_u32(&mut out, rejection.client_seq);
        put_u64(&mut out, rejection.object_id);
        put_string(&mut out, &rejection.code);
        put_string(&mut out, &rejection.message);
        out
    }

    pub fn parse_rejected(data: &[u8]) -> Result<ObjectRejection, CodecError> {
        let mut cursor = Cursor::new(data);
        let operation = cursor.u8()?;
        let client_seq = cursor.u32()?;
        let object_id = cursor.u64()?;
        let code = cursor.string(64)?;
        let message = cursor.string(256)?;
        cursor.finish()?;
        if !(1..=3).contains(&operation) || code.is_empty() {
            return Err(CodecError::OutOfRange);
        }
        Ok(ObjectRejection {
            operation,
            client_seq,
            object_id,
            code,
            message,
        })
    }

    fn put_properties(out: &mut Vec<u8>, properties: &[GameConfigField]) {
        let mut sorted = properties.to_vec();
        sorted.sort_by(|a, b| a.name.cmp(&b.name));
        put_u16(out, sorted.len() as u16);
        for property in &sorted {
            put_string(out, &property.name);
            out.push(property.value.type_tag());
            put_i64(out, property.value.as_i64());
            put_string(out, property.value.as_text());
        }
    }

    fn put_object_meta(out: &mut Vec<u8>, visible_to: Visibility, team: Option<u8>) {
        out.push(visible_to.tag());
        match team {
            Some(team) => {
                out.push(1);
                out.push(team);
            }
            None => out.push(0),
        }
    }

    fn put_schema(out: &mut Vec<u8>, schema: &[EntityFieldSchema]) {
        put_u16(out, schema.len() as u16);
        for property in schema {
            put_string(out, &property.name);
            out.push(property.field_type.tag());
            let has_min_max = property.field_type == EntityFieldType::Int;
            let has_max_text = property.field_type == EntityFieldType::Text;
            out.push(u8::from(has_min_max));
            if has_min_max {
                put_i64(out, property.min_value);
            }
            out.push(u8::from(has_min_max));
            if has_min_max {
                put_i64(out, property.max_value);
            }
            out.push(u8::from(has_max_text));
            if has_max_text {
                put_u16(out, property.max_text);
            }
            out.push(u8::from(property.required));
            out.push(u8::from(property.opaque));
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

    fn put_i64(out: &mut Vec<u8>, value: i64) {
        put_u64(out, value as u64);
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

        fn i64(&mut self) -> Result<i64, CodecError> {
            Ok(self.u64()? as i64)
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

        fn object_meta(&mut self) -> Result<(Visibility, Option<u8>), CodecError> {
            let visibility_tag = self.u8()?;
            let visible_to = Visibility::from_tag(visibility_tag).ok_or(CodecError::InvalidMeta)?;
            let has_team = self.u8()?;
            let team = match has_team {
                0 => None,
                1 => Some(self.u8()?),
                _ => return Err(CodecError::InvalidMeta),
            };
            Ok((visible_to, team))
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
                let int_value = self.i64()?;
                let text = self.string(MAX_FIELD_TEXT_LEN)?;
                let value = match tag {
                    1 => FieldValue::Int(int_value),
                    2 => {
                        if int_value != 0 && int_value != 1 {
                            return Err(CodecError::OutOfRange);
                        }
                        FieldValue::Bool(int_value != 0)
                    }
                    3 => FieldValue::Text(text),
                    other => return Err(CodecError::UnknownFieldType(other)),
                };
                fields.push(GameConfigField { name, value });
            }
            fields.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(fields)
        }

        fn schema(&mut self, type_index: usize) -> Result<Vec<EntityFieldSchema>, CodecError> {
            let count = self.u16()? as usize;
            if count > MAX_SCHEMA_FIELDS {
                return Err(CodecError::TooManyFields(count));
            }
            let mut schema = Vec::with_capacity(count);
            for _ in 0..count {
                let name = self.string(MAX_FIELD_NAME_LEN)?;
                let tag = self.u8()?;
                let field_type = EntityFieldType::from_tag(tag).ok_or_else(|| {
                    CodecError::InvalidTypes(format!(
                        "object type {type_index} property `{name}` has invalid type {tag}"
                    ))
                })?;
                let expects_int = field_type == EntityFieldType::Int;
                let expects_text = field_type == EntityFieldType::Text;
                let has_min = self.u8()?;
                if has_min != u8::from(expects_int) {
                    return Err(CodecError::InvalidTypes(format!(
                        "object type {type_index} property `{name}` has unexpected min presence"
                    )));
                }
                let min_value = if has_min != 0 { self.i64()? } else { 0 };
                let has_max = self.u8()?;
                if has_max != u8::from(expects_int) {
                    return Err(CodecError::InvalidTypes(format!(
                        "object type {type_index} property `{name}` has unexpected max presence"
                    )));
                }
                let max_value = if has_max != 0 { self.i64()? } else { 0 };
                let has_max_text = self.u8()?;
                if has_max_text != u8::from(expects_text) {
                    return Err(CodecError::InvalidTypes(format!(
                        "object type {type_index} property `{name}` has unexpected max_text presence"
                    )));
                }
                let max_text = if has_max_text != 0 {
                    self.u16()?
                } else {
                    MAX_FIELD_TEXT_LEN as u16
                };
                let required = self.u8()? != 0;
                let opaque = self.u8()? != 0;
                schema.push(EntityFieldSchema {
                    name,
                    field_type,
                    min_value,
                    max_value,
                    max_text,
                    required,
                    opaque,
                });
            }
            schema.sort_by(|a, b| a.name.cmp(&b.name));
            Ok(schema)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game_config::{FieldValue, GameConfigField};

    fn int_schema(name: &str, min_value: i64, max_value: i64) -> EntityFieldSchema {
        EntityFieldSchema {
            name: name.to_owned(),
            field_type: EntityFieldType::Int,
            min_value,
            max_value,
            max_text: MAX_FIELD_TEXT_LEN as u16,
            required: false,
            opaque: false,
        }
    }

    fn text_schema(name: &str, max_text: u16, required: bool, opaque: bool) -> EntityFieldSchema {
        EntityFieldSchema {
            name: name.to_owned(),
            field_type: EntityFieldType::Text,
            min_value: 0,
            max_value: 0,
            max_text,
            required,
            opaque,
        }
    }

    fn make_type(
        name: &str,
        version: u16,
        visible_to: Visibility,
        team: Option<u8>,
        properties: Vec<EntityFieldSchema>,
    ) -> EntityType {
        let mut entity_type = EntityType {
            name: name.to_owned(),
            version,
            visible_to,
            team,
            content_hash: 0,
            properties,
        };
        entity_type.content_hash = compute_object_type_content_hash(&entity_type);
        entity_type
    }

    fn types() -> EntityTypeRegistry {
        EntityTypeRegistry::seal(vec![
            make_type(
                "example:snake_checkpoint",
                1,
                Visibility::Everyone,
                Some(4),
                vec![
                    EntityFieldSchema {
                        required: true,
                        ..int_schema("index", 0, 100)
                    },
                    text_schema("label", 8, false, false),
                    EntityFieldSchema {
                        name: "active".to_owned(),
                        field_type: EntityFieldType::Bool,
                        min_value: 0,
                        max_value: 0,
                        max_text: MAX_FIELD_TEXT_LEN as u16,
                        required: false,
                        opaque: false,
                    },
                ],
            ),
            make_type("example:beacon", 1, Visibility::Owner, None, Vec::new()),
        ])
        .unwrap()
    }

    fn state(value: i64) -> Vec<GameConfigField> {
        vec![GameConfigField {
            name: "index".to_owned(),
            value: FieldValue::Int(value),
        }]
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
            .create(
                &registry,
                1,
                1,
                3,
                1,
                10,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(7),
            )
            .unwrap();
        assert_eq!(id.generation, 1);
        assert_eq!(store.snapshot(1).len(), 1);

        let revision = store
            .update(
                &registry,
                id,
                1,
                11,
                21,
                4,
                Visibility::Team,
                Some(9),
                state(8),
            )
            .unwrap();
        assert_eq!(revision, 2);
        assert_eq!(store.get(id).unwrap().x, 11);
        assert_eq!(store.get(id).unwrap().visible_to, Visibility::Team);

        store.delete(id);
        assert!(store.get(id).is_none());
        let reused = store
            .create(
                &registry,
                0,
                1,
                3,
                1,
                0,
                0,
                4,
                Visibility::Owner,
                None,
                Vec::new(),
            )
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
            .create_sequenced(
                &registry,
                7,
                1,
                1,
                3,
                1,
                10,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(1),
            )
            .unwrap();
        let retry = store
            .create_sequenced(
                &registry,
                7,
                1,
                1,
                3,
                1,
                999,
                999,
                4,
                Visibility::SameWorld,
                None,
                state(2),
            )
            .unwrap();
        assert_eq!(first, retry);
        assert_eq!(store.snapshot(1).len(), 1);
        assert_eq!(store.get(first).unwrap().x, 10);

        let different = store
            .create_sequenced(
                &registry,
                8,
                1,
                1,
                3,
                1,
                30,
                40,
                4,
                Visibility::SameWorld,
                None,
                state(3),
            )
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
    fn schema_validation_rejects_bad_state_without_mutating_the_store() {
        let registry = types();
        let mut store = EntityStore::default();

        let missing = Vec::new();
        assert_eq!(
            store.create(
                &registry,
                1,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                missing
            ),
            Err(EntityStoreError::MissingRequiredField("index".to_owned()))
        );

        let wrong_type = vec![GameConfigField {
            name: "index".to_owned(),
            value: FieldValue::Text("one".to_owned()),
        }];
        assert!(matches!(
            store.create(
                &registry,
                1,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                wrong_type
            ),
            Err(EntityStoreError::FieldTypeMismatch { .. })
        ));

        assert!(matches!(
            store.create(
                &registry,
                1,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                state(101)
            ),
            Err(EntityStoreError::FieldOutOfRange(_))
        ));

        let mut long_text = state(1);
        long_text.push(GameConfigField {
            name: "label".to_owned(),
            value: FieldValue::Text("123456789".to_owned()),
        });
        assert!(matches!(
            store.create(
                &registry,
                1,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                long_text
            ),
            Err(EntityStoreError::FieldTextTooLong(_))
        ));

        let mut unknown = state(1);
        unknown.push(GameConfigField {
            name: "other".to_owned(),
            value: FieldValue::Int(1),
        });
        assert!(matches!(
            store.create(
                &registry,
                1,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                unknown
            ),
            Err(EntityStoreError::UnknownField(_))
        ));

        let id = store
            .create(
                &registry,
                1,
                1,
                1,
                1,
                10,
                20,
                1,
                Visibility::SameWorld,
                None,
                state(1),
            )
            .unwrap();
        assert!(matches!(
            store.update(
                &registry,
                id,
                1,
                10,
                20,
                1,
                Visibility::SameWorld,
                None,
                state(101)
            ),
            Err(EntityStoreError::FieldOutOfRange(_))
        ));
        assert!(matches!(
            store.update(
                &registry,
                id,
                9,
                10,
                20,
                1,
                Visibility::SameWorld,
                None,
                state(1)
            ),
            Err(EntityStoreError::StaleRevision {
                expected: 1,
                actual: 9
            })
        ));
        assert_eq!(store.get(id).unwrap().revision, 1);
    }

    #[test]
    fn seal_rejects_invalid_schemas_and_content_hashes() {
        let mut bad = make_type("example:bad", 1, Visibility::SameWorld, None, vec![]);
        bad.content_hash ^= 1;
        assert!(matches!(
            EntityTypeRegistry::seal(vec![bad]),
            Err(EntityTypeError::InvalidContentHash { .. })
        ));

        let bad_schema = make_type(
            "example:bad",
            1,
            Visibility::SameWorld,
            None,
            vec![int_schema("inverted", 2, 1)],
        );
        assert!(matches!(
            EntityTypeRegistry::seal(vec![bad_schema]),
            Err(EntityTypeError::InvalidSchema(_, _))
        ));
    }

    #[test]
    fn rejects_unknown_type_version_and_duplicate_fields() {
        let registry = types();
        let mut store = EntityStore::default();
        assert_eq!(
            store.create(
                &registry,
                99,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                state(1)
            ),
            Err(EntityStoreError::UnknownType(99))
        );
        assert_eq!(
            store.create(
                &registry,
                0,
                2,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                Vec::new()
            ),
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
            store.create(
                &registry,
                0,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                duplicate
            ),
            Err(EntityStoreError::DuplicateField(_))
        ));
    }

    #[test]
    fn cross_language_fixture_hash_and_bytes_match_cpp_v4() {
        let registry = EntityTypeRegistry::seal(vec![
            make_type(
                "example:snake_checkpoint",
                2,
                Visibility::Everyone,
                Some(4),
                vec![
                    text_schema("mode", 96, true, true),
                    int_schema("checkpoint_index", 0, 63),
                ],
            ),
            make_type("example:beacon", 1, Visibility::Owner, None, Vec::new()),
        ])
        .unwrap();
        assert_eq!(registry.hash(), 3_715_789_010_551_523_884);
        assert_eq!(
            codec::serialize_types(&registry),
            from_hex(
                "02000e006578616d706c653a626561636f6e0100020000000cda309e0c5962dd18\
                 006578616d706c653a736e616b655f636865636b706f696e74020004010402001000\
                 636865636b706f696e745f696e64657801010000000000000000013f0000000000\
                 000000000004006d6f64650300000160000101d3023a342ff76a99"
            )
        );
        let parsed = codec::parse_types(&codec::serialize_types(&registry)).unwrap();
        assert!(parsed.same_content(&registry));
        assert_eq!(parsed.hash(), registry.hash());
    }

    #[test]
    fn codec_roundtrips_object_wire_create_update_record_and_rejection() {
        let registry = types();
        let mut store = EntityStore::default();
        let id = store
            .create(
                &registry,
                1,
                1,
                3,
                1,
                10,
                20,
                4,
                Visibility::Team,
                Some(7),
                state(7),
            )
            .unwrap();
        let entity = store.get(id).unwrap();

        let create = codec::EntityCreateRequest {
            client_seq: 7,
            type_symbol: 1,
            type_version: 1,
            world: 3,
            x: 10,
            y: 20,
            radius: 4,
            visible_to: Visibility::Team,
            team: Some(7),
            properties: state(7),
        };
        let parsed_create = codec::parse_create(&codec::serialize_create(&create)).unwrap();
        assert_eq!(parsed_create, create);

        let entity_bytes = codec::serialize_entity(entity);
        let parsed_entity = codec::parse_entity(&entity_bytes).unwrap();
        assert_eq!(&parsed_entity, entity);

        let created = codec::serialize_created(42, entity);
        let (seq, parsed_created) = codec::parse_created(&created).unwrap();
        assert_eq!(seq, 42);
        assert_eq!(&parsed_created, entity);

        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            visible_to: Visibility::Owner,
            team: None,
            properties: state(8),
        };
        let parsed_update = codec::parse_update(&codec::serialize_update(&update)).unwrap();
        assert_eq!(parsed_update, update);

        let rejection = codec::ObjectRejection {
            operation: codec::REJECTION_CREATE,
            client_seq: 42,
            object_id: 0,
            code: "not_authorized".to_owned(),
            message: "slot denied".to_owned(),
        };
        let encoded = codec::serialize_rejected(&rejection);
        assert_eq!(codec::parse_rejected(&encoded).unwrap(), rejection);
    }

    #[test]
    fn store_capacity_and_field_limits_map_to_limit_exceeded() {
        let registry = types();
        let mut store = EntityStore::default();
        for _ in 0..MAX_ENTITIES {
            store
                .create(
                    &registry,
                    0,
                    1,
                    1,
                    1,
                    0,
                    0,
                    1,
                    Visibility::SameWorld,
                    None,
                    Vec::new(),
                )
                .unwrap();
        }
        let error = store
            .create(
                &registry,
                0,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                Vec::new(),
            )
            .unwrap_err();
        assert!(matches!(error, EntityStoreError::Full));
        assert_eq!(error.rejection_code(), "limit_exceeded");

        let too_many: Vec<GameConfigField> = (0..=MAX_STATE_FIELDS)
            .map(|i| GameConfigField::int(format!("p{i}"), 1))
            .collect();
        let mut fresh = EntityStore::default();
        let error = fresh
            .create(
                &registry,
                0,
                1,
                1,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                too_many,
            )
            .unwrap_err();
        assert!(matches!(error, EntityStoreError::TooManyFields(_)));
        assert_eq!(error.rejection_code(), "limit_exceeded");
    }

    #[test]
    fn snapshot_filters_world_and_owner_cleanup_keeps_world_entities() {
        let registry = types();
        let mut store = EntityStore::default();
        let player = store
            .create(
                &registry,
                1,
                1,
                3,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                state(1),
            )
            .unwrap();
        let world = store
            .create(
                &registry,
                0,
                1,
                0,
                1,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                Vec::new(),
            )
            .unwrap();
        let other_world = store
            .create(
                &registry,
                0,
                1,
                0,
                2,
                0,
                0,
                1,
                Visibility::SameWorld,
                None,
                Vec::new(),
            )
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
            .create(
                &registry,
                1,
                1,
                1,
                3,
                10,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(1),
            )
            .unwrap();
        store
            .update(
                &registry,
                first,
                1,
                11,
                21,
                4,
                Visibility::Team,
                Some(3),
                state(2),
            )
            .unwrap();
        let second = store
            .create(
                &registry,
                0,
                1,
                2,
                3,
                30,
                40,
                1,
                Visibility::Owner,
                None,
                Vec::new(),
            )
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
            .create(
                &registry,
                1,
                1,
                1,
                3,
                10,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(1),
            )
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
            .create(
                &registry,
                1,
                1,
                1,
                3,
                10,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(0),
            )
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
                    Visibility::SameWorld,
                    None,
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
        assert_eq!(replayed.next_event_seq(), store.next_event_seq());
    }

    #[test]
    fn bounded_event_log_preserves_id_generation_after_delete() {
        let registry = types();
        let mut store = EntityStore::default();
        let mut id = store
            .create(
                &registry,
                1,
                1,
                1,
                3,
                10,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(0),
            )
            .unwrap();
        for i in 0..(MAX_RETAINED_EVENTS / 2 + 8) {
            store.delete(id).unwrap();
            id = store
                .create(
                    &registry,
                    1,
                    1,
                    1,
                    3,
                    i as i32,
                    20,
                    4,
                    Visibility::SameWorld,
                    None,
                    state(0),
                )
                .unwrap();
        }
        assert!(store.dropped_event_count() > 0);

        let mut replayed = store.replay_retained();
        let live_next = store
            .create(
                &registry,
                1,
                1,
                1,
                3,
                99,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(0),
            )
            .unwrap();
        let replay_next = replayed
            .create(
                &registry,
                1,
                1,
                1,
                3,
                99,
                20,
                4,
                Visibility::SameWorld,
                None,
                state(0),
            )
            .unwrap();
        assert_eq!(replay_next, live_next);
        assert_eq!(replayed.get(replay_next), store.get(live_next));
    }
}
