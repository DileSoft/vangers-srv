use crate::Server;
use crate::client::ClientID;
use crate::mod_entity::EntityStoreError;
use crate::mod_entity::codec;
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum EntityUpdateError {
    #[error("player with client_id `{0}` is not in a game")]
    NotInGame(ClientID),
    #[error("player `{0}` has no entity type registry")]
    NoTypes(ClientID),
    #[error("player `{0}` is not in a world")]
    NoWorld(ClientID),
    #[error("entity `{0:?}` does not exist")]
    UnknownEntity(crate::mod_entity::EntityId),
    #[error("entity `{0:?}` is owned by player {1}, not by {2}")]
    NotOwner(crate::mod_entity::EntityId, u8, u8),
    #[error("entity `{0:?}` belongs to world {1}, player is in world {2}")]
    WrongWorld(crate::mod_entity::EntityId, u16, u8),
    #[error("entity update payload is malformed: {0}")]
    Malformed(String),
    #[error("entity store: {0}")]
    Store(#[from] EntityStoreError),
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_EntityUpdate {
    fn entity_update(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_EntityUpdate for Server {
    #[tracing::instrument(skip_all)]
    fn entity_update(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let request = codec::parse_update(&packet.data)
            .map_err(|error| EntityUpdateError::Malformed(error.to_string()))?;
        let game = self
            .get_mut_game_by_clientid(client_id)
            .ok_or(EntityUpdateError::NotInGame(client_id))?;
        let types = game
            .entity_types
            .as_ref()
            .ok_or(EntityUpdateError::NoTypes(client_id))?
            .clone();
        let player = game
            .get_player(client_id)
            .ok_or(EntityUpdateError::NotInGame(client_id))?;
        let bind = player.bind.map(|bind| bind.id()).unwrap_or(0);
        let world = player
            .world
            .as_ref()
            .map(|world| world.borrow().id)
            .ok_or(EntityUpdateError::NoWorld(client_id))?;

        let stored = game
            .mod_entities
            .get(request.id)
            .ok_or(EntityUpdateError::UnknownEntity(request.id))?;
        if stored.owner != bind {
            return Err(EntityUpdateError::NotOwner(request.id, stored.owner, bind).into());
        }
        if stored.world != u16::from(world) {
            return Err(EntityUpdateError::WrongWorld(request.id, stored.world, world).into());
        }

        game.mod_entities.update(
            &types,
            request.id,
            request.revision,
            request.x,
            request.y,
            request.radius,
            request.state,
        )?;
        let entity = game
            .mod_entities
            .get(request.id)
            .expect("entity was just updated")
            .clone();
        let packet = Packet::new(Action::ENTITY_UPDATED, &codec::serialize_entity(&entity));
        self.notify_world(client_id, world, &packet, true);
        Ok(OnUpdateOk::Complete)
    }
}
