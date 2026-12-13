use ::tracing::info;

use crate::Server;
use crate::client::ClientID;
use crate::game::EntityOperation;
use crate::game_config::Authority;
use crate::mod_entity::EntityStoreError;
use crate::mod_entity::codec;
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk};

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
    Store(#[from] EntityStoreError),
    #[error("client `{0}` is not authoritative to create role `{1}`")]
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
        let request = codec::parse_create(&packet.data)
            .map_err(|error| EntityCreateError::Malformed(error.to_string()))?;
        let game = self
            .get_mut_game_by_clientid(client_id)
            .ok_or(EntityCreateError::NotInGame(client_id))?;
        let types = game
            .entity_types
            .as_ref()
            .ok_or(EntityCreateError::NoTypes(game.id))?
            .clone();
        let player = game
            .get_player(client_id)
            .ok_or(EntityCreateError::NotInGame(client_id))?;
        let bind = player.bind.map(|bind| bind.id()).unwrap_or(0);
        let world = player
            .world
            .as_ref()
            .map(|world| world.borrow().id)
            .ok_or(EntityCreateError::NoWorld(client_id))?;
        let role = game.authority.role_from_state(&request.state).to_owned();
        if request.world != u16::from(world) {
            // Host-authority content may create entities in another stage
            // world. Self/shared roles stay limited to the player's world.
            let host_cross_world = game.host_client_id == Some(client_id)
                && game.authority.rule(&role).create == Authority::Host;
            if !host_cross_world {
                return Err(EntityCreateError::WrongWorld {
                    requested: request.world,
                    actual: world,
                }
                .into());
            }
        }
        if !game.authorize_entity(client_id, bind, EntityOperation::Create, &role, 0) {
            return Err(EntityCreateError::NotAuthoritative(client_id, role).into());
        }

        let id = game.mod_entities.create_sequenced(
            &types,
            request.client_seq,
            request.type_symbol,
            request.type_version,
            bind,
            request.world,
            request.x,
            request.y,
            request.radius,
            request.state,
        )?;
        let entity = game
            .mod_entities
            .get(id)
            .expect("entity was just inserted")
            .clone();
        let packet = Packet::new(Action::ENTITY_CREATED, &codec::serialize_entity(&entity));

        info!(
            client_id,
            entity_id = id.to_u64(),
            type_symbol = entity.type_symbol,
            world = entity.world,
            owner = entity.owner,
            "entity created"
        );
        self.notify_world_entity(client_id, entity.world as u8, &entity, &packet, true);
        Ok(OnUpdateOk::Complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Game, World};
    use crate::game_config::{FieldValue, GameConfig, GameConfigField};
    use crate::mod_entity::{EntityType, EntityTypeRegistry};
    use crate::player::Player;
    use crate::server::callback::entity_delete::EntityDeleteError;
    use crate::server::callback::entity_delete::OnUpdate_EntityDelete;
    use crate::server::callback::entity_update::EntityUpdateError;
    use crate::server::callback::entity_update::OnUpdate_EntityUpdate;

    fn field(value: i64) -> Vec<GameConfigField> {
        vec![GameConfigField {
            name: "index".to_owned(),
            value: FieldValue::Int(value),
        }]
    }

    fn text_field(name: &str, value: &str) -> GameConfigField {
        GameConfigField {
            name: name.to_owned(),
            value: FieldValue::Text(value.to_owned()),
        }
    }

    fn role_state(role: &str) -> Vec<GameConfigField> {
        vec![
            GameConfigField {
                name: "index".to_owned(),
                value: FieldValue::Int(1),
            },
            text_field("role", role),
        ]
    }

    fn create_packet(client_seq: u32, role: &str) -> Packet {
        let create = codec::EntityCreateRequest {
            client_seq,
            type_symbol: 0,
            type_version: 1,
            world: 3,
            x: 10,
            y: 20,
            radius: 4,
            state: role_state(role),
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

    fn install_authority(srv: &mut Server, host: ClientID, fields: Vec<GameConfigField>) {
        let mut config = GameConfig {
            mode_name: "example:test".to_owned(),
            mode_version: 1,
            rng_seed: 0,
            rules_hash: 0,
            fields,
        };
        config.recompute_hash();
        let policy = config.authority_policy().unwrap();
        let game = srv.games.get_mut(&1).unwrap();
        game.game_config = Some(config);
        game.authority = policy;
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
        game.entity_types = Some(
            EntityTypeRegistry::seal(vec![EntityType {
                name: "example:beacon".to_owned(),
                version: 1,
                flags: 0,
                content_hash: 0,
                state_schema: Vec::new(),
            }])
            .unwrap(),
        );
        srv.games.insert(1, game);
        srv
    }

    #[test]
    fn create_update_and_delete_keep_server_state_in_sync() {
        let mut srv = setup();
        let create = codec::EntityCreateRequest {
            client_seq: 1,
            type_symbol: 0,
            type_version: 1,
            world: 3,
            x: 10,
            y: 20,
            radius: 4,
            state: field(7),
        };
        srv.entity_create(
            &Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&create)),
            7,
        )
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
            state: field(8),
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

    fn checkpoint_authority() -> Vec<GameConfigField> {
        vec![
            text_field("authority", "self"),
            text_field("authority.role_field", "role"),
            text_field("authority.checkpoint.create", "host"),
            text_field("authority.checkpoint.update", "host"),
            text_field("authority.checkpoint.delete", "host"),
        ]
    }

    #[test]
    fn host_can_create_stage_entities_in_another_world() {
        let mut srv = setup();
        install_authority(&mut srv, 7, checkpoint_authority());
        let create = codec::EntityCreateRequest {
            client_seq: 1,
            type_symbol: 0,
            type_version: 1,
            world: 4,
            x: 10,
            y: 20,
            radius: 4,
            state: role_state("checkpoint"),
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
        install_authority(&mut srv, 7, checkpoint_authority());
        let create = codec::EntityCreateRequest {
            client_seq: 1,
            type_symbol: 0,
            type_version: 1,
            world: 4,
            x: 10,
            y: 20,
            radius: 4,
            state: role_state("checkpoint"),
        };
        let error = srv
            .entity_create(
                &Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&create)),
                8,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::EntityCreateError(EntityCreateError::WrongWorld {
                requested: 4,
                actual: 3
            })
        ));
    }

    #[test]
    fn host_authority_rejects_non_host_creates() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        install_authority(&mut srv, 7, checkpoint_authority());

        let error = srv
            .entity_create(&create_packet(1, "checkpoint"), 8)
            .unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::EntityCreateError(EntityCreateError::NotAuthoritative(8, _))
        ));
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 0);

        srv.entity_create(&create_packet(2, "checkpoint"), 7)
            .unwrap();
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 1);
    }

    #[test]
    fn host_authority_rejects_non_host_updates_and_deletes() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        install_authority(&mut srv, 7, checkpoint_authority());
        srv.entity_create(&create_packet(1, "checkpoint"), 7)
            .unwrap();
        let id = only_id(&srv);

        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            state: role_state("checkpoint"),
        };
        let error = srv
            .entity_update(
                &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
                8,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::EntityUpdateError(EntityUpdateError::NotAuthoritative(8, _))
        ));
        srv.entity_update(
            &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
            7,
        )
        .unwrap();

        let delete = Packet::new(
            Action::ENTITY_DELETE,
            &codec::serialize_delete(codec::EntityDeleteRequest { id }),
        );
        let error = srv.entity_delete(&delete, 8).unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::EntityDeleteError(EntityDeleteError::NotAuthoritative(8, _))
        ));
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 1);
        srv.entity_delete(&delete, 7).unwrap();
        assert_eq!(srv.games.get(&1).unwrap().mod_entities.len(), 0);
    }

    #[test]
    fn self_authority_rejects_cross_owner_updates() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        srv.entity_create(&create_packet(1, "progress"), 7).unwrap();
        let id = only_id(&srv);
        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            state: role_state("progress"),
        };
        let error = srv
            .entity_update(
                &Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
                8,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::EntityUpdateError(EntityUpdateError::NotAuthoritative(8, _))
        ));
        assert_eq!(
            srv.games.get(&1).unwrap().mod_entities.get(id).unwrap().x,
            10
        );
    }

    #[test]
    fn shared_authority_allows_cross_owner_updates() {
        let mut srv = setup();
        attach_player(&mut srv, 8);
        install_authority(&mut srv, 7, vec![text_field("authority", "shared")]);
        srv.entity_create(&create_packet(1, "progress"), 7).unwrap();
        let id = only_id(&srv);
        let update = codec::EntityUpdateRequest {
            id,
            revision: 1,
            x: 11,
            y: 21,
            radius: 4,
            state: role_state("progress"),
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
        game.entity_types = Some(
            EntityTypeRegistry::seal(vec![EntityType {
                name: "example:beacon".to_owned(),
                version: 1,
                flags: 0,
                content_hash: 0,
                state_schema: Vec::new(),
            }])
            .unwrap(),
        );
        srv.games.insert(1, game);

        let create = |seq: u32, visibility: &str| codec::EntityCreateRequest {
            client_seq: seq,
            type_symbol: 0,
            type_version: 1,
            world: 3,
            x: 10,
            y: 20,
            radius: 4,
            state: vec![text_field("visibility", visibility)],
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
                &codec::serialize_create(&create(1, "owner")),
            ),
            7,
        )
        .unwrap();
        assert_eq!(drain(&mut first_rx), 1, "owner receives its entity");
        assert_eq!(drain(&mut second_rx), 0, "owner-only entity is hidden");

        srv.entity_create(
            &Packet::new(
                Action::ENTITY_CREATE,
                &codec::serialize_create(&create(2, "world")),
            ),
            7,
        )
        .unwrap();
        assert_eq!(drain(&mut first_rx), 1);
        assert_eq!(drain(&mut second_rx), 1, "world entity is relayed");
    }
}
