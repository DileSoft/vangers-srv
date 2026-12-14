use ::tracing::{info, warn};

use crate::Server;
use crate::client::ClientID;
use crate::game::EntityOperation;
use crate::game_config::{Access, GameOperation};
use crate::mod_entity::codec;
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk, object_rejected};

#[derive(Debug, ::thiserror::Error)]
pub enum EntityCreateError {
    #[error("player with client_id `{0}` is not in a game")]
    NotInGame(ClientID),
    #[error("game `{0}` has no sealed entity type registry")]
    NoTypes(u32),
    #[error("player `{0}` is not in a world")]
    NoWorld(ClientID),
    #[error("entity world {requested} does not match player world {actual}")]
    WrongWorld { requested: u16, actual: u8 },
    #[error("entity store: {0}")]
    Store(#[from] crate::mod_entity::EntityStoreError),
    #[error("client `{0}` is not authoritative to create object `{1}`")]
    NotAuthoritative(ClientID, String),
    #[error("entity create payload is malformed: {0}")]
    Malformed(String),
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_EntityCreate {
    fn entity_create(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_EntityCreate for Server {
    #[tracing::instrument(skip_all)]
    fn entity_create(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let request = match codec::parse_create(&packet.data) {
            Ok(request) => request,
            Err(error) => {
                warn!(client_id, "rejected malformed object create: {error}");
                return Ok(OnUpdateOk::Complete);
            }
        };
        let seq = request.client_seq;

        let prepared = {
            let Some(game) = self.get_game_by_clientid(client_id) else {
                return Ok(object_rejected(
                    codec::REJECTION_CREATE,
                    seq,
                    0,
                    "not_authorized",
                    "player is not in a game",
                ));
            };
            let Some(types) = game.entity_types.clone() else {
                return Ok(object_rejected(
                    codec::REJECTION_CREATE,
                    seq,
                    0,
                    "not_authorized",
                    "game has no sealed object type registry",
                ));
            };
            let Some(player) = game.get_player(client_id) else {
                return Ok(object_rejected(
                    codec::REJECTION_CREATE,
                    seq,
                    0,
                    "not_authorized",
                    "player is not attached to the game",
                ));
            };
            let bind = player.bind.map(|bind| bind.id()).unwrap_or(0);
            let world = player
                .world
                .as_ref()
                .map(|world| world.borrow().id)
                .ok_or(EntityCreateError::NoWorld(client_id));
            let world = match world {
                Ok(world) => world,
                Err(error) => {
                    return Ok(object_rejected(
                        codec::REJECTION_CREATE,
                        seq,
                        0,
                        "property_violation",
                        error.to_string(),
                    ));
                }
            };
            let entity_type = match types.get(request.type_symbol) {
                Some(entity_type) => entity_type,
                None => {
                    return Ok(object_rejected(
                        codec::REJECTION_CREATE,
                        seq,
                        0,
                        "unknown_object_type",
                        format!("unknown object type symbol {}", request.type_symbol),
                    ));
                }
            };
            if entity_type.version != request.type_version {
                return Ok(object_rejected(
                    codec::REJECTION_CREATE,
                    seq,
                    0,
                    "unknown_object_type",
                    format!(
                        "object type `{}` version expected {}, got {}",
                        entity_type.name, entity_type.version, request.type_version
                    ),
                ));
            }
            let type_name = entity_type.name.clone();
            if request.world != u16::from(world) {
                let host_cross_world = game.host_client_id == Some(client_id)
                    && game
                        .game_config
                        .as_ref()
                        .map(|config| {
                            config.effective_access(&type_name, GameOperation::Create)
                                == Access::Host
                        })
                        .unwrap_or(false);
                if !host_cross_world {
                    return Ok(object_rejected(
                        codec::REJECTION_CREATE,
                        seq,
                        0,
                        "property_violation",
                        format!(
                            "object world {} does not match player world {}",
                            request.world, world
                        ),
                    ));
                }
            }
            if !game.authorize_entity(client_id, bind, EntityOperation::Create, &type_name, 0) {
                return Ok(object_rejected(
                    codec::REJECTION_CREATE,
                    seq,
                    0,
                    "not_authorized",
                    format!("client is not authorized to create object `{type_name}`"),
                ));
            }
            (types, bind, type_name)
        };
        let (types, bind, type_name) = prepared;
        let created = {
            let Some(game) = self.get_mut_game_by_clientid(client_id) else {
                return Ok(OnUpdateOk::Complete);
            };
            game.mod_entities.create_sequenced(
                &types,
                request.client_seq,
                request.type_symbol,
                request.type_version,
                bind,
                request.world,
                request.x,
                request.y,
                request.radius,
                request.visible_to,
                request.team,
                request.properties,
            )
        };
        let id = match created {
            Ok(id) => id,
            Err(error) => {
                return Ok(object_rejected(
                    codec::REJECTION_CREATE,
                    seq,
                    0,
                    error.rejection_code(),
                    error.to_string(),
                ));
            }
        };
        let entity = {
            let Some(game) = self.get_game_by_clientid(client_id) else {
                return Ok(OnUpdateOk::Complete);
            };
            match game.mod_entities.get(id) {
                Some(entity) => entity.clone(),
                None => return Ok(OnUpdateOk::Complete),
            }
        };
        let packet = Packet::new(
            Action::ENTITY_CREATED,
            &codec::serialize_created(seq, &entity),
        );
        info!(
            client_id,
            entity_id = id.to_u64(),
            type_symbol = entity.type_symbol,
            object_type = %type_name,
            world = entity.world,
            owner = entity.owner,
            "object created"
        );
        self.notify_world_entity(client_id, entity.world as u8, &entity, &packet, true);
        Ok(OnUpdateOk::Complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Game, World};
    use crate::game_config::{
        FieldValue, GameConfig, GameConfigAccess, GameConfigSettingSchema, GameConfigSettingValue,
        GameConfigSlot,
    };
    use crate::mod_entity::{EntityType, EntityTypeRegistry, Visibility};
    use crate::player::Player;
    use crate::server::callback::entity_delete::OnUpdate_EntityDelete;
    use crate::server::callback::entity_update::OnUpdate_EntityUpdate;

    fn int_field(value: i64) -> Vec<crate::game_config::GameConfigField> {
        vec![crate::game_config::GameConfigField {
            name: "index".to_owned(),
            value: FieldValue::Int(value),
        }]
    }

    fn text_field(name: &str, value: &str) -> crate::game_config::GameConfigField {
        crate::game_config::GameConfigField {
            name: name.to_owned(),
            value: FieldValue::Text(value.to_owned()),
        }
    }

    fn make_type(name: &str, schema: Vec<crate::mod_entity::EntityFieldSchema>) -> EntityType {
        let mut entity_type = EntityType {
            name: name.to_owned(),
            version: 1,
            visible_to: Visibility::SameWorld,
            team: None,
            content_hash: 0,
            properties: schema,
        };
        entity_type.content_hash =
            crate::mod_entity::compute_object_type_content_hash(&entity_type);
        entity_type
    }

    fn create_packet(seq: u32, properties: Vec<crate::game_config::GameConfigField>) -> Packet {
        let create = codec::EntityCreateRequest {
            client_seq: seq,
            type_symbol: 0,
            type_version: 1,
            world: 3,
            x: 10,
            y: 20,
            radius: 4,
            visible_to: Visibility::SameWorld,
            team: None,
            properties,
        };
        Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&create))
    }

    fn attach_player(srv: &mut Server, client_id: ClientID) {
        srv.clients
            .push(crate::client::test_client_with_id(client_id));
        let game = srv.games.get_mut(&1).unwrap();
        game.attach_player(Player::new(client_id));
        let world = std::rc::Rc::clone(&game.worlds[0]);
        game.place_player(client_id, &world.borrow());
    }

    fn install_access_config(
        srv: &mut Server,
        host: ClientID,
        object_name: &str,
        create: Access,
        update: Access,
        delete: Access,
    ) {
        let config = GameConfig {
            mode_name: "example:test".to_owned(),
            mode_version: 1,
            slots: vec![GameConfigSlot {
                slot: "thing".to_owned(),
                object_name: object_name.to_owned(),
            }],
            access: vec![GameConfigAccess {
                slot: "thing".to_owned(),
                create,
                update,
                delete,
            }],
            default_access: Access::Owner,
            settings_schema: vec![GameConfigSettingSchema {
                name: "count".to_owned(),
                field_type: 1,
                min_value: 0,
                max_value: 10,
                max_text: 256,
            }],
            settings_values: vec![GameConfigSettingValue {
                name: "count".to_owned(),
                field_type: 1,
                int_value: 1,
                text_value: String::new(),
            }],
            mod_schema_hash: 1,
            behavior_hash: 2,
            rules_hash: 0,
        };
        let game = srv.games.get_mut(&1).unwrap();
        game.game_config = Some(config);
        game.host_client_id = Some(host);
    }

    fn only_id(srv: &Server) -> crate::mod_entity::EntityId {
        srv.games.get(&1).unwrap().mod_entities.snapshot(3)[0].id
    }

    fn setup() -> Server {
        let mut srv = Server::new(Default::default());
        let client_id = 7;
        srv.clients
            .push(crate::client::test_client_with_id(client_id));
        let mut game = Game::new(1);
        game.attach_player(Player::new(client_id));
        let world = std::rc::Rc::new(std::cell::RefCell::new(World::new(3, 1000)));
        game.worlds.push(std::rc::Rc::clone(&world));
        game.place_player(client_id, &world.borrow());
        game.entity_types =
            Some(EntityTypeRegistry::seal(vec![make_type("example:beacon", Vec::new())]).unwrap());
        srv.games.insert(1, game);
        srv
    }

    #[test]
    fn create_update_and_delete_keep_server_state_in_sync() {
        let mut srv = setup();
        srv.entity_create(&create_packet(1, int_field(7)), 7)
            .unwrap();
        let game = srv.games.get(&1).unwrap();
        assert_eq!(game.mod_entities.len(), 1);
        let id = game.mod_entities.snapshot(3)[0].id;

        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(8),
        };
        srv.entity_update(
            &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
            7,
        )
        .unwrap();
        assert_eq!(
            srv.games.get(&1).unwrap().mod_entities.get(id).unwrap().x,
            11
        );

        srv.entity_delete(
            &Packet::new(
                Action::ENTITY_DELETE,
                &codec::serialize_delete(codec::EntityDeleteRequest { id }),
            ),
            7,
        )
        .unwrap();
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 0);
    }

    #[test]
    fn stale_revision_unknown_object_and_unknown_type_rejections() {
        let mut srv = setup();
        srv.entity_create(&create_packet(1, int_field(1)), 7)
            .unwrap();
        let id = only_id(&srv);

        let stale_update = codec::EntityUpdateRequest {
            id,
            revision: 99,
            x: 1,
            y: 2,
            radius: 1,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(2),
        };
        match srv
            .entity_update(
                &Packet::new(
                    Action::ENTITY_UPDATE,
                    &codec::serialize_update(&stale_update),
                ),
                7,
            )
            .unwrap()
        {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::OBJECT_REJECTED);
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.operation, codec::REJECTION_UPDATE);
                assert_eq!(rejection.object_id, id.to_u64());
                assert_eq!(rejection.code, "stale_revision");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(
            srv.games
                .get(&1)
                .unwrap()
                .mod_entities
                .get(id)
                .unwrap()
                .revision,
            1
        );

        let missing = crate::mod_entity::EntityId {
            index: 999,
            generation: 1,
        };
        let missing_update = codec::EntityUpdateRequest {
            id: missing,
            revision: 1,
            x: 0,
            y: 0,
            radius: 1,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(1),
        };
        match srv
            .entity_update(
                &Packet::new(
                    Action::ENTITY_UPDATE,
                    &codec::serialize_update(&missing_update),
                ),
                7,
            )
            .unwrap()
        {
            OnUpdateOk::Response(packet) => {
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.code, "object_not_found");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        let missing_delete = Packet::new(
            Action::ENTITY_DELETE,
            &codec::serialize_delete(codec::EntityDeleteRequest { id: missing }),
        );
        match srv.entity_delete(&missing_delete, 7).unwrap() {
            OnUpdateOk::Response(packet) => {
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.operation, codec::REJECTION_DELETE);
                assert_eq!(rejection.code, "object_not_found");
            }
            other => panic!("unexpected response: {other:?}"),
        }

        let bad_version = codec::EntityCreateRequest {
            client_seq: 77,
            type_symbol: 0,
            type_version: 9,
            world: 3,
            x: 0,
            y: 0,
            radius: 1,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: vec![],
        };
        match srv
            .entity_create(
                &Packet::new(
                    Action::ENTITY_CREATE,
                    &codec::serialize_create(&bad_version),
                ),
                7,
            )
            .unwrap()
        {
            OnUpdateOk::Response(packet) => {
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.code, "unknown_object_type");
                assert_eq!(rejection.client_seq, 77);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn host_can_create_stage_objects_in_another_world() {
        let mut srv = setup();
        install_access_config(
            &mut srv,
            7,
            "example:beacon",
            Access::Host,
            Access::Host,
            Access::Host,
        );
        let create = codec::EntityCreateRequest {
            client_seq: 1,
            type_symbol: 0,
            type_version: 1,
            world: 4,
            x: 10,
            y: 20,
            radius: 4,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(1),
        };
        srv.entity_create(
            &Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&create)),
            7,
        )
        .unwrap();
        let game = srv.games.get(&1).unwrap();
        assert_eq!(game.mod_entities.all().len(), 1);
        assert_eq!(game.mod_entities.all()[0].world, 4);
    }

    #[test]
    fn non_host_cannot_create_in_another_world() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        install_access_config(
            &mut srv,
            7,
            "example:beacon",
            Access::Host,
            Access::Host,
            Access::Host,
        );
        let create = codec::EntityCreateRequest {
            client_seq: 1,
            type_symbol: 0,
            type_version: 1,
            world: 4,
            x: 10,
            y: 20,
            radius: 4,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(1),
        };
        let result = srv
            .entity_create(
                &Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&create)),
                8,
            )
            .unwrap();
        match result {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::OBJECT_REJECTED);
                assert_eq!(
                    codec::parse_rejected(&packet.data).unwrap().code,
                    "property_violation"
                );
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn host_authority_rejects_non_host_creates() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        install_access_config(
            &mut srv,
            7,
            "example:beacon",
            Access::Host,
            Access::Host,
            Access::Host,
        );

        let rejected = srv
            .entity_create(&create_packet(1, int_field(1)), 8)
            .unwrap();
        match rejected {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::OBJECT_REJECTED);
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.operation, codec::REJECTION_CREATE);
                assert_eq!(rejection.client_seq, 1);
                assert_eq!(rejection.code, "not_authorized");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 0);

        srv.entity_create(&create_packet(2, int_field(1)), 7)
            .unwrap();
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 1);
    }

    #[test]
    fn host_authority_rejects_non_host_updates_and_deletes() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        install_access_config(
            &mut srv,
            7,
            "example:beacon",
            Access::Host,
            Access::Host,
            Access::Host,
        );
        srv.entity_create(&create_packet(1, int_field(1)), 7)
            .unwrap();
        let id = only_id(&srv);

        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(2),
        };
        let rejected = srv
            .entity_update(
                &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
                8,
            )
            .unwrap();
        match rejected {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::OBJECT_REJECTED);
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.operation, codec::REJECTION_UPDATE);
                assert_eq!(rejection.object_id, id.to_u64());
                assert_eq!(rejection.code, "not_authorized");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        srv.entity_update(
            &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
            7,
        )
        .unwrap();

        let delete = Packet::new(
            Action::ENTITY_DELETE,
            &codec::serialize_delete(codec::EntityDeleteRequest { id }),
        );
        let rejected = srv.entity_delete(&delete, 8).unwrap();
        match rejected {
            OnUpdateOk::Response(packet) => {
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.operation, codec::REJECTION_DELETE);
                assert_eq!(rejection.code, "not_authorized");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 1);
        srv.entity_delete(&delete, 7).unwrap();
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 0);
    }

    #[test]
    fn owner_authority_rejects_cross_owner_updates_and_allows_owner() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        srv.entity_create(&create_packet(1, int_field(1)), 7)
            .unwrap();
        let id = only_id(&srv);
        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(2),
        };
        let rejected = srv
            .entity_update(
                &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
                8,
            )
            .unwrap();
        match rejected {
            OnUpdateOk::Response(packet) => {
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.code, "not_authorized");
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(
            srv.games.get(&1).unwrap().mod_entities.get(id).unwrap().x,
            10
        );
        srv.entity_update(
            &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
            7,
        )
        .unwrap();
        assert_eq!(
            srv.games.get(&1).unwrap().mod_entities.get(id).unwrap().x,
            11
        );
    }

    #[test]
    fn shared_authority_allows_cross_owner_updates() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        install_access_config(
            &mut srv,
            7,
            "example:beacon",
            Access::Owner,
            Access::Everyone,
            Access::Owner,
        );
        srv.entity_create(&create_packet(1, int_field(1)), 7)
            .unwrap();
        let id = only_id(&srv);
        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: int_field(2),
        };
        srv.entity_update(
            &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
            8,
        )
        .unwrap();
        assert_eq!(
            srv.games.get(&1).unwrap().mod_entities.get(id).unwrap().x,
            11
        );
    }

    #[test]
    fn duplicate_sequence_is_idempotent_and_created_carries_client_seq() {
        use crate::client::test_client_with_queue;

        let mut srv = Server::new(Default::default());
        let (first, mut first_rx) = test_client_with_queue(7, 16);
        srv.clients.push(first);
        let mut game = Game::new(1);
        game.attach_player(Player::new(7));
        let world = std::rc::Rc::new(std::cell::RefCell::new(World::new(3, 1000)));
        game.worlds.push(std::rc::Rc::clone(&world));
        game.place_player(7, &world.borrow());
        game.entity_types =
            Some(EntityTypeRegistry::seal(vec![make_type("example:beacon", Vec::new())]).unwrap());
        srv.games.insert(1, game);

        srv.entity_create(&create_packet(55, int_field(1)), 7)
            .unwrap();
        let first_packet = first_rx.try_recv().unwrap();
        assert_eq!(first_packet[2], Action::ENTITY_CREATED as u8);
        let (seq, record) = codec::parse_created(&first_packet[3..]).unwrap();
        assert_eq!(seq, 55);
        assert_eq!(record.type_symbol, 0);

        srv.entity_create(&create_packet(55, int_field(9)), 7)
            .unwrap();
        let duplicate = first_rx.try_recv().unwrap();
        assert_eq!(duplicate[2], Action::ENTITY_CREATED as u8);
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 1);
        assert_eq!(
            srv.games.get(&1).unwrap().mod_entities.all()[0].properties,
            int_field(1)
        );
    }

    #[test]
    fn property_violations_are_rejected_with_codes() {
        let mut srv = setup();
        let registry = EntityTypeRegistry::seal(vec![make_type(
            "example:typed",
            vec![
                crate::mod_entity::EntityFieldSchema {
                    name: "index".to_owned(),
                    field_type: crate::mod_entity::EntityFieldType::Int,
                    min_value: 0,
                    max_value: 5,
                    max_text: 256,
                    required: true,
                    opaque: false,
                },
                crate::mod_entity::EntityFieldSchema {
                    name: "role".to_owned(),
                    field_type: crate::mod_entity::EntityFieldType::Text,
                    min_value: 0,
                    max_value: 0,
                    max_text: 16,
                    required: false,
                    opaque: false,
                },
            ],
        )])
        .unwrap();
        let world = std::rc::Rc::clone(&srv.games.get(&1).unwrap().worlds[0]);
        let game = srv.games.get_mut(&1).unwrap();
        game.entity_types = Some(registry);
        let _ = world;
        let missing = Packet::new(
            Action::ENTITY_CREATE,
            &codec::serialize_create(&codec::EntityCreateRequest {
                client_seq: 3,
                type_symbol: 0,
                type_version: 1,
                world: 3,
                x: 0,
                y: 0,
                radius: 1,
                visible_to: Visibility::SameWorld,
                team: None,
                properties: vec![text_field("role", "checkpoint")],
            }),
        );
        match srv.entity_create(&missing, 7).unwrap() {
            OnUpdateOk::Response(packet) => {
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.code, "property_violation");
                assert_eq!(rejection.client_seq, 3);
            }
            other => panic!("unexpected response: {other:?}"),
        }
        let unknown = codec::EntityCreateRequest {
            client_seq: 4,
            type_symbol: 9,
            type_version: 1,
            world: 3,
            x: 0,
            y: 0,
            radius: 1,
            visible_to: Visibility::SameWorld,
            team: None,
            properties: vec![],
        };
        match srv
            .entity_create(
                &Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&unknown)),
                7,
            )
            .unwrap()
        {
            OnUpdateOk::Response(packet) => {
                let rejection = codec::parse_rejected(&packet.data).unwrap();
                assert_eq!(rejection.code, "unknown_object_type");
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn owner_visibility_filters_entity_create_relay() {
        use crate::client::test_client_with_queue;

        let mut srv = Server::new(Default::default());
        let (first, mut first_rx) = test_client_with_queue(7, 16);
        let (second, mut second_rx) = test_client_with_queue(8, 16);
        srv.clients.push(first);
        srv.clients.push(second);

        let mut game = Game::new(1);
        game.attach_player(Player::new(7));
        game.attach_player(Player::new(8));
        let world = std::rc::Rc::new(std::cell::RefCell::new(World::new(3, 1000)));
        game.worlds.push(std::rc::Rc::clone(&world));
        game.place_player(7, &world.borrow());
        game.place_player(8, &world.borrow());
        game.entity_types =
            Some(EntityTypeRegistry::seal(vec![make_type("example:beacon", Vec::new())]).unwrap());
        srv.games.insert(1, game);

        let create = |seq: u32, visibility: Visibility| codec::EntityCreateRequest {
            client_seq: seq,
            type_symbol: 0,
            type_version: 1,
            world: 3,
            x: 10,
            y: 20,
            radius: 4,
            visible_to: visibility,
            team: None,
            properties: vec![],
        };
        let drain = |rx: &mut tokio::sync::mpsc::Receiver<Vec<u8>>| {
            let mut created = 0;
            while let Ok(bytes) = rx.try_recv() {
                if bytes.len() >= 3 && bytes[2] == Action::ENTITY_CREATED as u8 {
                    created += 1;
                }
            }
            created
        };

        srv.entity_create(
            &Packet::new(
                Action::ENTITY_CREATE,
                &codec::serialize_create(&create(1, Visibility::Owner)),
            ),
            7,
        )
        .unwrap();
        assert_eq!(drain(&mut first_rx), 1, "owner receives its object");
        assert_eq!(drain(&mut second_rx), 0, "owner-only object is hidden");

        srv.entity_create(
            &Packet::new(
                Action::ENTITY_CREATE,
                &codec::serialize_create(&create(2, Visibility::SameWorld)),
            ),
            7,
        )
        .unwrap();
        assert_eq!(drain(&mut first_rx), 1);
        assert_eq!(drain(&mut second_rx), 1, "same-world object is relayed");
    }
}
