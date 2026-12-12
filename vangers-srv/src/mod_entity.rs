// Generic, server-owned entity records for modded content.
//
// The legacy Vanject map remains the protocol-6 representation. This store is
// the extensible path: stable type names, server-assigned ids with generations,
// bounded typed state and explicit world/owner visibility. The server stores
// and relays these records; it does not execute mod gameplay.

use std::collections::{BTreeSet, HashMap};

use crate::game_config::GameConfigField;

pub const MAX_ENTITY_TYPES: usize = 256;
pub const MAX_ENTITIES: usize = 4096;
pub const MAX_STATE_FIELDS: usize = 64;
pub const MAX_TYPE_NAME_LEN: usize = 96;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityType {
    pub name: String,
    pub version: u16,
    pub flags: u8,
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

    pub fn get(&self, symbol: u16) -> Option<&EntityType> {
        self.types.get(symbol as usize)
    }

    pub fn len(&self) -> usize {
        self.types.len()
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
}

#[derive(Debug, Clone, Default)]
pub struct EntityStore {
    next_index: u32,
    free_indices: Vec<u32>,
    generations: HashMap<u32, u16>,
    entities: HashMap<EntityId, ModEntity>,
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
        validate_state(&state)?;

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
            },
        );
        Ok(id)
    }

    pub fn update(
        &mut self,
        id: EntityId,
        revision: u32,
        x: i32,
        y: i32,
        radius: i16,
        state: Vec<GameConfigField>,
    ) -> Result<u32, EntityStoreError> {
        validate_state(&state)?;
        let entity = self
            .entities
            .get_mut(&id)
            .ok_or(EntityStoreError::UnknownEntity(id))?;
        if revision != entity.revision {
            return Err(EntityStoreError::UnknownEntity(id));
        }
        entity.x = x;
        entity.y = y;
        entity.radius = radius;
        entity.state = state;
        entity.revision = entity.revision.saturating_add(1);
        Ok(entity.revision)
    }

    pub fn delete(&mut self, id: EntityId) -> Option<ModEntity> {
        let entity = self.entities.remove(&id)?;
        let generation = self.generations.entry(id.index).or_insert(1);
        *generation = generation.saturating_add(1);
        self.free_indices.push(id.index);
        Some(entity)
    }

    pub fn get(&self, id: EntityId) -> Option<&ModEntity> {
        self.entities.get(&id)
    }

    /// Removes entities owned by a leaving player. World-owned entities stay.
    pub fn remove_owned_by(&mut self, owner: u8) -> Vec<EntityId> {
        let ids = self
            .entities
            .values()
            .filter(|entity| entity.owner == owner)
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

    pub fn indices(&self) -> BTreeSet<u32> {
        self.entities.keys().map(|id| id.index).collect()
    }
}

fn validate_state(state: &[GameConfigField]) -> Result<(), EntityStoreError> {
    if state.len() > MAX_STATE_FIELDS {
        return Err(EntityStoreError::TooManyFields(state.len()));
    }
    let mut names = BTreeSet::new();
    for field in state {
        if field.name.is_empty() || field.name.len() > 96 || field.name.as_bytes().contains(&0) {
            return Err(EntityStoreError::DuplicateField(field.name.clone()));
        }
        if !names.insert(field.name.as_str()) {
            return Err(EntityStoreError::DuplicateField(field.name.clone()));
        }
    }
    Ok(())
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
            },
            EntityType {
                name: "example:beacon".to_owned(),
                version: 1,
                flags: 0,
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

        let revision = store.update(id, 1, 11, 21, 4, state(8)).unwrap();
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
}
