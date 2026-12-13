use ::tracing::info;

use crate::Server;
use crate::client::ClientID;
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
        if request.world != u16::from(world) {
            return Err(EntityCreateError::WrongWorld {
                requested: request.world,
                actual: world,
            }
            .into());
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
        self.notify_world(client_id, world, &packet, true);
        Ok(OnUpdateOk::Complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Game, World};
    use crate::game_config::{FieldValue, GameConfigField};
    use crate::mod_entity::{EntityType, EntityTypeRegistry};
    use crate::player::Player;
    use crate::server::callback::entity_delete::OnUpdate_EntityDelete;
    use crate::server::callback::entity_update::OnUpdate_EntityUpdate;

    fn field(value: i64) -> Vec<GameConfigField> {
        vec![GameConfigField {
            name: "index".to_owned(),
            value: FieldValue::Int(value),
        }]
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
}
