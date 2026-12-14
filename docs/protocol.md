# Protocol reference

Russian version: [ru/protocol.md](ru/protocol.md).

This document describes the protocol currently implemented by `vangers-srv`.
It is protocol 6 with additive, capability-gated extensions. The base game
client and the modded client use the same handshake and the same packet
framing.

All multi-byte integers are little-endian. A "string" is either a NUL-terminated
C-string (legacy text) or a length-prefixed UTF-8 string (typed extension);
the exact form is stated per payload.

## 1. Packet framing

```text
i16 event_size   // 1 + data.len()
u8  action
u8  data[event_size - 1]
```

`event_size` includes the action byte, not the two size bytes. The maximum
accepted read buffer is `i16::MAX` bytes. The server reads a stream, splits it
into packets and dispatches each `action`.

The action byte is the protocol action id. Unknown ids are logged as
`UNKNOWN` and are not dispatched. A packet with a declared size that does not
match the received bytes is logged; the declared size is kept for parsing.

## 2. Handshake

```text
client -> "Vivat Sicher, Rock'n'Roll forever!!!" 0x00 version
server -> "Enter, my son, please..." 0x00 version
```

- The current version is `6`.
- A client that sends another version receives a response with version `6` and
  is disconnected.
- The handshake is not framed with `event_size`; it is a raw byte exchange.
- `TCP_NODELAY` is enabled on the accepted socket.

## 3. Capability probe

Immediately after the handshake the client sends:

```text
SERVER_TIME_QUERY (0x89)
body: comma-separated capability tokens
```

The current client sends:

```text
VANGERS-MODS/2,VANGERS-OBJECTS/4,VANGERS-GAMECONFIG/4
```

The server replies with:

```text
SERVER_TIME (0xC6)
body: u32 server_uptime * 256, followed by the recognised tokens
```

Each token is appended only if the exact string is present in the request and
the client is **not yet in a game**. Recognised tokens:

| Token | Client flag |
| --- | --- |
| `VANGERS-UTF8/1` | `unicode_text` |
| `VANGERS-MODS/2` | `supports_mods` |
| `VANGERS-OBJECTS/4` | `supports_objects` |
| `VANGERS-GAMECONFIG/4` | `supports_game_config` |

The client checks for the token substring in the extra bytes. A client with
mods loaded refuses to connect if the server does not echo the corresponding
capability. Older `/1`, `/3` and `/3` capability strings are not recognised.

Capabilities are latched once. A client already attached to a game cannot
enable a new extension by sending another probe. Attaching to a game with
non-empty manifest, object types or mod game config requires the matching new
capabilities; a client that never negotiated them is rejected with a
capability-missing error.

## 4. Action catalog

### 4.1 Client requests

| Id | Action | Purpose |
| --- | --- | --- |
| `0x81` | `GAMES_LIST_QUERY` | list configured games |
| `0x82` | `TOP_LIST_QUERY` | top-10 ratings for a mode byte |
| `0x83` | `ATTACH_TO_GAME` | create (`game_id = 0`) or join a game |
| `0x84` | `RESTORE_CONNECTION` | restore a player after a reconnect |
| `0x86` | `CLOSE_SOCKET` | leave the game and finish the player |
| `0x88` | `REGISTER_NAME` | set player name/password |
| `0x89` | `SERVER_TIME_QUERY` | clock + capability probe |
| `0x8B` | `SET_WORLD` | enter a world |
| `0x8C` | `LEAVE_WORLD` | leave the current world |
| `0x8D` | `SET_POSITION` | update the player's coarse position |
| `0x91` | `TOTAL_PLAYERS_DATA_QUERY` | full player list |
| `0x92` | `SET_GAME_DATA` | configure the game |
| `0x93` | `GET_GAME_DATA` | read the legacy game config |
| `0x94` | `SET_PLAYER_DATA` | update the player body |
| `0x95` | `DIRECT_SENDING` | chat to a mask |
| `0x96` | `ITEM_TRANSFER` | atomic item pickup/drop |
| `0x97` | `MOD_MANIFEST` | pre-attach mod manifest |
| `0x98` | `GAME_CONFIG_QUERY` | read the typed game config |
| `0x99` | `ENTITY_TYPES` | pre-attach entity type registry |
| `0x9A` | `ENTITY_CREATE` | create a replicated entity |
| `0x9B` | `ENTITY_UPDATE` | update a replicated entity |
| `0x9C` | `ENTITY_DELETE` | delete a replicated entity |
| `0x02` | `CREATE_OBJECT` | legacy object create |
| `0x08` | `UPDATE_OBJECT` | legacy object update |
| `0x04` | `DELETE_OBJECT` | legacy object delete |

### 4.2 Server responses and relays

| Id | Action | Purpose |
| --- | --- | --- |
| `0xC1` | `GAMES_LIST_RESPONSE` | game list |
| `0xC2` | `TOP_LIST_RESPONSE` | top-10 list |
| `0xC3` | `ATTACH_TO_GAME_RESPONSE` | game id, configured flag, birth time, station, id offsets |
| `0xC4` | `RESTORE_CONNECTION_RESPONSE` | `1` restored / `0` not |
| `0xC6` | `SERVER_TIME` | clock + capability echo |
| `0xC7` | `SERVER_TIME_RESPONSE` | legacy clock response |
| `0xC8` | `SET_WORLD_RESPONSE` | world id + `1` if created / `0` |
| `0xCC` | `TOTAL_LIST_OF_PLAYERS_DATA` | full player list |
| `0xCD` | `GAME_DATA_RESPONSE` | legacy game config |
| `0xCE` | `DIRECT_RECEIVING` | chat message |
| `0xCF` | `PLAYERS_POSITION` | player position |
| `0xD1` | `PLAYERS_WORLD` | player world change |
| `0xD2` | `PLAYERS_STATUS` | player status change |
| `0xD3` | `PLAYERS_DATA` | player body update |
| `0xD4` | `PLAYERS_RATING` | rating (not currently dispatched) |
| `0xD5` | `PLAYERS_NAME` | name update |
| `0xD6` | `WORLD_SNAPSHOT_BEGIN` | snapshot start |
| `0xD7` | `WORLD_SNAPSHOT_END` | snapshot end |
| `0xD8` | `ITEM_STATE` | item state after transfer |
| `0xD9` | `ITEM_REMOVED` | item removed |
| `0xDA` | `MOD_MANIFEST_ACK` | manifest accepted/rejected |
| `0xDB` | `GAME_CONFIG_RESPONSE` | typed game config |
| `0xDC` | `ENTITY_TYPES_ACK` | object type registry accepted/rejected |
| `0xDD` | `ENTITY_CREATED` | `u32 client_seq` + full object record |
| `0xDE` | `ENTITY_UPDATED` | full object record |
| `0xDF` | `ENTITY_REMOVED` | object id (8 bytes) |
| `0xE0` | `ENTITY_SNAPSHOT` | full object record during world entry/host migration |
| `0xE3` | `Z_TIME_RESPONSE` | server Unix time (zmod) |
| `0xE6` | `HOST_CHANGED` | new host station (1 byte) |
| `0xE7` | `OBJECT_REJECTED` | create/update/delete rejection with code and message |

## 5. Game negotiation

### 5.1 Attach

`ATTACH_TO_GAME` body: `i32 game_id`.

- `0` creates a new game with a server-assigned id and freezes the caller's
  manifest and entity type registry into it.
- Non-zero joins an existing game.

Checks for a join:

- the game exists;
- the client negotiated the capabilities required by the game content;
- the client's manifest content equals the frozen manifest (mismatch errors
  name the differing mod and field);
- the client's object type registry equals the frozen registry (mismatch
  errors name the differing object type and property);
- a free player slot exists (`1..30`).

On success:

```text
ATTACH_TO_GAME_RESPONSE:
  u32 game_id
  u8  configured (0/1)
  u32 game_birth_time (server uptime seconds)
  u8  station / player_id
  u16 object_id_offsets[16]
```

Then the server sends `Z_TIME_RESPONSE` (Unix seconds) and replays all global
legacy vanjects as `UPDATE_OBJECT`.

The player is not in a world yet. `SET_WORLD` follows.

### 5.2 Restore

`RESTORE_CONNECTION` body: `u32 game_id, u8 player_id`.

- The client must have the required capabilities.
- The manifest and object type registry must match the game; a mismatch is
  logged with the differing mod/object type and returns `0`.
- The player is found by bind id.
- The player is moved to the new client id, the disconnect deadline is cleared
  and the host role follows the player.
- The old client row is removed.

Response body: one byte, `1` restored or `0` not.

### 5.3 Game list

`GAMES_LIST_QUERY` body: empty. Response:

```text
u8 count
repeat:
  u32 game_id
  C-string "[Rust-SRV] <name>: <players> <M|V|P|R|?> <uptime>"
```

Only configured games are listed. A client without `VANGERS-MODS/2` does not
see games whose manifest is non-empty.

### 5.4 Player list

`TOTAL_PLAYERS_DATA_QUERY` returns `TOTAL_LIST_OF_PLAYERS_DATA`:

```text
u8 count
repeat:
  u8 station
  u8 status (0 initial, 1 gaming, 2 finished)
  u8 world (0 if none)
  i16 x, i16 y
  C-string name (legacy) or UTF-8 name (unicode client)
  body bytes
```

`removed_players` are appended after current players. This is also sent inside
the world snapshot.

### 5.5 Top list

`TOP_LIST_QUERY` body: `u8 mode`. Response:

```text
u8 mode
u8 count
repeat:
  C-string name
  f32 rating
```

The server aggregates current and removed players of configured games with the
same mode byte, sorts by rating descending, and truncates to 10. There is no
persistent rating storage.

## 6. Legacy game config

### 6.1 Set game data

`SET_GAME_DATA` body:

```text
C-string game_name
legacy ServerData (at least 24 bytes)
optional typed game config
```

The legacy part is 6 `i32` values followed by the mode union:

```text
i32 initial_rnd
i32 game_type
i32 initial_cash
i32 artefacts_using
i32 in_escave_time
i32 color
mode-specific i32 fields
```

Mode-specific fields:

| Type | Id | Fields |
| --- | --- | --- |
| `VAN_WAR` | 0 | nascency, team_mode, world_access, max_kills, max_time |
| `MECHOSOMA` | 1 | world, product_quantity1, product_quantity2, one_at_a_time, team_mode |
| `PASSEMBLOSS` | 2 | checkpoints_number, random_escave |
| `MIR_RAGE` | 3 | none |
| `HUNTAGE` | 4 | none |
| `MUSTODONT` | 5 | unique_mechos_name, team_mode |

The C++ client pads the legacy block to 44 bytes (the largest union member).
The server accepts the padding.

A typed config is accepted only if:

- the client advertised `VANGERS-GAMECONFIG/4`;
- the legacy block is longer than 44 bytes;
- the `/4` payload parses and validates (`slots`, `access`, `default_access`,
  setting schema/values, hashes).

A non-capable client that appends typed bytes is rejected. If the client sends
only the legacy block, the server synthesizes the `/4` config from `ServerData`
(base mode settings, empty slots/access, zero mod hashes).

`SET_GAME_DATA` can be called only once per game. The caller becomes the host
and the host role follows its player on restore. The game name and both configs
are stored.

### 6.2 Get game data

`GET_GAME_DATA` returns `GAME_DATA_RESPONSE`:

```text
C-string game_name
legacy ServerData
```

The typed config is not included here; use `GAME_CONFIG_QUERY`.

### 6.3 Typed game config query

`GAME_CONFIG_QUERY` body: empty. It requires the capability and a configured
game. Response `GAME_CONFIG_RESPONSE` body is the `VANGERS-GAMECONFIG/4`
payload:

```text
u16 format (4)
string multiplayer_mode_name
u16 multiplayer_mode_version
u16 slot_count
  string slot
  string object_name
u16 access_count
  string slot
  u8 create (1 owner, 2 host, 3 everyone)
  u8 update
  u8 delete
u8 default_access
u16 settings_schema_count
  string name
  u8 type (1 int, 2 bool, 3 text)
  i64 min
  i64 max
  u16 max_text
u16 settings_values_count
  string name
  u8 type
  i64 int_value
  string text_value
u64 mod_schema_hash
u64 behavior_hash
```

`string` is `u16 length` + UTF-8 bytes. `slots` and `access` are sorted by
`slot`; `settings_schema` and `settings_values` are sorted by `name`. The
server interprets only `slots`, `access` and `default_access` for object
access; `settings_*` and the two aggregate hashes are validated, stored and
served. `rules_hash` is derived locally by both sides and is not on the wire.

## 7. World and player flows

### 7.1 Set world

`SET_WORLD` body: `u8 world_id, i16 world_y_size`.

If the player is in a different world, the server calls `LEAVE_WORLD` first.
If the world does not exist, it creates it; if it exists with a different
`y_size`, the request is rejected.

Response: `SET_WORLD_RESPONSE` `u8 world_id, u8 created`.

Then the server sends to the caller:

- `PLAYERS_STATUS` if the status changed to `GAMING`;
- `WORLD_SNAPSHOT_BEGIN`;
- `TOTAL_LIST_OF_PLAYERS_DATA`;
- legacy object replay (`UPDATE_OBJECT` or `ITEM_STATE`);
- `WORLD_SNAPSHOT_END`;
- `ENTITY_SNAPSHOT` for visible mod entities (if supported).

The rest of the game receives `PLAYERS_WORLD` `u8 station, u8 world`.

Legacy snapshot order: `VANGER`, `SLOT`, `DEVICE`, `SHELL`, `STUFF`, `SENSOR`.
The joining player's own VANGER/SLOT/DEVICE/SHELL records are excluded; world
STUFF and single-byte SENSOR records are included. This ordering lets remote
equipment attach to the remote VANGER before its updates arrive.

### 7.2 Leave world

`LEAVE_WORLD` body: empty.

The server:

- clears the player's world;
- deletes the player's non-global inventory objects and private station objects;
- preserves dropped world STUFF, static sensors/TNT and items now owned by
  another player;
- sends `DELETE_OBJECT` for deleted legacy objects to the rest of the game;
- sends `PLAYERS_WORLD` `station, 0` to the rest of the game.

The leaving player does not receive a `HIDE_OBJECT` burst for every world
object; the client disables transfer after `LEAVE_WORLD`.

### 7.3 Position

`SET_POSITION` body: `i16 x, i16 y, i16 screen_y_half_size` (6 bytes).

The server stores the values on the player if the player is in a world. It does
not broadcast this packet; the legacy VANGER update carries the real position.

### 7.4 Player data

`SET_PLAYER_DATA` body: player body bytes. The server stores the body, then
broadcasts `PLAYERS_DATA` `u8 station + body` to the rest of the game. The body
layout is the legacy `Body`:

```text
u8 kills, u8 deaths, u8 color, u8 world,
u32 beebos, f32 rating, u8 car_index,
i16 data1, i16 data2, u32 birth_time, i32 net_id,
stats bytes
```

`color` is also the team key used by entity visibility.

### 7.5 Name

`REGISTER_NAME` body: `C-string name, C-string password`.

- Legacy: the name is truncated to 15 bytes + NUL and control characters are
  replaced with `*`.
- UTF-8 client: the name is single-lined and truncated to 16 characters.
- The server stores both the legacy and native name and broadcasts
  `PLAYERS_NAME` to the other players, rendered per recipient encoding.

The caller receives no direct response. `PLAYERS_NAME` body is
`u8 station + name`.

### 7.6 Chat

`DIRECT_SENDING` body:

```text
u32 mask
C-string message
```

The sender must be in a game and have a bind id. Recipients are players whose
bind mask intersects `mask`. The server sends `DIRECT_RECEIVING`
`u8 sender_station + message` to each recipient, rendered as CP866 or UTF-8
according to that recipient's capability.

Chat limit is 139 bytes. A UTF-8 message that cannot be represented in CP866
becomes `[UTF-8 message]` for legacy recipients. Control characters are
single-lined.

## 8. Legacy objects

A legacy object id encodes:

```text
[global:1][station:5][world:4][type:6][counter:16]
```

Helpers decode station, world, type, counter and flags. Types used by the
server:

| Type | Meaning |
| --- | --- |
| `GLOBAL` | global object |
| `DEVICE` | installed device |
| `SLOT` | inventory slot |
| `SHELL` | shell |
| `VANGER` | player/NPC unit |
| `STUFF` | world item |
| `SENSOR` | world sensor |
| `TNT` | static TNT |
| `TERRAIN` | terrain |

### 8.1 Create object

`CREATE_OBJECT` body: legacy vanject.

- If the id already exists, the server replays the existing record to the
  caller (and `PLAYERS_POSITION` for a VANGER) instead of creating a duplicate.
- Item creates are rejected if a paired item already exists; use
  `ITEM_TRANSFER`.
- The vanject is bound to the sender's player id.
- VANGER: the server stores the body/position and broadcasts the record to the
  same world, excluding the sender.
- Other objects: world or game broadcast depending on the global bit.

The server stores the vanject in `Game::vanjects`.

### 8.2 Update object

`UPDATE_OBJECT` body: legacy vanject update.

- The id must exist.
- A non-global object must be in the player's current world.
- A non-static object must be owned by the player.
- The server updates the stored record.
- VANGER updates use the coalescing realtime slot; other updates use the
  reliable queue.
- The update is broadcast to the world (non-global) or the game (global),
  excluding the sender.

### 8.3 Delete object

`DELETE_OBJECT` body: `i32 id, ...`.

- The id must exist and be owned by the player.
- A legacy item-transfer delete marker on an item is rejected; use
  `ITEM_TRANSFER`.
- The server removes the record and sends `ITEM_REMOVED` for items or
  `DELETE_OBJECT` for other objects to the world/game.

### 8.4 Item transfer

`ITEM_TRANSFER` body:

```text
u8 kind (1 pickup, 2 drop)
i32 old_id
i32 old_time
u8 delete_marker (must be 1)
new vanject body
```

Validation is atomic:

- kind must be 1 or 2;
- old and new types must match;
- the old/new id pair and linked item id must be consistent;
- the delete marker must be 1;
- the old item must exist and be in the player's world;
- the new item must not already exist and must be in the player's world;
- a drop requires the player to own the old item.

On success the old record is removed and the new record inserted in one step.
The server sends `ITEM_STATE` with the old id and the new record to the world.
The client uses the old id to replace its local item record.

## 9. Mod protocol payloads

### 9.1 Mod manifest (`VANGERS-MODS/2`)

`MOD_MANIFEST`:

```text
u16 version (2)
u32 game_id
u16 entry_count
u64 manifest_hash
repeat:
  string name
  string version
  u64 package_hash
  u8 flags
  u16 requires_count
  repeat: string requires
  u16 dependency_count
  repeat:
    string name
    string op
    string version
```

Entries are sorted by `(name, version)` before hashing; `requires` is sorted
and dependencies by `(name, op, version)`. A dependency is hashed as
`name` (empty `op`) or `name op version`. The aggregate `manifest_hash` is
FNV-1a over each entry's name, version, `package_hash`, flags, requires list
and dependency list.

`MOD_MANIFEST_ACK` (14 bytes):

```text
u8 status (1 accepted, 2 rejected)
u32 game_id
u64 expected_hash
u8 reason (0 none, 1 unknown game, 2 mismatch, 3 in game, 4 malformed)
```

`game_id = 0` accepts and stores the manifest on the client. A non-zero id
compares against the game's frozen manifest. A malformed payload gets a
rejected ack with reason 4. A client already in a game gets reason 3. The
server requires `VANGERS-MODS/2` capability for this request.

### 9.2 Object type registry (`VANGERS-OBJECTS/4`)

`ENTITY_TYPES` (wire action name retained for client compatibility):

```text
u32 game_id
u16 type_count
repeat:
  string name
  u16 version
  u8  visible_to (1 same_world, 2 owner, 3 team, 4 everyone)
  u8  has_team
  u8  team                    only when has_team = 1
  u16 property_count
    string name
    u8   type (1 int, 2 bool, 3 text)
    u8   has_min; i64 min     int only (has_min=1 for int, 0 otherwise)
    u8   has_max; i64 max     int only
    u8   has_max_text; u16 max_text  text only
    u8   required
    u8   opaque
  u64 content_hash
```

Types are sorted by `name`; properties are sorted by `name`. Symbol ids are
the sorted-name indices. `content_hash` is FNV-1a over the normalized
`ObjectTypeRecord` without the hash field; the server verifies it matches.
`visible_to`, `team`, properties and the hash are all compared across peers.

`ENTITY_TYPES_ACK` (11 bytes):

```text
u8 status (1 accepted, 2 rejected)
u16 count
u64 hash
```

`hash` is the aggregate FNV-1a over the sealed registry. `game_id = 0` accepts
and stores the registry on the client. A non-zero id compares it with the
game's frozen registry. A malformed payload or changed type/content hash
returns status 2.

### 9.3 Object create

`ENTITY_CREATE`:

```text
u32 client_seq
u16 type_symbol
u16 type_version
u16 world
i32 x
i32 y
i16 radius
u8  visible_to (1..4)
u8  has_team
u8  team                    only when has_team = 1
u16 property_count
repeat:
  string name
  u8 type (1 int, 2 bool, 3 text)
  i64 int_value
  string text_value
```

The server:

- requires the sender to be in a game and a world;
- requires the frozen object type registry and checks `type_symbol`,
  `type_version`;
- validates `properties` against the type schema (names, types, ranges,
  text length, required, opaque, limits);
- validates top-level `visible_to`/`team`;
- checks the active game config's slot `access` for create (side-mod types use
  `default_access`);
- allows the host to create a host-access object in another world when the
  type's create access is `Host`;
- uses idempotent `(owner, client_seq)` create.

On success it sends `ENTITY_CREATED` (`u32 client_seq` followed by the full
record) to every visible player, including the creator.

### 9.4 Object update

`ENTITY_UPDATE`:

```text
u64 id
u32 revision
i32 x
i32 y
i16 radius
u8  visible_to
u8  has_team
u8  team                    only when has_team = 1
u16 property_count
properties...
```

The server:

- requires the object to exist;
- requires `revision == stored.revision` (`stale_revision` otherwise);
- checks the stored type's update access;
- rejects a `same_world` object outside the player's world; `owner`/`team`/
  `everyone` objects can be updated across worlds;
- validates the incoming properties against the schema (the client bridge
  merges partial Lua updates into a full property list before sending);
- increments the revision on success.

On success it sends `ENTITY_UPDATED` with the full record to every visible
player, including the sender. A rejected update does not bump the revision.

### 9.5 Object delete

`ENTITY_DELETE`:

```text
u64 id
```

The server requires the object to exist and checks the stored type's delete
access; it does not check the world. On success it removes the record and
sends `ENTITY_REMOVED` (`u64 id`) to every visible player.

### 9.6 Object records

`ENTITY_UPDATED`, `ENTITY_SNAPSHOT` and the record part of `ENTITY_CREATED`
share the full object record:

```text
u64 id
u16 type_symbol
u16 type_version
u8 owner
u16 world
i32 x
i32 y
i16 radius
u32 revision
u8  visible_to
u8  has_team
u8  team                    only when has_team = 1
u16 property_count
properties...
```

`owner` is the station (player bind id), not the client id. `ENTITY_CREATED`
prepends `u32 client_seq`; the client keeps the creation pending until this
event binds the server-assigned id.

### 9.7 Object rejection

`OBJECT_REJECTED` (`0xE7`) payload:

```text
u8     operation            1 create, 2 update, 3 delete
u32    client_seq           create client sequence
u64    object_id            update/delete object id
string code                 limit 64 bytes
string message              limit 256 bytes
```

Codes include `unknown_object_type`, `property_violation`, `not_authorized`,
`stale_revision`, `object_not_found`, `limit_exceeded`. A rejected mutation
never bumps the revision.

### 9.8 Host change and snapshot

`HOST_CHANGED` body: `u8 new_host_station`.

The client compares it with its own station to update `network_game_is_host`
and call `on_host_start`. The new host is the first remaining player in a
world, falling back to join order. After `HOST_CHANGED` the server sends
`ENTITY_SNAPSHOT` records visible to the new host so it can restore durable
state from replicated objects.

## 10. Error and rejection behavior

- Ack-style actions (`MOD_MANIFEST`, `ENTITY_TYPES`, `RESTORE_CONNECTION`,
  `ATTACH_TO_GAME`) return an explicit response.
- Legacy object handlers log a warning/error and send nothing on rejection.
  The client may retry or ignore the object.
- Object create/update/delete failures send `OBJECT_REJECTED` to the caller
  with a stable code and a message naming the type/property when applicable;
  the server also logs the error.
- Malformed packets are logged and dropped.
- An unknown action is logged as `NotImplementedAction`.
- The server never closes a socket just because a gameplay action was
  rejected.

## 11. Base versus extension

A legacy client:

- performs the same handshake and `SERVER_TIME_QUERY` without capability
  tokens;
- receives plain time responses and CP866 text;
- does not send a manifest or object registry;
- can create/join games with an empty manifest, empty registry and base game
  config;
- cannot join a game with modded manifest/objects/config.

A modded client:

- advertises `VANGERS-MODS/2`, `VANGERS-OBJECTS/4` and
  `VANGERS-GAMECONFIG/4`;
- sends the manifest and object registry before attach;
- verifies the frozen manifest, registry and typed config;
- uses legacy objects for players/items and `VANGERS-OBJECTS/4` for mod
  objects.

The server never reads Lua or TOML; all mod declarations arrive over the wire.
