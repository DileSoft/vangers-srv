# Mod objects and relay policy

Russian version: [ru/mod-entities.md](ru/mod-entities.md).

This document describes the server-side mod layer: how a client proves which
mods it has, how object types are frozen, how the relay validates properties,
how slot `access` and visibility are enforced, and how objects survive a host
change.

The client-facing Lua API is documented in the Vangers repository at
`docs/scripting/network-mods.md`.

## 1. Trust model

The server never loads mod files and never runs Lua or TOML. It trusts a client
only within a frozen contract:

- the `VANGERS-MODS/2` manifest declared before attach;
- the `VANGERS-OBJECTS/4` object type registry declared before attach;
- the `VANGERS-GAMECONFIG/4` typed config declared by the configuring host;
- the property schema carried by the type registry;
- the slot `access` policy carried by the typed config.

Everything else is checked at mutation time:

| Check | Where |
| --- | --- |
| capability tokens | `server_time_query`, `mod_manifest`, `entity_types`, `attach_to_game`, `restore_connection` |
| manifest content | `attach_to_game`, `restore_connection` |
| object type registry content | `attach_to_game`, `restore_connection` |
| type symbol/version/content hash | `EntityTypeRegistry::seal`, `EntityStore::create` |
| property schema and limits | `validate_properties` |
| visibility/team values | codec object metadata |
| slot access | `GameConfig::allows` / `Game::authorize_entity` |
| world scope | `entity_create`, `entity_update` |
| revision | `EntityStore::update` |
| legacy object ownership | `update_object`, `delete_object` |

A rejected object mutation produces `OBJECT_REJECTED` for the caller and is
logged. It never changes the stored revision.

## 2. Mod manifest (`VANGERS-MODS/2`)

`MOD_MANIFEST` is sent before `ATTACH_TO_GAME`. The server:

1. parses and validates the payload (`version = 2`);
2. recomputes the aggregate `manifest_hash`;
3. if `game_id == 0`, accepts it and stores it on the client;
4. if `game_id != 0`, compares it with the game's frozen manifest and logs the
   first differing mod/field;
5. rejects a client that is already in a game.

```rust
pub struct ModEntry {
    pub name: String,
    pub version: String,
    pub package_hash: u64,
    pub flags: u8,
    pub requires: Vec<String>,
    pub dependencies: Vec<ModDependency>,
}

pub struct ModDependency {
    pub name: String,
    pub op: String,       // empty = any version
    pub version: String,
}

pub struct ModManifest {
    pub game_id: u32,
    pub hash: u64,
    pub entries: Vec<ModEntry>,
}
```

Entries are sorted by `(name, version)`, `requires` is sorted, dependencies
are sorted by `(name, op, version)`. A dependency contributes `name` when `op`
is empty, otherwise `name op version`. The aggregate hash is FNV-1a over
`name`, `version`, `package_hash`, `flags`, requires list and dependency list.

A new game freezes the first client's manifest. A later client with a
different manifest gets `AttachToGameError::ModManifestMismatch` naming the
mod and changed field.

`MOD_MANIFEST_ACK` (14 bytes): `u8 status, u32 game_id, u64 expected_hash,
u8 reason` (0 none, 1 unknown game, 2 mismatch, 3 in game, 4 malformed).

## 3. Object type registry (`VANGERS-OBJECTS/4`)

`ENTITY_TYPES` is sent before attach. Its payload is `u32 game_id` followed by
the sealed registry:

```text
u16 type_count
for each type sorted by name:
  string name
  u16 version
  u8 visible_to (1 same_world, 2 owner, 3 team, 4 everyone)
  u8 has_team; u8 team (only when has_team = 1)
  u16 property_count
    string name
    u8 type (1 int, 2 bool, 3 text)
    u8 has_min; i64 min       (only for int)
    u8 has_max; i64 max       (only for int)
    u8 has_max_text; u16 max_text (only for text)
    u8 required
    u8 opaque
  u64 content_hash
```

`EntityTypeRegistry::seal`:

- caps types at 256, properties at 64 per type;
- validates names (non-empty, at most 96 bytes, no NUL);
- validates property names/uniqueness, types, text limits (`1..256`) and
  `min <= max`;
- computes and verifies each type's `content_hash` (FNV-1a over the normalized
  record without the hash);
- sorts types and properties by name and assigns symbols `0..n` in sorted
  order;
- rejects duplicate type names.

The aggregate registry hash is FNV-1a over the sorted types including their
`content_hash`, schema and visibility/team. `ENTITY_TYPES_ACK` (11 bytes)
returns `status`, `count` and `hash`. A new game freezes the registry; a later
client with changed types/schema/content hash is rejected with a diagnostic
naming the object type and property.

## 4. Game config and access (`VANGERS-GAMECONFIG/4`)

`SET_GAME_DATA` carries the legacy config plus an optional typed `/4` config
when the client advertised `VANGERS-GAMECONFIG/4`. If the client sends only the
legacy block, the server synthesizes the `/4` config from `ServerData` (base
mode settings, empty slots/access, zero mod hashes).

```rust
pub struct GameConfig {
    pub mode_name: String,
    pub mode_version: u16,
    pub slots: Vec<GameConfigSlot>,          // { slot, object_name }
    pub access: Vec<GameConfigAccess>,       // { slot, create, update, delete }
    pub default_access: Access,
    pub settings_schema: Vec<GameConfigSettingSchema>,
    pub settings_values: Vec<GameConfigSettingValue>,
    pub mod_schema_hash: u64,
    pub behavior_hash: u64,
    pub rules_hash: u64,                     // derived, not on the wire
}
```

`Access` values are `owner` (1), `host` (2) and `everyone` (3). The server
interprets only `slots`, `access` and `default_access`; settings and hashes
are validated, stored and served. Reserved `authority.*` fields and
`mode_schema_hash` do not exist in `/4`. The server validates slot/access
references, sorted normal form, setting schema/value pairing, ranges and text
limits, and reports the setting or slot name in errors.

### 4.1 Access semantics

| Access | Create | Update | Delete |
| --- | --- | --- | --- |
| `owner` | any player; creator is owner | owner | owner |
| `host` | host | host | host |
| `everyone` | any player | any player | any player |

- A type not declared in any slot (side mod) uses `default_access`.
- `owner`/`team`/`everyone` objects may be updated across worlds; a
  `same_world` object can only be updated by a player in that world.
- Delete does not check the world.
- The object type cannot change on update, so slot/access cannot be bypassed
  by rewriting object fields.

The configuring client becomes `host_client_id`. A guest's create/update/delete
of a host-access object is rejected with `not_authorized`.

## 5. Object store

```rust
pub struct ModEntity {
    pub id: EntityId,           // (generation << 32) | index
    pub type_symbol: u16,
    pub type_version: u16,
    pub owner: u8,              // station / player bind id
    pub world: u16,
    pub x: i32,
    pub y: i32,
    pub radius: i16,
    pub revision: u32,
    pub visible_to: Visibility, // SameWorld/Owner/Team/Everyone
    pub team: Option<u8>,
    pub properties: Vec<GameConfigField>,
    pub client_seq: u32,        // idempotency metadata, not in record wire
}
```

- `index` is allocated from a free list or monotonically; `generation` starts
  at 1 and increments when an index is reused after delete.
- Live objects are capped at 4096.
- `create_sequenced` is idempotent by `(owner, client_seq)`: a retry returns
  the existing live object and re-emits `ENTITY_CREATED`. A rejected create
  does not consume the sequence.
- `update` requires `revision == stored.revision` (`stale_revision`
  otherwise), validates properties, updates top-level metadata and bumps the
  revision on success.
- `delete` removes the object and its sequence mapping, bumps generation and
  logs a delete event.

### 5.1 Property validation

`validate_properties`:

- caps properties at 64;
- rejects empty/too-long/NUL/duplicate names;
- if the type has no schema, accepts untyped property names with generic
  limits;
- otherwise every property must be declared by the type;
- type tag must match (`int`/`bool`/`text`; bool values must be 0/1);
- non-opaque int must be in `[min, max]`; non-opaque text length must be at
  most `max_text`;
- every `required` property must be present.

Errors map to `property_violation`, `unknown_object_type` or `limit_exceeded`
(when the store or property list exceeds limits).

### 5.2 Event log and replay

Every applied create/update/delete appends an event with the full object
(including visibility/team/properties). The store keeps a bounded retained
window (4096) with compact base folding, a rolling event hash and replay
helpers for diagnostics/tests.

## 6. Relay handlers

### 6.1 Create

`entity_create` checks capability/game/world/symbol/version, applies
cross-world host rule, checks slot create access, validates properties and
calls `create_sequenced`. On success `ENTITY_CREATED` payload is
`u32 client_seq + full record`; it is sent to every visible player including
the creator. Failures return `OBJECT_REJECTED` operation 1 with the create
`client_seq`.

### 6.2 Update

`entity_update` checks object existence, revision, `same_world` world scope and
access for the stored type, validates properties and bumps revision. Success
sends `ENTITY_UPDATED`; failures return `OBJECT_REJECTED` operation 2 with
`object_id`.

### 6.3 Delete

`entity_delete` checks object existence and stored type delete access (no world
check). Success sends `ENTITY_REMOVED` with `u64 id`; failures return
`OBJECT_REJECTED` operation 3.

### 6.4 Snapshot

`SET_WORLD` sends one `ENTITY_SNAPSHOT` per visible object when the client
supports `VANGERS-OBJECTS/4`:

- `same_world` objects whose world equals the requested world;
- `owner`/`team`/`everyone` objects visible to the joining station regardless
  of world.

Snapshots are sent after `WORLD_SNAPSHOT_END`. The new host also receives
visible snapshots after `HOST_CHANGED`.

## 7. Visibility

Top-level `visible_to` controls relay filtering; `team` is optional.

| Value | Recipients | World |
| --- | --- | --- |
| `same_world` (default) | players in the object's world | current |
| `owner` | owner station | across worlds |
| `team` | explicit team or owner's body color | across worlds |
| `everyone` | all players in the game | across worlds |

`Game::entity_visible_to` implements this for broadcast and snapshot; the
server never sends an object to a viewer that fails the filter. A type's
declared `visible_to`/`team` is registry metadata; each object record carries
its own top-level values.

## 8. Host migration and cleanup

- The host is the client that configured the game (`SET_GAME_DATA`), not the
  first player and not the TCP listener.
- On TCP disconnect the player stays for a 60-second restore window.
- `RESTORE_CONNECTION` checks capabilities, manifest and object registry,
  rebinds the player by station id, clears the deadline and moves the host
  role to the new client id if the player was host.
- When the restore window expires or `CLOSE_SOCKET` is sent, `replace_host`
  picks the first remaining player in a world (fallback: join order), broadcasts
  `HOST_CHANGED` and sends visible `ENTITY_SNAPSHOT` records to the new host.
- On leaving, owned objects whose slot delete access is `owner` are removed;
  `host`/`everyone` objects survive host migration. `ENTITY_REMOVED` is sent
  to visible remaining players.
- Leaving only the current world does not change the host.

Durable state is expected to live in replicated objects, not Lua locals.

## 9. Limits

| Limit | Value |
| --- | --- |
| Manifest entries | 64 |
| Manifest name / version | 96 / 32 bytes |
| Manifest requires / dependencies | 64 / 64 |
| Dependency op / version | 8 / 32 bytes |
| Object types | 256 |
| Type name | 96 bytes |
| Registry bytes | 32767 |
| Schema properties per type | 64 |
| Object properties | 64 |
| Property name / text | 96 / 256 bytes |
| Live objects | 4096 |
| Retained events | 4096 |
| Config slots / access | 64 / 64 |
| Config settings | 64 |
| Config name / text | 64 / 256 bytes |

## 10. Tests

Server unit tests cover manifest v2 cross-language golden hash/bytes, object
registry v4 cross-language golden hash/bytes, content hash validation, game
config v4 golden hashes/access matrix, object validation/access/visibility
matrix, rejection codes, idempotent create, stale revision, host migration
with snapshot, restore/reconnect and a two-client snake acceptance test.
