use ::tracing::warn;

use crate::Server;
use crate::client::ClientID;
use crate::game::EntityOperation;
use crate::mod_entity::codec;
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk, object_rejected};

#[derive(Debug, ::thiserror::Error)]
pub enum EntityDeleteError {
    #[error("player with client_id `{0}` is not in a game")]
    NotInGame(ClientID),
    #[error("entity `{0:?}` does not exist")]
    UnknownEntity(crate::mod_entity::EntityId),
    #[error("client `{0}` is not authoritative to delete object `{1}`")]
    NotAuthoritative(ClientID, String),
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
        let request = match codec::parse_delete(&packet.data) {
            Ok(request) => request,
            Err(error) => {
                warn!(client_id, "rejected malformed object delete: {error}");
                return Ok(OnUpdateOk::Complete);
            }
        };
        let object_id = request.id.to_u64();

        let stored = {
            let Some(game) = self.get_game_by_clientid(client_id) else {
                return Ok(object_rejected(
                    codec::REJECTION_DELETE,
                    0,
                    object_id,
                    "not_authorized",
                    "player is not in a game",
                ));
            };
            let Some(player) = game.get_player(client_id) else {
                return Ok(object_rejected(
                    codec::REJECTION_DELETE,
                    0,
                    object_id,
                    "not_authorized",
                    "player is not attached to the game",
                ));
            };
            let bind = player.bind.map(|bind| bind.id()).unwrap_or(0);
            let Some(stored) = game.mod_entities.get(request.id).cloned() else {
                return Ok(object_rejected(
                    codec::REJECTION_DELETE,
                    0,
                    object_id,
                    "object_not_found",
                    format!("object {object_id} does not exist"),
                ));
            };
            let type_name = game
                .entity_types
                .as_ref()
                .and_then(|types| types.get(stored.type_symbol))
                .map(|entity_type| entity_type.name.clone());
            let Some(type_name) = type_name else {
                return Ok(object_rejected(
                    codec::REJECTION_DELETE,
                    0,
                    object_id,
                    "unknown_object_type",
                    format!("unknown object type symbol {}", stored.type_symbol),
                ));
            };
            if !game.authorize_entity(
                client_id,
                bind,
                EntityOperation::Delete,
                &type_name,
                stored.owner,
            ) {
                return Ok(object_rejected(
                    codec::REJECTION_DELETE,
                    0,
                    object_id,
                    "not_authorized",
                    format!("client is not authorized to delete object `{type_name}`"),
                ));
            }
            stored
        };

        {
            let Some(game) = self.get_mut_game_by_clientid(client_id) else {
                return Ok(OnUpdateOk::Complete);
            };
            game.mod_entities.delete(request.id);
        }

        let mut data = Vec::with_capacity(8);
        data.extend_from_slice(&request.id.to_u64().to_le_bytes());
        let packet = Packet::new(Action::ENTITY_REMOVED, &data);
        self.notify_world_entity(client_id, stored.world as u8, &stored, &packet, true);
        Ok(OnUpdateOk::Complete)
    }
}
