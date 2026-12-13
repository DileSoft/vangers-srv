# Operations

Russian version: [ru/operations.md](ru/operations.md).

This document covers building, running, configuring and observing
`vangers-srv`. The protocol and internal design are in
[protocol.md](protocol.md) and [architecture.md](architecture.md).

## 1. Build

Requirements:

- Rust toolchain (edition 2024; CI uses stable);
- no external services or database.

```sh
cargo build --release
```

The binary is `target/release/vangers-srv` (or `.exe` on Windows). The workspace
also contains `vangers-srv-shell`, currently an empty placeholder.

Formatting and tests:

```sh
cargo fmt --all -- --check
cargo test --workspace
```

CI runs both on every push and pull request
(`.github/workflows/rust.yml`).

## 2. Run

```sh
./target/release/vangers-srv
```

Default:

```text
Server is listening on: 0.0.0.0:2197
```

Stop with Ctrl-C (SIGINT) or SIGTERM on Unix. The server stops accepting new
connections and exits; there is no graceful drain of active games because no
state is persisted.

## 3. Configuration

CLI options and environment variables:

| CLI | Env | Default | Meaning |
| --- | --- | --- | --- |
| `--port <u16>` | `VANGERS_PORT` | `2197` | TCP listen port |
| `--supress-log-server-time` | `VANGERS_SUPRESS_LOG_SERVER_TIME` | false | suppress `SERVER_TIME*` trace logs |
| `--supress-log-games-list-query` | `VANGERS_SUPRESS_LOG_GAMES_LIST_QUERY` | false | suppress `GAMES_LIST_QUERY` debug logs |

Logging is configured with `RUST_LOG` through `tracing_subscriber::EnvFilter`:

```sh
RUST_LOG=info ./target/release/vangers-srv
RUST_LOG=vangers_srv=debug ./target/release/vangers-srv
```

The env var name uses the misspelling `SUPRESS`; keep it as-is for
compatibility.

## 4. Docker

`Dockerfile` builds a static-ish binary in `rust:alpine` and copies it into a
`scratch` image:

```sh
docker build -t vangers-srv .
docker run --rm -p 2197:2197 vangers-srv
```

`compose.yml`:

```yaml
services:
  vangers-srv:
    restart: unless-stopped
    container_name: vangers-srv
    image: vangers-srv
    pull_policy: never
    build:
      context: .
      dockerfile: Dockerfile
    ports:
      - "${VANGERS_PORT:-2197}:${VANGERS_PORT:-2197}"
    env_file:
      - .env
```

Copy `.env.example` to `.env` and adjust:

```text
VANGERS_PORT=2197
VANGERS_SUPRESS_LOG_SERVER_TIME=false
VANGERS_SUPRESS_LOG_GAMES_LIST_QUERY=false
RUST_LOG=info
```

The runtime image contains only the binary; no config files, mod files or data
directory are required. The server never loads game data.

## 5. Operational behavior

### 5.1 State

- All state is in memory.
- A restart loses games, players, names, ratings, worlds and mod entities.
- A game is removed when its player list becomes empty.
- A disconnected player stays in the game for 60 seconds so a reconnect can
  restore the same station.
- The results page uses `removed_players` for the current process only.

### 5.2 Player limits

- At most 30 players per game (`1..30`).
- A new player gets the lowest free id.
- A full game rejects `ATTACH_TO_GAME` with `Full`.
- The normal client attaches once. The `ATTACH_TO_GAME` handler does not
  explicitly reject a second attach from a client that is already in a game;
  the shipped clients do not send one.

### 5.3 Network behavior

- Plain TCP, no TLS.
- `TCP_NODELAY` is enabled per client.
- Reliable packets use a 1000-entry outbound queue. If it is full, a Tokio task
  awaits capacity instead of dropping the packet.
- `SERVER_TIME` and VANGER `UPDATE_OBJECT` are coalesced: the latest packet per
  client/object wins.
- `DELETE_OBJECT`/`HIDE_OBJECT` remove a pending realtime update for the same
  object.
- Unknown or malformed packets are logged and dropped.
- A rejected gameplay action does not close the connection.

### 5.4 Text

- Legacy clients use CP866.
- A client that negotiates `VANGERS-UTF8/1` receives UTF-8 names and chat.
- The server renders each recipient independently in mixed games.
- Chat is limited to 139 bytes; unrepresentable text falls back to
  `[UTF-8 message]` for legacy recipients.

## 6. Logging

The server uses `tracing` with structured fields. Important events:

| Target/field | Meaning |
| --- | --- |
| `new client connected` | TCP accept |
| `attached player_id=... to game_id=...` | attach |
| `changed config for game_id=...` | game configured |
| `entity created` | mod entity create |
| `object lifecycle` | legacy object create/update/delete/leave decisions |
| `world switch summary` | `SET_WORLD`/`LEAVE_WORLD` summary |
| `client network summary` | queue/coalescing counters at disconnect |
| `shutdown signal received` | SIGINT/SIGTERM |

Set `RUST_LOG=debug` for packet-level detail. `trace` includes object payload
bytes and is very noisy.

The two suppression flags exist because `SERVER_TIME` and `GAMES_LIST_QUERY`
can be frequent in a public deployment.

## 7. Health and capacity

There is no HTTP health endpoint. A simple TCP connect is enough to verify the
listener:

```sh
# Linux/macOS
nc -vz 127.0.0.1 2197
```

Capacity is bounded by:

- one Tokio task pair per connected client;
- 30 players per game;
- 4096 mod entities per game;
- 1000 reliable packets per client queue;
- 4096 retained entity events per game.

The server does not rate-limit legacy object updates beyond the coalescing
rules. A malicious client can still send many reliable updates; the outbound
queue applies backpressure but the server does not enforce a per-client packet
budget.

## 8. Security notes

- The transport is unencrypted. Do not expose the port to untrusted networks
  without an external tunnel or firewall.
- Passwords are stored in memory but not verified; there is no account system.
- The server trusts the client's own body/name/position and its own legacy
  object updates, subject to ownership/world checks.
- Mod content is not executed on the server, but a client can still send
  arbitrary legacy object bodies within the protocol limits.
- Entity state is schema-validated and authority-checked, but the server does
  not understand gameplay semantics.
- The 60-second disconnected-player window keeps a player slot and its
  host/shared entities alive; an attacker who can hold a connection can occupy
  a slot.

## 9. Troubleshooting

| Symptom | Check |
| --- | --- |
| client cannot connect | port, firewall, protocol 6 handshake |
| client disconnects after handshake | protocol version mismatch |
| modded client refuses to join | server capabilities, manifest, type registry, typed config |
| `game not found` | game id changed after restart; games are in-memory |
| `game is full` | 30 player slots |
| `different mod manifest` | mod files differ between clients |
| `different entity type registry` | type schema/model/behavior/content hash differs |
| entity create accepted but no entity | server log `NotAuthoritative`, `WrongWorld`, schema error |
| host-only entity rejected | client is not the configuring host |
| client cannot restore | 60-second TTL expired, manifest mismatch or game removed |
| high CPU | many clients, frequent legacy updates, debug/trace logging |

Useful log filters:

```sh
RUST_LOG=vangers_srv=debug ./vangers-srv
RUST_LOG=vangers_srv::server::callback=trace ./vangers-srv
```

## 10. Deployment checklist

1. Build with `cargo build --release`.
2. Set `VANGERS_PORT` if the default is not free.
3. Set `RUST_LOG=info` (or `warn`) for production.
4. Open the TCP port in the firewall.
5. Start the server and verify the listener line.
6. Connect a legacy client and a modded client; verify both can see/join an
   appropriate game.
7. Run `cargo test --workspace` before deploying a new build.
8. Remember that a restart drops all games; announce maintenance if needed.
