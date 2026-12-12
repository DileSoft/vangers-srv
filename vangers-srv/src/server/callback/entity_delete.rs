use crate::Server;
use crate::client::ClientID;
use crate::mod_entity::codec;
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum EntityDeleteError {
    #[error("player with client_id `{0}` is not in a game")]
    NotInGame(ClientID),
    #[error("player `{0}` is not in a world")]
    NoWorld(ClientID),
    #[error("entity `{0:?}` does not exist")]
    UnknownEntity(crate::mod_entity::EntityId),
    #[error("entity `{0:?}` is owned by player {1}, not by {2}")]
    NotOwner(crate::mod_entity::EntityId, u8, u8),
    #[error("entity delete payload is malformed: {0}")]
    Malformed(String),
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_EntityDelete {
    fn entity_delete(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_EntityDelete for Server {
    #[tracing::instrument(skip_all)]
    fn entity_delete(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let request = codec::parse_delete(&packet.data)
            .map_err(|error| EntityDeleteError::Malformed(error.to_string()))?;
        let game = self
            .get_mut_game_by_clientid(client_id)
            .ok_or(EntityDeleteError::NotInGame(client_id))?;
        let player = game
            .get_player(client_id)
            .ok_or(EntityDeleteError::NotInGame(client_id))?;
        let bind = player.bind.map(|bind| bind.id()).unwrap_or(0);
        let world = player
            .world
            .as_ref()
            .map(|world| world.borrow().id)
            .ok_or(EntityDeleteError::NoWorld(client_id))?;

        let stored = game
            .mod_entities
            .get(request.id)
            .ok_or(EntityDeleteError::UnknownEntity(request.id))?;
        if stored.owner != bind {
            return Err(EntityDeleteError::NotOwner(request.id, stored.owner, bind).into());
        }
        game.mod_entities.delete(request.id);

        let mut data = Vec::with_capacity(8);
        data.extend_from_slice(&request.id.to_u64().to_le_bytes());
        let packet = Packet::new(Action::ENTITY_REMOVED, &data);
        self.notify_world(client_id, world, &packet, true);
        Ok(OnUpdateOk::Complete)
    }
}
