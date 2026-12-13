# Server architecture

Russian version: [ru/architecture.md](ru/architecture.md).

This document describes how `vangers-srv` is put together and how a packet moves
through it. The wire formats are in [protocol.md](protocol.md); the mod entity
layer is in [mod-entities.md](mod-entities.md).

## 1. Runtime model

- Rust, Tokio, one OS process.
- One TCP listener on `0.0.0.0:<port>` (default `2197`).
- One `Server` value owns all mutable game state.
- The server state is **single-threaded** from the game logic point of view:
  actions are processed one at a time in the main `select!` loop.
- Each TCP connection has a reader task and a writer task. They communicate
  with the main loop through Tokio MPSC channels.
- There is no database, no shared game-state mutex and no per-game thread.

The architecture is deliberately simple: all game mutations happen in the main
loop, so handlers can borrow `&mut Game` without locking.

```text
                 TCP accept task
                       |
                       v
 main loop  <--- mpsc<ClientID, Connection> --- reader task per client
    |                                                ^
    |                                                |
    +--- mpsc<Vec<u8>> --- writer task per client ---+
    |
    +--- notify helpers --- writer queues of selected clients
```

## 2. Startup

`main.rs`:

1. initializes `tracing_subscriber` with `RUST_LOG` (default filter is the
   crate's default; set `RUST_LOG=info` for normal operation);
2. parses `ServerConfig` with clap;
3. creates `Server::new(conf)`;
4. calls `Server::start().await`.

`ServerConfig`:

| Option | Env | Default | Meaning |
| --- | --- | --- | --- |
| `--port` | `VANGERS_PORT` | `2197` | TCP listen port |
| `--supress-log-server-time` | `VANGERS_SUPRESS_LOG_SERVER_TIME` | false | suppress `SERVER_TIME*` trace logs |
| `--supress-log-games-list-query` | `VANGERS_SUPRESS_LOG_GAMES_LIST_QUERY` | false | suppress `GAMES_LIST_QUERY` debug logs |

The misspelling `supress` is part of the current CLI/env contract.

## 3. Client lifecycle

### 3.1 Accept

The listener task accepts a `TcpStream`, creates `Client::new(stream, tx)` and
sends `Event::Add(client)` to the main loop. `Client::new`:

- assigns a random `ClientID` (`usize`);
- creates a 1000-packet outbound MPSC queue;
- enables `TCP_NODELAY` (a warning is logged if it fails);
- starts the client event loop task.

### 3.2 Handshake

The reader task first performs the protocol-6 handshake:

```text
client -> "Vivat Sicher, Rock'n'Roll forever!!!" + NUL + version byte
server -> "Enter, my son, please..." + NUL + version byte
```

Only protocol version `6` is accepted. A different version receives a response
with version `6` and is disconnected. The handshake is documented in
[protocol.md](protocol.md#2-handshake).

After authentication, the reader task reports `Connection::Authenticated(6)`,
splits the stream, starts the writer task and reads framed packets until EOF or
an I/O error.

### 3.3 Main-loop client state

`Client` keeps:

| Field | Meaning |
| --- | --- |
| `id` | random client id |
| `connection` | `Connected`, `Authenticated(protocol)`, `Disconnected`, `Updated(packet)` |
| `protocol` | negotiated protocol (currently 6) |
| `unicode_text` | `VANGERS-UTF8/1` accepted |
| `supports_mods` | `VANGERS-MODS/1` accepted |
| `supports_game_config` | `VANGERS-GAMECONFIG/3` accepted |
| `supports_entities` | `VANGERS-ENTITIES/3` accepted |
| `mod_manifest` | last accepted manifest |
| `pending_entity_types` | type registry offered before attach |
| outbound queues | reliable queue, latest server time, latest per-object updates |

Capabilities are latched only while the client is **not** in a game. The
`SERVER_TIME_QUERY` handler checks `get_game_by_clientid(client_id).is_none()`
before setting them.

## 4. Main loop

`Server::start` owns:

- `clients: Vec<Client>`;
- `games: Games` (a `HashMap<GameID, Game>`);
- `games_id_uniq: u32`;
- `uptime`.

It selects over:

| Event | Action |
| --- | --- |
| 1-second cleanup tick | `expire_disconnected_players()` |
| `Event::Add` | push a new client |
| `Event::Halt` | return (Ctrl-C/SIGTERM) |
| `Connection::Disconnected` | mark the player disconnected, remove the client row |
| `Connection::Authenticated/Connected` | update the client row |
| `Connection::Updated(packet)` | `on_update(client_id, packet)` |

`on_update` dispatches by `Action`. Each handler returns:

- `OnUpdateOk::Response(packet)` — send one response to the caller;
- `OnUpdateOk::Broadcast(packet)` — send to all clients in the game;
- `OnUpdateOk::Complete` — no direct response (the handler may have used
  `notify_*` itself);
- `OnUpdateError` — log the error. The server does **not** send a generic error
  packet; ack-style actions return their own rejection packet.

## 5. Data model

### 5.1 Game

`Game` owns:

| Field | Meaning |
| --- | --- |
| `id` | server-assigned `u32` game id |
| `name` | C-string game name |
| `players` | current players |
| `removed_players` | finished/disconnected snapshots for the results page |
| `worlds` | shared `Rc<RefCell<World>>` list |
| `birth_time` | server uptime at creation |
| `config` | legacy protocol-6 config |
| `game_config` | typed config (mode, seed, rules hash, fields) |
| `host_client_id` | configuring client |
| `authority` | parsed authority policy |
| `mod_manifest` | frozen manifest |
| `entity_types` | frozen sealed type registry |
| `mod_entities` | replicated entity store |
| `vanjects` | legacy objects by network id |

A game is created by `ATTACH_TO_GAME` with game id `0`. The first client's
manifest and entity type registry are frozen into the new game. A game is
removed when its player list becomes empty.

### 5.2 Player

`Player` owns:

- `client_id` — link to the TCP client;
- `bind` — player id `1..30` (the "station");
- `auth` — legacy/UTF-8 name and password bytes;
- `body` — legacy player body (color, kills, deaths, rating, ...);
- `world` — current `Rc<RefCell<World>>` or `None`;
- `pos`, `screen_y_half_size`;
- `status` — `INITIAL`, `GAMING`, `FINISHED`;
- `disconnected_until` — 60-second restore deadline.

`Game::attach_player` assigns the lowest free id in `1..=30`. If the game is
full, attach fails.

### 5.3 World

`World` is a small record:

```rust
pub struct World {
    pub id: u8,
    pub y_size: i16,
    pub vanjects: HashMap<i32, Vanject>,
}
```

Worlds are created lazily by `SET_WORLD`. The server does not generate terrain,
objects or sensors; clients send them.

### 5.4 Legacy vanjects

`Vanject` is the protocol-6 object record. Its `id` encodes:

```text
[global:1][station:5][world:4][type:6][counter:16]
```

Helpers in `vanject.rs` decode station, world, type, counter and flags
(global/private/player/static). The server stores vanjects in `Game::vanjects`
and routes them by world and ownership. See
[protocol.md](protocol.md#8-legacy-objects).

### 5.5 Mod entities

`Game::mod_entities` is an `EntityStore`:

- server-assigned `(index, generation)` ids;
- type symbol/version;
- owner station;
- world, x, y, radius;
- revision;
- validated state fields;
- idempotent `(owner, client_seq)` creates;
- a bounded mutation log.

The store is independent from legacy vanjects. The two channels coexist; a
modded game uses both (players, shells and items are legacy vanjects; mod
objects are entities).

## 6. Routing helpers

`Server` provides:

| Helper | Recipients |
| --- | --- |
| `notify_player(client_id, packet)` | the caller only |
| `notify_game(client_id, packet)` | all players in the game except the caller |
| `notify_all(client_id, packet)` | all players in the game, including the caller |
| `notify_world(client_id, world, packet, include_sender)` | players whose `player.world.id == world` |
| `notify_world_entity(client_id, world, entity, packet, include_sender)` | world-scoped or cross-world according to `entity.visibility()`, then filtered by `Game::entity_visible_to` |
| `notify_game_realtime_update` | game-wide `UPDATE_OBJECT` through the coalescing slot |
| `notify_world_realtime_update` | world-scoped `UPDATE_OBJECT` through the coalescing slot |

`notify_world_entity` is the mod-entity path. For `visibility = "world"` it
first selects players in `entity.world`; for `owner`, `team` and `global` it
starts from all players in the game. It then applies `entity_visible_to`:

- `world` -> true (world filtering already happened);
- `owner` -> `entity.owner == viewer_bind`;
- `team` -> same team as the owner, using the viewer's body color;
- `global` -> true.

The server never sends an entity to a player who is not in the game.

## 7. Snapshots

`SET_WORLD` builds a per-joining-player snapshot:

1. create the world if it does not exist; validate `y_size` if it does;
2. leave the previous world (which may delete player-owned objects);
3. `PLAYERS_STATUS` if the player became `GAMING`;
4. `PLAYERS_WORLD` to the rest of the game;
5. `SET_WORLD_RESPONSE` to the caller;
6. `WORLD_SNAPSHOT_BEGIN`;
7. `TOTAL_LIST_OF_PLAYERS_DATA`;
8. replay of legacy vanjects in the world, sorted by type order and id:
   `VANGER`, `SLOT`, `DEVICE`, `SHELL`, `STUFF`, `SENSOR`;
9. `WORLD_SNAPSHOT_END`;
10. if the client supports entities, `ENTITY_SNAPSHOT` for every visible entity
    (world entities of the requested world, cross-world owner/team/global
    entities).

The legacy snapshot excludes the joining player's own VANGER/SLOT/DEVICE/SHELL
records and includes world STUFF and single-byte SENSOR records. The entity
snapshot is separate and is not wrapped in the legacy begin/end pair.

## 8. Backpressure and lossy updates

Each client has a 1000-packet reliable queue. `send_reliable`:

- tries `try_send`;
- on a full queue, spawns a Tokio task that awaits capacity;
- on a closed queue, records a failure and logs a warning.

Two packet classes are coalesced instead of queued reliably:

- `SERVER_TIME` — a single latest slot;
- `UPDATE_OBJECT` for VANGER (`NID::VANGER`) — one latest packet per object id.

`Client::send_realtime_update` replaces the pending update for the same object
id and wakes the writer. `DELETE_OBJECT`/`HIDE_OBJECT` remove a pending update
for the same object before the lifecycle packet is queued. This prevents an old
position update from arriving after a delete.

`Action::is_lossy_realtime()` returns true only for `UPDATE_OBJECT` and
`SERVER_TIME`. Other packets are treated as reliable state.

The writer task prioritizes the latest server time, then the reliable queue,
then the coalesced object updates. It logs a per-client network summary when
the connection closes if any counters are non-zero.

## 9. Text negotiation

The protocol-6 text fields are CP866 C-strings. A client may offer
`VANGERS-UTF8/1` in the initial `SERVER_TIME_QUERY` body. The server echoes the
token only before the client joins a game and sets `unicode_text`.

Effects:

- `REGISTER_NAME` accepts UTF-8 and stores both a legacy and a native name;
- `PLAYERS_NAME`, player-list snapshots and chat are rendered per recipient:
  a UTF-8 client receives UTF-8, a legacy client receives CP866 or a fallback;
- chat is limited to 139 bytes; non-representable text becomes
  `[UTF-8 message]` for legacy recipients;
- names are truncated to 16 characters (UTF-8) or 16 bytes (legacy) and
  control characters are replaced.

The rest of the protocol (ids, masks, passwords, object bodies) is unchanged.

## 10. Disconnect, restore and cleanup

When a TCP connection closes:

1. the reader sends `Connection::Disconnected`;
2. the main loop calls `mark_player_disconnected`, which sets
   `disconnected_until = now + 60 s`;
3. the `Client` row is removed, but the `Player` remains in the game.

A new connection may send `RESTORE_CONNECTION` with `(game_id, player_id)`.
The server:

- checks that the new client's mod manifest matches the game;
- finds the player by bind id;
- moves the player to the new client id;
- clears `disconnected_until`;
- keeps the host role attached to the player (moves `host_client_id` to the new
  client id);
- removes the old client row;
- replies `1` on success, `0` otherwise.

Every second, `expire_disconnected_players` calls `close_socket` for players
whose deadline passed. `CLOSE_SOCKET` can also be sent explicitly.

`close_socket`:

1. calls `leave_world` (deletes player-owned inventory/private objects, clears
   the world);
2. marks the player `FINISHED` and broadcasts `PLAYERS_STATUS`;
3. stores a `RemovedPlayer` snapshot for the results page;
4. removes the player from the game;
5. if the player was the host, `replace_host` promotes the first remaining
   player in a world (fallback: first in join order) and broadcasts
   `HOST_CHANGED`;
6. removes only entities whose declared delete authority is `SelfOnly`;
7. broadcasts `ENTITY_REMOVED` for those entities to visible players;
8. removes the game if no players remain.

Host/shared entities (checkpoints, shared results, timers) survive the owner's
disconnect; self-owned progress is cleaned up.

## 11. Host model

The host is the client that configured the game with `SET_GAME_DATA`. It is not
the first player and not the TCP listener.

- `host_client_id` is stored on the game.
- Host-authority entity creates/updates/deletes are accepted only from that
  client.
- If the host disconnects, the player stays for the 60-second restore window;
  a reconnect keeps the host role.
- When the window expires (or `CLOSE_SOCKET` is sent), `replace_host` chooses a
  replacement and `HOST_CHANGED` tells the clients the new station.
- Leaving only the current world does not change the host.

The server does not run the mode; it only enforces the role policy and tells
clients who is authoritative.

## 12. Persistence and lifetime

There is no persistence:

- games, players, names, ratings, worlds, vanjects and mod entities are
  in-memory only;
- a server restart loses every game;
- `removed_players` exists only for the current process and is used by the
  results/top-list pages;
- `top_list_query` aggregates current and removed players by rating, top 10,
  but the data disappears on restart.

The only time-based state is the 60-second disconnected-player TTL.

## 13. Limits and trust boundaries

The server trusts a client with:

- its own player body/name/position;
- its own legacy vanject updates (subject to owner/world checks);
- its own mod entity intents (subject to manifest/type/config/authority/schema
  checks).

The server does not trust:

- a mod manifest that differs from the frozen one;
- an entity type registry that differs from the frozen one;
- an entity state that violates the declared schema;
- a role that violates the declared authority;
- an entity update with a stale revision;
- a legacy object update from a non-owner or another world.

Hard limits:

| Limit | Value |
| --- | --- |
| Player slots per game | 30 (`1..30`) |
| Outbound reliable queue | 1000 packets |
| Mod manifest entries | 64 |
| Entity types | 256 |
| Live entities | 4096 |
| Entity state fields | 64 |
| Entity schema fields | 64 |
| Retained entity events | 4096 |
| Typed config fields | 64 |

The entity event log is compacted in batches when it exceeds 4096 events; older
events are folded into a compact base snapshot. This is for diagnostics/replay
validation, not a client-visible history.

## 14. Known limitations

- Plain TCP, no TLS.
- Password verification is a TODO; names/passwords are stored in memory.
- No persistent ratings or accounts.
- No server-side anti-cheat beyond ownership/world/schema/authority checks.
- No server-side simulation, interpolation or rollback.
- `UPDATE_OBJECT` for VANGER and `SERVER_TIME` are lossy by design.
- A client that does not advertise the extensions cannot join a modded game.
- A client that advertises the extensions must install exactly the same mod
  files and type registry.
- The server does not validate the typed config's gameplay meaning; it only
  parses the reserved authority fields and stores/serves the rest.
