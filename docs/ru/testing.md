# Тестирование

English version: [../testing.md](../testing.md).

Этот документ описывает текущее покрытие тестами и ручные проверки, которые
его дополняют.

## 1. Автоматический набор

```sh
cargo fmt --all -- --check
cargo test --workspace
```

Набор работает в памяти и не требует запущенного сервера. Он покрывает
фрейминг протокола, разбор игрока/тела, legacy-объекты, согласование модов,
хранилище сущностей, authority, видимость, смену хоста и двухклиентный
acceptance-тест.

Текущие тестовые бинарники:

- unit-тесты `vangers-srv` (сервер, callback-и, игра, игрок, протокол,
  vanject, манифест модов, хранилище сущностей, конфигурация игры);
- `vangers-srv-shell` (тестов нет).

## 2. Покрытие по областям

### 2.1 Протокол и транспорт

| Тест | Что покрывает |
| --- | --- |
| `protocol::test::test_packet_from_slice` | разбор размера/action/data |
| `protocol::test::test_packet_new` | сборка пакета |
| `protocol::test::check_for_undefined_action` | неизвестный id action |
| `protocol::test::realtime_policy_marks_only_replaceable_updates_as_lossy` | политика lossy `UPDATE_OBJECT`/`SERVER_TIME` |
| `client::tests::current_protocol_version_authenticates` | handshake протокола 6 |
| `client::tests::previous_protocol_version_is_rejected_with_current_version_response` | отказ по версии |
| `client::tests::update_object_uses_reliable_fifo_by_default` | надёжная очередь |
| `client::tests::realtime_update_uses_latest_object_slot_instead_of_fifo_queue` | объединение |
| `client::tests::newer_realtime_update_replaces_pending_update_for_same_object` | last-wins |
| `client::tests::delete_object_drops_pending_realtime_update_for_same_object` | порядок lifecycle |

### 2.2 Игра и игрок

| Тест | Что покрывает |
| --- | --- |
| `server::server::tests::selects_only_players_from_requested_world` | маршрутизация по миру |
| `server::server::tests::expire_disconnected_players_forces_close_after_ttl` | 60-секундный TTL |
| `server::callback::attach_to_game::tests::new_game_freezes_the_attached_client_manifest` | фиксация манифеста |
| `server::callback::attach_to_game::tests::existing_game_rejects_a_different_manifest` | несовпадение при входе |
| `server::callback::restore_connection::tests::restore_connection_rebinds_player_to_new_client_id` | восстановление и следование хоста |
| `server::callback::restore_connection::tests::restore_connection_returns_zero_for_missing_player` | отсутствующий игрок |
| `server::callback::close_socket::tests::close_socket_promotes_host_and_notifies_remaining_players` | смена хоста |
| `server::callback::close_socket::tests::close_socket_cleans_self_entities_but_keeps_host_checkpoints` | политика очистки |

### 2.3 Конфигурация игры

| Тест | Что покрывает |
| --- | --- |
| `server::callback::set_game_data::tests::stores_typed_config_appended_after_legacy` | сохранение типизированной конфигурации |
| `server::callback::set_game_data::tests::accepts_plain_legacy_with_union_padding_and_builds_v4_config` | padding legacy-блока 44 байта |
| `server::callback::set_game_data::tests::rejects_typed_config_without_capability` | гейт capability |
| `server::callback::game_config_query::tests::returns_the_stored_typed_config` | запрос конфигурации |
| `server::callback::game_config_query::tests::rejects_clients_without_the_capability` | гейт запроса |
| `game_config::tests::access_matrix_covers_all_values_and_operations` | матрица доступа |
| `game_config::tests::rejects_invalid_configs_with_named_field` | ошибки с именем поля |
| `game_config::tests::legacy_typed_config_keeps_self_authority` | legacy-значение по умолчанию |

### 2.4 Манифест модов и реестр типов

| Тест | Что покрывает |
| --- | --- |
| `mod_manifest::tests::roundtrip_preserves_manifest_and_hash` | round-trip |
| `mod_manifest::tests::hash_is_order_independent` | сортировка записей |
| `mod_manifest::tests::rejects_hash_mismatch` | подмена aggregate hash |
| `mod_manifest::tests::rejects_truncated_and_trailing_payloads` | malformed payload |
| `mod_manifest::tests::ack_layout_is_stable` | ack 14 байт |
| `server::callback::mod_manifest::tests::accepted_manifest_is_stored_on_client` | манифест клиента |
| `server::callback::mod_manifest::tests::existing_game_rejects_a_different_manifest` | зафиксированный манифест |
| `server::callback::entity_types::tests::accepts_a_new_registry_and_stores_it_on_the_client` | pending-реестр |
| `server::callback::entity_types::tests::rejects_a_changed_schema_for_the_same_type` | хеш схемы |
| `server::callback::entity_types::tests::rejects_a_different_registry_for_an_existing_game` | зафиксированный реестр |

### 2.5 Хранилище сущностей

| Тест | Что покрывает |
| --- | --- |
| `mod_entity::tests::symbols_are_sorted_and_deterministic` | назначение символов |
| `mod_entity::tests::create_update_delete_and_generation_reuse` | id/поколения/ревизия |
| `mod_entity::tests::repeated_client_sequence_reuses_the_live_entity` | идемпотентный create |
| `mod_entity::tests::type_content_hash_changes_the_registry_hash` | content hash |
| `mod_entity::tests::type_content_hash_changes_the_registry_hash` | хеш схемы |
| `mod_entity::tests::schema_validation_rejects_bad_state_without_mutating_the_store` | правила схемы |
| `mod_entity::tests::seal_rejects_invalid_schemas_and_content_hashes` | закрытие схем |
| `mod_entity::tests::snapshot_filters_world_and_owner_cleanup_keeps_world_entities` | снапшот/очистка |
| `mod_entity::tests::event_log_replays_to_the_same_state_and_hash` | replay |
| `mod_entity::tests::bounded_event_log_replays_from_the_retained_window` | сжатие |
| `mod_entity::tests::event_log_hash_detects_divergence` | расходящийся поток |

### 2.6 Authority и ретрансляция

| Тест | Что покрывает |
| --- | --- |
| `server::callback::entity_create::tests::host_authority_rejects_non_host_creates` | host create |
| `server::callback::entity_create::tests::host_authority_rejects_non_host_updates_and_deletes` | host update/delete |
| `server::callback::entity_create::tests::owner_authority_rejects_cross_owner_updates_and_allows_owner` | self update |
| `server::callback::entity_create::tests::shared_authority_allows_cross_owner_updates` | shared update |
| `server::callback::entity_create::tests::host_can_create_stage_objects_in_another_world` | межмировой host |
| `server::callback::entity_create::tests::non_host_cannot_create_in_another_world` | межмировой отказ |
| `server::callback::entity_create::tests::owner_visibility_filters_entity_create_relay` | видимость owner |
| `server::callback::set_world::tests::entity_snapshot_filters_owner_and_team_visibility` | видимость снапшота |
| `server::callback::set_world::tests::entity_snapshot_only_contains_the_requested_world` | снапшот мира |

### 2.7 Legacy-объекты и предметы

| Тест | Что покрывает |
| --- | --- |
| `server::callback::create_object::tests::rejects_item_create_when_paired_item_already_exists` | конфликт парного предмета |
| `server::callback::delete_object::tests::rejects_deletes_from_non_owner` | владелец |
| `server::callback::delete_object::tests::rejects_legacy_item_transfer_delete_marker_without_mutating_state` | правило передачи предмета |
| `server::callback::item_transfer::tests::pickup_allows_non_owner_world_stuff_and_commits_atomically` | pickup |
| `server::callback::item_transfer::tests::pickup_race_has_single_winner` | атомарная гонка |
| `server::callback::item_transfer::tests::drop_requires_inventory_owner` | владелец drop |
| `server::callback::item_transfer::tests::rejects_wrong_world_without_mutating_state` | проверка мира |
| `server::callback::update_object::tests::coalesces_only_vanger_realtime_updates` | объединение VANGER |
| `server::callback::update_object::tests::rejects_updates_from_non_owner` | владелец |
| `server::callback::update_object::tests::allows_global_object_update_from_non_owner_without_world` | global-объект |

### 2.8 Двухклиентный acceptance

`server::callback::snake_acceptance::two_clients_relay_nine_snake_checkpoints_and_progress`
— end-to-end тест ретрансляции. Он использует двух клиентов в памяти и реальный
диспетчер `on_update`:

1. оба клиента представляют одинаковый манифест и реестр типов;
2. клиент A создаёт игру и конфигурирует `example:snake` с типизированной
   конфигурацией и правилами authority;
3. клиент B подключается;
4. B пытается создать host-authority чекпоинт; сервер отклоняет;
5. A отправляет невалидный create с `client_seq = 1`; он отклоняется и не
   расходует последовательность;
6. A создаёт девять чекпоинтов с теми же `client_seq`; оба клиента получают
   девять `ENTITY_CREATED`;
7. повтор `client_seq = 1` не дублирует сущность;
8. B создаёт свою сущность `progress` и обновляет `expected = 1`; A получает
   обновление с ревизией 2;
9. A пытается перезаписать прогресс B; проверка self-authority отклоняет, а
   ревизия остаётся 2;
10. B переходит к `expected = 2`, затем к финальному `-1`; схема принимает оба
    значения, A получает финальное обновление.

Тест покрывает основной контракт ретрансляции: согласование, authority,
идемпотентность, ревизию, схему, self-прогресс и финальный sentinel.

## 3. UTF-8 wire-матрица

`tests/utf8_wire.py` запускает два процесса сервера на loopback (текущую и
предыдущую сборки) и проверяет согласованный текст через сырые сокеты
протокола 6:

```sh
python3 tests/utf8_wire.py /path/to/current/vangers-srv /path/to/previous/vangers-srv
```

Покрывает:

- legacy-клиент: обычный ответ времени, без эха capability, CP866 имя/чат;
- UTF-8-клиент: эхо capability, UTF-8 имя/чат;
- смешанная игра: каждый получатель получает своё представление;
- непредставимый текст: legacy-получатель получает ASCII fallback;
- старый сервер + новый клиент: без эха capability, legacy-поведение.

Скрипт намеренно работает только на loopback и не входит в `cargo test`.

## 4. Ручной чек-лист

### 4.1 Базовый протокол

1. Запустить сервер.
2. Подключить legacy-клиент; проверить список серверов и вход.
3. Создать игру; сконфигурировать базовый режим; проверить `SET_GAME_DATA` и
   `GET_GAME_DATA`.
4. Войти в мир; проверить снапшот, игроков и объекты мира.
5. Создать/обновить/удалить legacy-объект; проверить ретрансляцию.
6. Подобрать/выбросить предмет; проверить `ITEM_STATE`/`ITEM_REMOVED`.
7. Выйти из мира и переподключиться; проверить восстановление и очистку.
8. Сменить имя игрока и отправить чат; проверить, что оба клиента видят.

### 4.2 Модовая игра

1. Запустить два клиента с одинаковыми модами.
2. Клиент A создаёт игру и выбирает scripted-режим.
3. Проверить, что оба клиента проходят проверки манифеста, реестра типов и
   типизированной конфигурации.
4. Войти в мир; проверить записи `ENTITY_SNAPSHOT`.
5. Проверить, что host-only create от B отклоняется.
6. Проверить, что self-обновление прогресса от B доходит до A.
7. Проверить, что shared-результат может обновить любой клиент.
8. Сменить мир; проверить, что `global`-записи выживают, а рендер рисует только
   текущий мир.
9. Убить процесс хоста; после 60-секундного TTL проверить, что B стал хостом и
   создал недостающие host-сущности.
10. Переподключиться в течение TTL; проверить, что станция и роль хоста
    восстановлены.

### 4.3 Side-мод

1. Развернуть турель модом `turret`.
2. Проверить, что оба клиента видят турель и файерболы.
3. Проверить, что только владелец отправляет обновления позиции файерболов.
4. Проверить, что попадание снимает 10% максимальной брони у затронутого
   клиента.
5. Проверить, что при броне 0 срабатывает штатный путь смерти/респавна.
6. Сменить мир; проверить, что владелец убирает global-турель.

## 5. CI

`.github/workflows/rust.yml`:

```yaml
- cargo fmt --all -- --check
- cargo test --workspace
```

Workflow запускается на каждый push, pull request и ручной dispatch.
GUI-приёмка остаётся ручной.
