# Объекты модов и политика relay

English version: [../mod-entities.md](../mod-entities.md).

Документ описывает серверный слой модов: как клиент подтверждает набор модов,
как фиксируются типы объектов, как relay проверяет свойства, доступ и
видимость, и как объекты переживают смену хоста. Клиентский Lua API описан в
репозитории Vangers в `docs/scripting/network-mods.md`.

## 1. Модель доверия

Сервер не загружает файлы модов и не исполняет Lua или TOML. Он доверяет
клиенту только в рамках зафиксированного контракта:

- манифест `VANGERS-MODS/2`, объявленный до attach;
- реестр типов объектов `VANGERS-OBJECTS/4`, объявленный до attach;
- типизированная конфигурация `VANGERS-GAMECONFIG/4` от хоста игры;
- схема свойств в реестре типов;
- политика слотов `slots`/`access`/`default_access` в конфигурации.

Всё остальное проверяется при изменении:

| Проверка | Где |
| --- | --- |
| capability-токены | `server_time_query`, `mod_manifest`, `entity_types`, `attach_to_game`, `restore_connection` |
| содержимое манифеста | `attach_to_game`, `restore_connection` |
| содержимое реестра типов | `attach_to_game`, `restore_connection` |
| символ/версия/content hash типа | `EntityTypeRegistry::seal`, `EntityStore::create` |
| схема и лимиты свойств | `validate_properties` |
| visible_to/team | кодек метаданных объекта |
| доступ по слоту | `GameConfig::allows` / `Game::authorize_entity` |
| мир и ревизия | `entity_create`, `entity_update`, `EntityStore::update` |
| владение legacy-объектами | `update_object`, `delete_object` |

Отклонённое изменение объекта отправляет вызывающему `OBJECT_REJECTED` и
пишется в лог; ревизия при этом не меняется.

## 2. Манифест модов (`VANGERS-MODS/2`)

`MOD_MANIFEST` отправляется до `ATTACH_TO_GAME`. Сервер:

1. разбирает payload (`version = 2`);
2. пересчитывает агрегатный `manifest_hash`;
3. при `game_id == 0` принимает и запоминает манифест клиента;
4. при `game_id != 0` сравнивает с зафиксированным манифестом игры и пишет в
   лог первый отличающийся мод/поле;
5. отклоняет запрос от клиента, уже находящегося в игре.

Запись манифеста содержит `name`, `version`, `package_hash`, `flags`,
`requires` (отсортированные capability-строки) и `dependencies`
(`{name, op, version}`). Записи сортируются по `(name, version)`,
зависимости — по `(name, op, version)`; зависимость хешируется как `name` при
пустом `op` либо как `name op version`. Агрегатный `manifest_hash` — FNV-1a
по name, version, package_hash, flags, requires и dependencies.

Новая игра фиксирует манифест первого клиента. Несовпадение даёт
`AttachToGameError::ModManifestMismatch` с именем мода и поля.

`MOD_MANIFEST_ACK` (14 байт): `u8 status, u32 game_id, u64 expected_hash,
u8 reason` (0 none, 1 unknown game, 2 mismatch, 3 in game, 4 malformed).

## 3. Реестр типов объектов (`VANGERS-OBJECTS/4`)

`ENTITY_TYPES` отправляется до attach; payload — `u32 game_id` и
закрытый реестр:

```text
u16 type_count
для каждого типа, отсортированного по name:
  string name
  u16 version
  u8 visible_to (1 same_world, 2 owner, 3 team, 4 everyone)
  u8 has_team; u8 team (только при has_team = 1)
  u16 property_count
    string name
    u8 type (1 int, 2 bool, 3 text)
    u8 has_min; i64 min       (только для int)
    u8 has_max; i64 max       (только для int)
    u8 has_max_text; u16 max_text (только для text)
    u8 required
    u8 opaque
  u64 content_hash
```

`EntityTypeRegistry::seal` проверяет лимиты (256 типов, 64 свойства), имена,
уникальность, типы, `min <= max`, `max_text` в `1..256`, считает и сверяет
`content_hash` каждого типа (FNV-1a по нормализованной записи без самого
хеша), сортирует типы и свойства и назначает символы `0..n` по порядку имён.

Агрегатный хеш реестра — FNV-1a по отсортированным типам с их `content_hash`,
схемой и `visible_to`/`team`. `ENTITY_TYPES_ACK` (11 байт) возвращает
`status`, `count`, `hash`. Новая игра фиксирует реестр; несовпадение даёт
ошибку с именем типа/свойства.

## 4. Конфигурация игры и доступ (`VANGERS-GAMECONFIG/4`)

`SET_GAME_DATA` несёт legacy-конфигурацию и, если клиент объявил
`VANGERS-GAMECONFIG/4`, типизированный `/4` payload. Если типизированная
часть не передана, сервер синтезирует `/4` из `ServerData` (настройки базового
режима, пустые slots/access, нулевые хеши модов).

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
    pub rules_hash: u64,                     // вычисляется локально, не на проводе
}
```

`Access`: `owner` (1), `host` (2), `everyone` (3). Сервер интерпретирует
только `slots`, `access` и `default_access`; settings и хеши проверяются,
хранятся и отдаются. Зарезервированных полей `authority.*` и
`mode_schema_hash` в `/4` нет.

### 4.1 Семантика доступа

| Access | Create | Update | Delete |
| --- | --- | --- | --- |
| `owner` | любой игрок; создатель — owner | owner | owner |
| `host` | host | host | host |
| `everyone` | любой игрок | любой игрок | любой игрок |

- Тип, не объявленный ни в одном слоте (side-мод), использует
  `default_access`.
- Объекты `owner`/`team`/`everyone` обновляются между мирами; объект
  `same_world` обновляет только игрок в его мире.
- Delete мир не проверяет.
- Тип объекта нельзя сменить при update, поэтому слот/доступ нельзя обойти
  переписыванием полей.

Клиент, вызвавший `SET_GAME_DATA`, становится `host_client_id`.

## 5. Хранилище объектов

```rust
pub struct ModEntity {
    pub id: EntityId,           // (generation << 32) | index
    pub type_symbol: u16,
    pub type_version: u16,
    pub owner: u8,              // станция / bind id игрока
    pub world: u16,
    pub x: i32,
    pub y: i32,
    pub radius: i16,
    pub revision: u32,
    pub visible_to: Visibility, // SameWorld/Owner/Team/Everyone
    pub team: Option<u8>,
    pub properties: Vec<GameConfigField>,
    pub client_seq: u32,        // идемпотентность; не входит в запись wire
}
```

- `index` выдаётся из free list или монотонно; `generation` начинается с 1 и
  увеличивается при переиспользовании индекса после delete.
- Живых объектов не больше 4096.
- `create_sequenced` идемпотентен по `(owner, client_seq)`: повтор возвращает
  существующий объект и повторно отправляет `ENTITY_CREATED`. Отклонённый
  create не расходует sequence.
- `update` требует `revision == stored.revision` (`stale_revision` иначе),
  проверяет свойства и метаданные и увеличивает ревизию только при успехе.
- `delete` удаляет объект и его sequence mapping, увеличивает generation и
  пишет событие.

### 5.1 Проверка свойств

`validate_properties` ограничивает список 64 свойствами, отклоняет пустые/
длинные/NUL/дублирующиеся имена, для типа со схемой требует объявленные
свойства и совпадение типа (`int`/`bool`/`text`; bool только 0/1), проверяет
диапазон `[min, max]` и длину текста для не-opaque свойств и наличие всех
`required`. Ошибки отображаются в коды `property_violation`,
`unknown_object_type`, `limit_exceeded`.

### 5.2 Журнал событий

Каждое успешное create/update/delete добавляет событие с полной записью
объекта; хранится ограниченное окно (4096) со свёрткой в компактную базу,
rolling-хешем и replay для диагностики/тестов.

## 6. Обработчики relay

- **Create** проверяет capability, игру/мир, символ/версию типа, правило
  другого мира для хоста, доступ слота на create и свойства, затем вызывает
  `create_sequenced`. Успех рассылает видимым игрокам (включая создателя)
  `ENTITY_CREATED` = `u32 client_seq` + полная запись. Ошибка возвращает
  `OBJECT_REJECTED` с operation=1 и `client_seq`.
- **Update** проверяет существование, ревизию, `same_world`-мир и доступ
  сохранённого типа, свойства и увеличивает ревизию. Успех рассылает
  `ENTITY_UPDATED`, ошибка — `OBJECT_REJECTED` operation=2 с `object_id`.
- **Delete** проверяет существование и доступ delete сохранённого типа (мир не
  проверяется). Успех рассылает `ENTITY_REMOVED` (`u64 id`), ошибка —
  `OBJECT_REJECTED` operation=3.
- **Snapshot** при `SET_WORLD` отправляет по одному `ENTITY_SNAPSHOT` на
  видимый объект: `same_world` из запрошенного мира и `owner`/`team`/
  `everyone` независимо от мира. Новый хост также получает видимые snapshot
  после `HOST_CHANGED`.

## 7. Видимость

Верхнеуровневые `visible_to` и опциональный `team` управляют рассылкой:

| Значение | Кому | Мир |
| --- | --- | --- |
| `same_world` (default) | игроки в мире объекта | текущий |
| `owner` | владелец (станция) | между мирами |
| `team` | явный `team` или цвет owner | между мирами |
| `everyone` | все в игре | между мирами |

`Game::entity_visible_to` применяется к broadcast и snapshot.

## 8. Смена хоста и очистка

- Хост — клиент, настроивший игру через `SET_GAME_DATA`.
- При обрыве TCP игрок сохраняется 60 секунд для restore.
- `RESTORE_CONNECTION` проверяет capability, манифест и реестр типов,
  перепривязывает игрока по станции, сбрасывает дедлайн и переносит роль хоста
  на новый client id, если игрок был хостом.
- По истечении окна или при `CLOSE_SOCKET` `replace_host` выбирает первого
  оставшегося игрока в мире (fallback — порядок входа), рассылает
  `HOST_CHANGED` и отправляет новому хосту видимые `ENTITY_SNAPSHOT`.
- При выходе удаляются объекты, у которых delete-access слота равен `owner`;
  объекты `host`/`everyone` переживают смену хоста. Остальным видимым игрокам
  рассылается `ENTITY_REMOVED`.
- Выход только из мира роль хоста не меняет.

Durable state должно жить в replicated objects, а не в Lua locals.

## 9. Лимиты

| Лимит | Значение |
| --- | --- |
| Записи манифеста | 64 |
| Имя/версия мода | 96 / 32 байт |
| requires / dependencies | 64 / 64 |
| op / версия зависимости | 8 / 32 байт |
| Типы объектов | 256 |
| Имя типа / размер реестра | 96 байт / 32767 байт |
| Свойств в схеме/объекте | 64 / 64 |
| Имя/текст свойства | 96 / 256 байт |
| Живых объектов | 4096 |
| Хранимых событий | 4096 |
| Слоты / правила доступа | 64 / 64 |
| Настройки конфигурации | 64 |
| Имя/текст настройки | 64 / 256 байт |
