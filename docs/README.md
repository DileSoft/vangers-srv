# vangers-srv documentation

Russian version: [ru/README.md](ru/README.md).

This directory describes the current implementation of `vangers-srv`, the Rust
relay server for Vangers multiplayer. It documents what the server does today,
not a planned protocol or a future feature set.

The server is a **relay**, not a game simulator. It owns the game/player/world
registry, validates mod negotiation and replicated object properties, enforces
the declared slot access policy, filters visibility and forwards packets. It does not
run mod Lua, physics, AI, combat or win conditions.

## Documents

| Document | Contents |
| --- | --- |
| [architecture.md](architecture.md) | process model, event loop, games/players/worlds, routing, backpressure, persistence |
| [protocol.md](protocol.md) | TCP framing, handshake, capability negotiation, action catalog, payload layouts, legacy object flows |
| [mod-entities.md](mod-entities.md) | mod manifest, object type registry, typed game config, slot access, object store, visibility, host migration |
| [operations.md](operations.md) | build, run, environment, Docker, logging, limits, operational behavior |
| [testing.md](testing.md) | unit/integration/acceptance tests, UTF-8 loopback matrix, manual checklist |

Русская версия:

| Документ | Содержание |
| --- | --- |
| [ru/README.md](ru/README.md) | индекс, быстрый старт, гарантии и ограничения |
| [ru/architecture.md](ru/architecture.md) | модель процесса, event loop, игры/игроки/миры, маршрутизация, backpressure, сохранность состояния |
| [ru/protocol.md](ru/protocol.md) | TCP-фрейминг, handshake, согласование возможностей, каталог action-ов, payload-ы, legacy-объекты |
| [ru/mod-entities.md](ru/mod-entities.md) | манифест, реестр типов, типизированная конфигурация, доступ слотов, хранилище объектов, видимость, смена хоста |
| [ru/operations.md](ru/operations.md) | сборка, запуск, окружение, Docker, логи, лимиты, диагностика |
| [ru/testing.md](ru/testing.md) | unit/integration/acceptance-тесты, UTF-8 loopback-матрица, ручной чек-лист |

## Quick start

```sh
cargo build --release
./target/release/vangers-srv
```

The default port is `2197`. The server listens on `0.0.0.0:2197` and prints:

```text
Server is listening on: 0.0.0.0:2197
```

A Vangers client connects with TCP, performs the protocol-6 handshake, probes
capabilities through `SERVER_TIME_QUERY`, sends its mod manifest and object
type registry, attaches to a game, then enters a world.

## Scope and guarantees

What the server guarantees:

- one game id per configured game;
- at most 30 player slots per game (`1..30`);
- a frozen mod manifest and object type registry per game;
- a frozen `VANGERS-GAMECONFIG/4` typed game config per game;
- schema validation for replicated object properties;
- slot access enforcement for create/update/delete;
- per-viewer object visibility;
- deterministic host replacement with object snapshot when the host is removed;
- bounded object properties, event log and outbound queues;
- protocol-6 compatibility for clients that do not use the extensions.

What the server does **not** do:

- run Lua or load mod content;
- simulate movement, combat, physics or AI;
- persist games, players or ratings across restarts;
- authenticate passwords (the name/password fields are stored, but password
  verification is a TODO);
- encrypt the transport (plain TCP);
- provide server-side interpolation or rollback;
- guarantee delivery of lossy realtime updates (`UPDATE_OBJECT` for VANGER and
  `SERVER_TIME` may be coalesced).

## Source map

| Path | Responsibility |
| --- | --- |
| `src/main.rs` | CLI/env configuration, tracing setup, server start |
| `src/server/server.rs` | listener, client event loop, routing helpers |
| `src/server/games.rs` | game registry |
| `src/server/callback/*` | per-action handlers |
| `src/client.rs` | TCP client, handshake, packet framing, outbound queues |
| `src/protocol.rs` | action ids, packet framing |
| `src/game/game.rs` | games, players, worlds, slot access checks, host replacement |
| `src/game/config.rs` | legacy protocol-6 game config |
| `src/game_config.rs` | typed game config `/4` and slot access policy |
| `src/mod_manifest.rs` | mod manifest `/2` parsing/hash/ack |
| `src/mod_entity.rs` | object type registry `/4`, object store, codec, event log |
| `src/vanject.rs` | legacy object id encoding and object body |
| `src/player/*` | player state, name/password, body, statistics |
| `src/network_text.rs` | CP866/UTF-8 text projection and chat limits |

## Related repositories

- [Vangers client](https://github.com/DileSoft/Vangers) — C++ client and Lua
  scripting layer; see `docs/scripting/network-mods.md`.
- [vange-rs](https://github.com/kvark/vange-rs) — an independent Rust client.

## Status

The relay suite is covered by `cargo test --workspace` in CI. The public
deployment is `fenex.vangers.net:2197`. The protocol remains protocol 6; the
mod extensions are negotiated as capabilities and do not change the base
handshake.
