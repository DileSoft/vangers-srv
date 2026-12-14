use ::tracing::warn;

use crate::Server;
use crate::client::ClientID;
use crate::game::EntityOperation;
use crate::mod_entity::Visibility;
use crate::mod_entity::codec;
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk, object_rejected};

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
    #[error("client `{0}` is not authoritative to update object `{1}`")]
    NotAuthoritative(ClientID, String),
    #[error("entity `{0:?}` belongs to world {1}, player is in world {2}")]
    WrongWorld(crate::mod_entity::EntityId, u16, u8),
    #[error("entity update payload is malformed: {0}")]
    Malformed(String),
    #[error("entity store: {0}")]
    Store(#[from] crate::mod_entity::EntityStoreError),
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
        let request = match codec::parse_update(&packet.data) {
            Ok(request) => request,
            Err(error) => {
                warn!(client_id, "rejected malformed object update: {error}");
                return Ok(OnUpdateOk::Complete);
            }
        };
        let object_id = request.id.to_u64();

        let (types, stored) = {
            let Some(game) = self.get_game_by_clientid(client_id) else {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "not_authorized",
                    "player is not in a game",
                ));
            };
            let Some(types) = game.entity_types.clone() else {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "not_authorized",
                    "game has no sealed object type registry",
                ));
            };
            let Some(player) = game.get_player(client_id) else {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "not_authorized",
                    "player is not attached to the game",
                ));
            };
            let bind = player.bind.map(|bind| bind.id()).unwrap_or(0);
            let Some(world) = player.world.as_ref().map(|world| world.borrow().id) else {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "property_violation",
                    "player is not in a world",
                ));
            };
            let Some(stored) = game.mod_entities.get(request.id).cloned() else {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "object_not_found",
                    format!("object {object_id} does not exist"),
                ));
            };
            let Some(entity_type) = types.get(stored.type_symbol) else {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "unknown_object_type",
                    format!("unknown object type symbol {}", stored.type_symbol),
                ));
            };
            let type_name = entity_type.name.clone();
            if stored.visible_to == Visibility::SameWorld && stored.world != u16::from(world) {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "property_violation",
                    format!(
                        "object `{type_name}` belongs to world {}, player is in world {}",
                        stored.world, world
                    ),
                ));
            }
            if !game.authorize_entity(
                client_id,
                bind,
                EntityOperation::Update,
                &type_name,
                stored.owner,
            ) {
                return Ok(object_rejected(
                    codec::REJECTION_UPDATE,
                    0,
                    object_id,
                    "not_authorized",
                    format!("client is not authorized to update object `{type_name}`"),
                ));
            }
            (types, stored)
        };
        let _ = stored;
        let updated = {
            let Some(game) = self.get_mut_game_by_clientid(client_id) else {
                return Ok(OnUpdateOk::Complete);
            };
            game.mod_entities.update(
                &types,
                request.id,
                request.revision,
                request.x,
                request.y,
                request.radius,
                request.visible_to,
                request.team,
                request.properties,
            )
        };
        if let Err(error) = updated {
            return Ok(object_rejected(
                codec::REJECTION_UPDATE,
                0,
                object_id,
                error.rejection_code(),
                error.to_string(),
            ));
        }
        let entity = {
            let Some(game) = self.get_game_by_clientid(client_id) else {
                return Ok(OnUpdateOk::Complete);
            };
            match game.mod_entities.get(request.id) {
                Some(entity) => entity.clone(),
                None => return Ok(OnUpdateOk::Complete),
            }
        };
        let packet = Packet::new(Action::ENTITY_UPDATED, &codec::serialize_entity(&entity));
        self.notify_world_entity(client_id, entity.world as u8, &entity, &packet, true);
        Ok(OnUpdateOk::Complete)
    }
}
