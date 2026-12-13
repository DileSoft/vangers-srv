# Mod entities and relay policy

Russian version: [ru/mod-entities.md](ru/mod-entities.md).

This document describes the server-side mod layer: how a client proves which
mods it has, how entity types are frozen, how the relay validates state, how
authority and visibility are enforced, and how entities survive a host change.

The client-facing Lua API is documented in the Vangers repository at
`docs/scripting/network-mods.md`.

## 1. Trust model

The server never loads mod files and never runs Lua. It trusts a client only
within a frozen contract:

- the mod manifest declared before attach;
- the entity type registry declared before attach;
- the typed game config declared by the configuring host;
- the entity state schema carried by the type registry;
- the role policy carried by the typed config.

Everything else is checked at mutation time:

| Check | Where |
| --- | --- |
| manifest content | `attach_to_game`, `restore_connection` |
| type registry content | `attach_to_game` |
| type symbol/version | `EntityStore::create` |
| state schema | `validate_state` |
| visibility/team values | `validate_visibility` |
| role authority | `Game::authorize_entity` |
| world scope | `entity_create`, `entity_update` |
| revision | `EntityStore::update` |
| legacy object ownership | `update_object`, `delete_object` |

A rejected mutation is logged. There is no per-entity rejection packet; the
client observes that the entity did not appear or change.

## 2. Mod manifest

`MOD_MANIFEST` is sent before `ATTACH_TO_GAME`. The server:

1. parses and validates the payload;
2. recomputes the aggregate hash;
3. if `game_id == 0`, accepts it and stores it on the client;
4. if `game_id != 0`, compares it with the game's frozen manifest;
5. rejects a client that is already in a game.

The manifest structure is:

```rust
pub struct ModEntry {
    pub name: String,
    pub version: String,
    pub content_hash: u64,
    pub flags: u8,
}

pub struct ModManifest {
    pub game_id: u32,
    pub hash: u64,
    pub entries: Vec<ModEntry>,
}
```

Entries are sorted by `(name, version)` before hashing. The aggregate hash is
FNV-1a over:

```text
name length + name bytes
version length + version bytes
content_hash (u64 LE)
flags (u8)
```

The per-mod `content_hash` is computed by the client over the actual mod
directory: name, entry path, version, sorted dependencies and every regular
file (relative path, size, bytes). The server treats it as opaque but compares
it.

A new game freezes the first client's manifest. A later client with a different
manifest is rejected with `AttachToGameError::ModManifestMismatch`.

`MOD_MANIFEST_ACK`:

```text
status: 1 accepted / 2 rejected
game_id: u32
expected_hash: u64
reason: 0 none, 1 unknown game, 2 mismatch, 3 in game, 4 malformed
```

## 3. Entity type registry

`ENTITY_TYPES` is also sent before attach. The registry contains every non-base
scripted type that can be replicated.

```rust
pub struct EntityType {
    pub name: String,
    pub version: u16,
    pub flags: u8,
    pub content_hash: u64,
    pub state_schema: Vec<EntityFieldSchema>,
}

pub struct EntityFieldSchema {
    pub name: String,
    pub field_type: EntityFieldType, // Int, Bool, Text
    pub min_value: i64,
    pub max_value: i64,
    pub max_text: u16,
    pub required: bool,
    pub opaque: bool,
}
```

`EntityTypeRegistry::seal`:

- caps types at 256;
- validates names (non-empty, at most 96 bytes, no NUL);
- caps schema fields at 64;
- validates field names and uniqueness;
- validates text limits (`1..256`);
- validates `min <= max`;
- sorts types by name;
- assigns symbols `0..n` in sorted order;
- rejects duplicate names.

The registry hash is FNV-1a over the sorted types:

```text
type count
for each type:
  name, version, flags, content_hash
  schema count
  for each field:
    name, type tag, min, max, max_text, flags
```

The server compares the whole registry, including the schema and content hash.
A changed type definition with the same name/version is still a mismatch.

`ENTITY_TYPES_ACK`:

```text
status: 1 accepted / 2 rejected
count: u16
hash: u64
```

A new game freezes the first client's registry. A later client with a different
registry is rejected with `AttachToGameError::EntityTypeMismatch`.

## 4. Typed game config and authority

`SET_GAME_DATA` carries the legacy config plus an optional typed config:

```rust
pub struct GameConfig {
    pub mode_name: String,
    pub mode_version: u16,
    pub rng_seed: u64,
    pub rules_hash: u64,
    pub fields: Vec<GameConfigField>,
}

pub struct GameConfigField {
    pub name: String,
    pub value: FieldValue, // Int(i64), Bool(bool), Text(String)
}
```

The server:

- parses the typed payload and validates its declared FNV hash;
- sorts fields by name and recomputes the hash;
- rejects trailing bytes, too many fields, too-long names/text and unsupported
  versions;
- parses the reserved authority fields;
- stores the config once per game;
- records the configuring client as `host_client_id`.

### 4.1 Reserved authority fields

| Field | Meaning |
| --- | --- |
| `authority` | default policy: `self`, `host` or `shared` |
| `authority.role_field` | state field that carries the role; default `role` |
| `authority.<role>.create` | create policy for a role |
| `authority.<role>.update` | update policy for a role |
| `authority.<role>.delete` | delete policy for a role |

Rules:

- the default is `self` when no `authority` field is present;
- a role without an explicit rule uses the default;
- role names must be identifiers (`A-Z a-z 0-9 _`), at most 32 bytes;
- operations are exactly `create`, `update`, `delete`;
- values must be text and exactly `self`, `host` or `shared`;
- malformed fields reject the typed config.

The server does not interpret other fields. They are stored and served to
clients.

### 4.2 Authority semantics

```rust
pub enum Authority {
    SelfOnly, // create: anyone; update/delete: owner only
    Host,     // only the configuring client
    Shared,   // anyone in the game
}
```

`Game::authorize_entity`:

```rust
match authority {
    Authority::Host => self.host_client_id == Some(client_id),
    Authority::SelfOnly => operation == EntityOperation::Create || owner == bind,
    Authority::Shared => true,
}
```

For update, the handler checks **both** the stored role and the incoming role:

```rust
for role in [&stored_role, &new_role] {
    if !game.authorize_entity(client_id, bind, Update, role, owner) {
        return Err(NotAuthoritative);
    }
}
```

This prevents a client from rewriting the role field to escape a host-only
policy. Delete checks the stored role. Create checks the incoming role and
ignores `owner` because the creator becomes the owner.

## 5. Entity store

`EntityStore` is a server-owned map:

```rust
pub struct EntityId {
    pub index: u32,
    pub generation: u16,
}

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
    pub client_seq: u32, // not sent over the wire
}
```

### 5.1 Ids and generations

- `index` is allocated from a free list or a monotonically increasing counter.
- `generation` starts at 1 and increments when an index is reused after delete.
- The wire id is `(generation << 32) | index`.
- A deleted id never becomes valid again; a reused index gets a new generation.
- The server caps live entities at 4096.

### 5.2 Create

`EntityStore::create`:

1. checks the live entity cap;
2. looks up the type symbol and version;
3. validates state against the schema;
4. validates `visibility` and `team`;
5. allocates an id;
6. stores the record with `revision = 1`;
7. appends a `Create` event.

`create_sequenced` adds idempotency:

- if `(owner, client_seq)` is already mapped to a live entity, return it;
- otherwise create and remember the mapping;
- delete removes the mapping, so a later create with the same sequence can
  create a new record.

A rejected create never consumes a client sequence, because the mapping is
written only after a successful create.

### 5.3 Update

`EntityStore::update`:

1. finds the entity;
2. requires `revision == stored.revision`;
3. validates state and visibility;
4. replaces position/radius/state;
5. increments the revision (saturating);
6. appends an `Update` event.

A rejected update leaves the revision unchanged.

The server expects the full state. The C++ client bridge merges partial Lua
updates into the stored state before sending, so a Lua `update({ state = {
hold_ms = 1 } })` becomes a full record on the wire.

### 5.4 Delete

`EntityStore::delete`:

1. removes the entity;
2. removes its `(owner, client_seq)` mapping;
3. increments the index generation;
4. pushes the index onto the free list;
5. appends a `Delete` event with the removed record.

### 5.5 State validation

`validate_state`:

- caps fields at 64;
- rejects empty/too-long/duplicate/NUL field names;
- if the type has no schema, accepts the legacy generic limits;
- otherwise every field must be declared;
- the value type must match the schema;
- non-opaque integers must be in `[min, max]`;
- non-opaque text must be at most `max_text` bytes;
- every `required` field must be present.

`validate_visibility`:

- `visibility` must be text and one of `world`, `owner`, `team`, `global`;
- `team` must be an integer `0..31`.

A type with an empty schema keeps the legacy behavior. This is why a mod can
replicate a type before it declares a schema, but a declared schema is strict.

### 5.6 Event log and replay

Every successful create/update/delete appends:

```rust
pub struct EntityEvent {
    pub seq: u64,
    pub kind: EntityEventKind, // Create, Update, Delete
    pub entity: ModEntity,
}
```

The store keeps:

- `event_hash` — rolling FNV over canonical events;
- `next_event_seq`;
- `events` — retained window;
- `retained_base` — compact base after compaction;
- `dropped_events`.

When the retained window exceeds 4096 events, the oldest half is folded into a
compact base snapshot. `replay` rebuilds from a full log; `replay_retained`
rebuilds from the base plus the retained window. `hash_events` detects a
divergent stream.

The log is not exposed on the wire. It is a diagnostic/replay foundation; a
wire-level replay client is future work.

## 6. Relay handlers

### 6.1 Create

`entity_create`:

1. parses the request;
2. requires the player to be in a game and a world;
3. requires the sealed type registry;
4. reads the role from the incoming state;
5. rejects a world mismatch unless the client is the host and the role's create
   authority is `Host` (cross-world stage preparation);
6. checks create authority;
7. calls `create_sequenced`;
8. serializes the stored record;
9. sends `ENTITY_CREATED` to every visible player, including the sender.

### 6.2 Update

`entity_update`:

1. parses the request;
2. requires the player to be in a game and a world;
3. finds the stored entity;
4. reads the stored and incoming roles;
5. rejects a world-visibility entity outside the player's world;
6. checks update authority for both roles;
7. calls `EntityStore::update`;
8. sends `ENTITY_UPDATED` to every visible player, including the sender.

Owner/team/global entities can be updated across worlds. Delete has no world
check.

### 6.3 Delete

`entity_delete`:

1. parses the id;
2. requires the player to be in a game and a world;
3. finds the stored entity;
4. reads the stored role;
5. checks delete authority;
6. removes the entity;
7. sends `ENTITY_REMOVED` (`u64 id`) to every visible player, including the
   sender.

### 6.4 Snapshot

When a client enters a world and supports entities, `SET_WORLD` sends one
`ENTITY_SNAPSHOT` per visible record:

- `world` entities whose `world` equals the requested world;
- `owner`/`team`/`global` entities visible to the joining station, regardless
  of world.

The snapshot is sent after `WORLD_SNAPSHOT_END` and is not wrapped in the legacy
snapshot begin/end pair. The client treats a snapshot record as
`entity_created`.

## 7. Visibility

`ModEntity::visibility()` reads the `visibility` state field:

| Value | Filter |
| --- | --- |
| `world` (default) | players in `entity.world` |
| `owner` | `entity.owner == viewer_bind` |
| `team` | viewer team == explicit `team` or owner's body color |
| `global` | all players |

`Game::team_of(bind)` uses the player body color. If a player has no body, the
team is `0`.

`Game::entity_visible_to(entity, viewer_bind)`:

```rust
match entity.visibility() {
    Visibility::World => true, // world filtering is done by the caller
    Visibility::Owner => entity.owner == viewer_bind,
    Visibility::Team => {
        let team = entity.team().unwrap_or_else(|| team_of(entity.owner));
        team_of(viewer_bind) == team
    }
    Visibility::Global => true,
}
```

`Server::notify_world_entity`:

- for `world`, selects players in `entity.world`;
- for the other values, starts from all players in the game;
- filters by `entity_visible_to`;
- sends the packet.

The server never sends an entity to a player outside the game. World filtering
is separate from authority; a player may be authorized to update an entity but
still not see it if visibility excludes them.

## 8. Host migration and cleanup

### 8.1 Host replacement

`Game::replace_host(departed)`:

- returns `None` if the departing client is not the host;
- picks the first remaining player with a world;
- falls back to the first remaining player in join order;
- updates `host_client_id`;
- returns `(new_client_id, new_bind)`.

`close_socket` broadcasts `HOST_CHANGED` with the new bind. The client uses it
to set `network_game_is_host`; the Lua mode sees `ctx.host == true` and runs
`on_host_start`.

### 8.2 Entity cleanup

On a full disconnect (`close_socket`):

1. `leave_world` clears legacy objects;
2. the player is removed;
3. the host is replaced if needed;
4. `EntityStore::owned_by(player_bind)` is filtered by the declared delete
   authority:
   - only roles whose delete authority is `SelfOnly` are removed;
   - host/shared entities survive;
5. `ENTITY_REMOVED` is sent to visible remaining players for each removed
   record;
6. the game is removed if no players remain.

This is why a checkpoint created by the host survives a host change, while a
player's self-owned progress record is cleaned up.

### 8.3 Restore

A reconnect within the 60-second TTL uses `RESTORE_CONNECTION`:

- manifest must match;
- player is found by bind id;
- `client_id` is moved;
- `disconnected_until` is cleared;
- `host_client_id` follows the player;
- old client row is removed.

No entity cleanup happens during the restore window.

## 9. Errors

| Error | Meaning |
| --- | --- |
| `NotInGame` | client has no game |
| `NoTypes` | game has no sealed registry |
| `NoWorld` | client has no world |
| `WrongWorld` | entity world differs from player world |
| `UnknownType` | type symbol is not in the registry |
| `TypeVersion` | type version mismatch |
| `UnknownEntity` | id does not exist (or revision mismatch) |
| `Full` | 4096 live entities reached |
| `TooManyFields` | state has more than 64 fields |
| `DuplicateField` | duplicate/empty/too-long field name |
| `UnknownField` | field not declared by the schema |
| `FieldTypeMismatch` | value type differs from schema |
| `FieldOutOfRange` | integer outside `[min, max]` |
| `FieldTextTooLong` | text longer than `max_text` |
| `MissingRequiredField` | required field absent |
| `InvalidVisibility` | visibility is not world/owner/team/global |
| `InvalidTeam` | team is not `0..31` |
| `NotAuthoritative` | role policy rejects the operation |

The server logs the error. Entity handlers do not send a rejection packet.

## 10. Limits

| Limit | Value |
| --- | --- |
| Manifest entries | 64 |
| Manifest name / version | 96 / 32 bytes |
| Entity types | 256 |
| Entity type name | 96 bytes |
| Schema fields | 64 |
| State fields | 64 |
| Field name | 96 bytes |
| Field text | 256 bytes |
| Live entities | 4096 |
| Retained events | 4096 |
| Typed config fields | 64 |
| Config name / text | 64 / 256 bytes |
| Authority role | 32 bytes |

## 11. Tests

Server unit tests cover:

- manifest round-trip, order-independent hash, tampered hash, truncated and
  trailing payloads;
- type registry sealing, sorted symbols, content hash changes;
- typed config round-trip, tampered hash, trailing bytes, authority parsing;
- idempotent creates, revision checks, generation reuse;
- schema validation (required, type, range, text, unknown, duplicate);
- authority enforcement (host/self/shared, cross-world, role rewrite);
- visibility filtering (owner/world/team/global);
- host replacement and self-owned cleanup;
- event log hash, replay and compaction;
- a two-client snake acceptance test.

See [testing.md](testing.md).
