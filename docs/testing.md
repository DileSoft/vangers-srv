# Testing

Russian version: [ru/testing.md](ru/testing.md).

This document describes the current test coverage and the manual checks that
complement it.

## 1. Automated suite

```sh
cargo fmt --all -- --check
cargo test --workspace
```

The suite is in-memory and does not need a running server. It covers protocol
framing, player/body parsing, legacy object flows, mod negotiation, entity
store, authority, visibility, host migration and a two-client acceptance test.

Current test binaries:

- `vangers-srv` unit tests (server, callbacks, game, player, protocol, vanject,
  mod manifest, entity store, game config);
- `vangers-srv-shell` (no tests).

## 2. Coverage by area

### 2.1 Protocol and transport

| Test | Covers |
| --- | --- |
| `protocol::test::test_packet_from_slice` | size/action/data parsing |
| `protocol::test::test_packet_new` | packet construction |
| `protocol::test::check_for_undefined_action` | unknown action id |
| `protocol::test::realtime_policy_marks_only_replaceable_updates_as_lossy` | lossy `UPDATE_OBJECT`/`SERVER_TIME` policy |
| `client::tests::current_protocol_version_authenticates` | protocol 6 handshake |
| `client::tests::previous_protocol_version_is_rejected_with_current_version_response` | version rejection |
| `client::tests::update_object_uses_reliable_fifo_by_default` | reliable queue |
| `client::tests::realtime_update_uses_latest_object_slot_instead_of_fifo_queue` | coalescing |
| `client::tests::newer_realtime_update_replaces_pending_update_for_same_object` | latest-wins |
| `client::tests::delete_object_drops_pending_realtime_update_for_same_object` | lifecycle ordering |

### 2.2 Game and player

| Test | Covers |
| --- | --- |
| `server::server::tests::selects_only_players_from_requested_world` | world routing |
| `server::server::tests::expire_disconnected_players_forces_close_after_ttl` | 60-second TTL |
| `server::callback::attach_to_game::tests::new_game_freezes_the_attached_client_manifest` | manifest freeze |
| `server::callback::attach_to_game::tests::existing_game_rejects_a_different_manifest` | join mismatch |
| `server::callback::restore_connection::tests::restore_connection_rebinds_player_to_new_client_id` | restore and host follow |
| `server::callback::restore_connection::tests::restore_connection_returns_zero_for_missing_player` | missing player |
| `server::callback::close_socket::tests::close_socket_promotes_host_and_notifies_remaining_players` | host migration |
| `server::callback::close_socket::tests::close_socket_cleans_self_entities_but_keeps_host_checkpoints` | cleanup policy |

### 2.3 Game config

| Test | Covers |
| --- | --- |
| `server::callback::set_game_data::tests::stores_typed_config_appended_after_legacy` | typed config storage |
| `server::callback::set_game_data::tests::accepts_plain_legacy_with_union_padding_and_builds_v4_config` | 44-byte legacy padding |
| `server::callback::set_game_data::tests::rejects_typed_config_without_capability` | capability gate |
| `server::callback::game_config_query::tests::returns_the_stored_typed_config` | config query |
| `server::callback::game_config_query::tests::rejects_clients_without_the_capability` | query gate |
| `game_config::tests::access_matrix_covers_all_values_and_operations` | slot access matrix |
| `game_config::tests::rejects_invalid_configs_with_named_field` | named config errors |
| `game_config::tests::cxx_golden_hash_matches` | v4 golden hash |

### 2.4 Mod manifest and type registry

| Test | Covers |
| --- | --- |
| `mod_manifest::tests::roundtrip_preserves_manifest_and_hash` | round-trip |
| `mod_manifest::tests::hash_is_order_independent` | sorted entries |
| `mod_manifest::tests::rejects_hash_mismatch` | tampered aggregate hash |
| `mod_manifest::tests::rejects_truncated_and_trailing_payloads` | malformed payloads |
| `mod_manifest::tests::ack_layout_is_stable` | 14-byte ack |
| `server::callback::mod_manifest::tests::accepted_manifest_is_stored_on_client` | client manifest |
| `server::callback::mod_manifest::tests::existing_game_rejects_a_different_manifest` | frozen manifest |
| `server::callback::entity_types::tests::accepts_a_new_registry_and_stores_it_on_the_client` | pending registry |
| `server::callback::entity_types::tests::rejects_a_changed_schema_for_the_same_type` | schema hash |
| `server::callback::entity_types::tests::rejects_a_different_registry_for_an_existing_game` | frozen registry |

### 2.5 Entity store

| Test | Covers |
| --- | --- |
| `mod_entity::tests::symbols_are_sorted_and_deterministic` | symbol assignment |
| `mod_entity::tests::create_update_delete_and_generation_reuse` | ids/generations/revision |
| `mod_entity::tests::repeated_client_sequence_reuses_the_live_entity` | idempotent create |
| `mod_entity::tests::type_content_hash_changes_the_registry_hash` | content hash |
| `mod_entity::tests::type_content_hash_changes_the_registry_hash` | schema hash |
| `mod_entity::tests::schema_validation_rejects_bad_state_without_mutating_the_store` | property schema rules |
| `mod_entity::tests::seal_rejects_invalid_schemas_and_content_hashes` | schema/content-hash sealing |
| `mod_entity::tests::snapshot_filters_world_and_owner_cleanup_keeps_world_entities` | snapshot/cleanup |
| `mod_entity::tests::event_log_replays_to_the_same_state_and_hash` | replay |
| `mod_entity::tests::bounded_event_log_replays_from_the_retained_window` | compaction |
| `mod_entity::tests::event_log_hash_detects_divergence` | divergent stream |

### 2.6 Slot access and relay

| Test | Covers |
| --- | --- |
| `server::callback::entity_create::tests::host_authority_rejects_non_host_creates` | host create |
| `server::callback::entity_create::tests::host_authority_rejects_non_host_updates_and_deletes` | host update/delete |
| `server::callback::entity_create::tests::owner_authority_rejects_cross_owner_updates_and_allows_owner` | self update |
| `server::callback::entity_create::tests::shared_authority_allows_cross_owner_updates` | shared update |
| `server::callback::entity_create::tests::host_can_create_stage_objects_in_another_world` | cross-world host |
| `server::callback::entity_create::tests::non_host_cannot_create_in_another_world` | cross-world denial |
| `server::callback::entity_create::tests::owner_visibility_filters_entity_create_relay` | owner visibility |
| `server::callback::set_world::tests::entity_snapshot_filters_owner_and_team_visibility` | snapshot visibility |
| `server::callback::set_world::tests::entity_snapshot_only_contains_the_requested_world` | world snapshot |

### 2.7 Legacy objects and items

| Test | Covers |
| --- | --- |
| `server::callback::create_object::tests::rejects_item_create_when_paired_item_already_exists` | paired item conflict |
| `server::callback::delete_object::tests::rejects_deletes_from_non_owner` | ownership |
| `server::callback::delete_object::tests::rejects_legacy_item_transfer_delete_marker_without_mutating_state` | item transfer rule |
| `server::callback::item_transfer::tests::pickup_allows_non_owner_world_stuff_and_commits_atomically` | pickup |
| `server::callback::item_transfer::tests::pickup_race_has_single_winner` | atomic race |
| `server::callback::item_transfer::tests::drop_requires_inventory_owner` | drop owner |
| `server::callback::item_transfer::tests::rejects_wrong_world_without_mutating_state` | world check |
| `server::callback::update_object::tests::coalesces_only_vanger_realtime_updates` | VANGER coalescing |
| `server::callback::update_object::tests::rejects_updates_from_non_owner` | ownership |
| `server::callback::update_object::tests::allows_global_object_update_from_non_owner_without_world` | global object |

### 2.8 Two-client acceptance

`server::callback::snake_acceptance::two_clients_relay_nine_snake_checkpoints_and_progress`
is the end-to-end relay test. It uses two in-memory clients and the real
`on_update` dispatcher:

1. both clients present the same manifest and type registry;
2. client A creates the game and configures `example:snake` with the typed
   config and slot access rules;
3. client B joins;
4. B tries to create a host-access checkpoint; the server rejects it;
5. A sends an invalid create with `client_seq = 1`; it is rejected and does not
   consume the sequence;
6. A creates nine checkpoints with the same `client_seq` values; both clients
   receive nine `ENTITY_CREATED` packets with `client_seq`;
7. repeating `client_seq = 1` does not duplicate the object;
8. B creates its own `progress` entity and updates `expected = 1`; A receives
   the update with revision 2;
9. A tries to rewrite B's progress; the owner access check rejects it and the
   revision stays 2;
10. B advances to `expected = 2` and then the `-1` finished sentinel; the
    schema accepts both and A receives the final update.

This test covers the main relay contract: negotiation, authority, idempotency,
revision, schema, self-owned progress and the finished sentinel.

## 3. UTF-8 wire matrix

`tests/utf8_wire.py` starts two server processes on loopback (current and
previous builds) and verifies the negotiated text behavior with raw protocol-6
sockets:

```sh
python3 tests/utf8_wire.py /path/to/current/vangers-srv /path/to/previous/vangers-srv
```

It covers:

- legacy client: plain time response, no capability echo, CP866 name/chat;
- UTF-8 client: capability echo, UTF-8 name/chat;
- mixed game: each recipient gets its own representation;
- unrepresentable text: legacy recipient gets an ASCII fallback;
- old server + new client: no capability echo, legacy behavior.

The script is intentionally loopback-only and short-lived; it is not part of
`cargo test`.

## 4. Manual checklist

### 4.1 Base protocol

1. Start the server.
2. Connect a legacy client; verify the server list and join.
3. Create a game; configure a base mode; verify `SET_GAME_DATA` and
   `GET_GAME_DATA`.
4. Enter a world; verify the snapshot, players and world objects.
5. Create/update/delete a legacy object; verify the relay.
6. Pick up/drop an item; verify `ITEM_STATE`/`ITEM_REMOVED`.
7. Leave the world and reconnect; verify restore and cleanup.
8. Change the player name and send chat; verify both clients see it.

### 4.2 Modded game

1. Start two clients with identical mods.
2. Client A creates a game and selects a scripted mode.
3. Verify both clients pass manifest, type registry and typed config checks.
4. Enter the world; verify `ENTITY_SNAPSHOT` records.
5. Verify a host-only create from B is rejected.
6. Verify a self-owned progress update from B reaches A.
7. Verify a shared result can be updated by either client.
8. Change world; verify `global` records survive and the renderer only draws
   the current world.
9. Kill the host process; after the 60-second TTL, verify B becomes host and
   creates missing host entities.
10. Reconnect within the TTL; verify the same station and host role are
    restored.

### 4.3 Side mod

1. Deploy a turret with the `turret` mod.
2. Verify both clients see the turret and fireballs.
3. Verify only the owner sends fireball position updates.
4. Verify a hit removes 10% of maximum armor on the affected client.
5. Verify armor reaching zero uses the normal death/respawn path.
6. Change world; verify the owner cleans up the global turret.

## 5. CI

`.github/workflows/rust.yml`:

```yaml
- cargo fmt --all -- --check
- cargo test --workspace
```

The workflow runs on every push, pull request and manual dispatch. GUI-level
acceptance remains manual.
