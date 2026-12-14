use ::tracing::warn;

use crate::Server;
use crate::client::ClientID;
use crate::mod_entity::codec::{self, EntityTypeAck};
use crate::protocol::{Action, Packet};
use crate::utils::slice_le_to_i32;

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum EntityTypesError {
    #[error("client `{0}` not found")]
    ClientNotFound(ClientID),
    #[error("client `{0}` is already in a game")]
    InGame(ClientID),
    #[error("client `{0}` does not support VANGERS-OBJECTS/4")]
    CapabilityMissing(ClientID),
    #[error("entity type registry payload is malformed: {0}")]
    Malformed(String),
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_EntityTypes {
    fn entity_types(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_EntityTypes for Server {
    #[tracing::instrument(skip_all)]
    fn entity_types(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let rejected = |message: &str| {
            warn!(client_id, "rejected object type registry: {message}");
            OnUpdateOk::Response(Packet::new(
                Action::ENTITY_TYPES_ACK,
                &codec::serialize_type_ack(EntityTypeAck {
                    status: 2,
                    count: 0,
                    hash: 0,
                }),
            ))
        };
        if packet.data.len() < 4 {
            return Ok(rejected("payload is too small"));
        }
        let game_id = slice_le_to_i32(&packet.data[..4]) as u32;
        let registry = match codec::parse_types(&packet.data[4..]) {
            Ok(registry) => registry,
            Err(error) => return Ok(rejected(&error.to_string())),
        };

        let Some(client) = self.clients.iter().find(|client| client.id == client_id) else {
            return Err(EntityTypesError::ClientNotFound(client_id).into());
        };
        if !client.supports_objects {
            return Err(EntityTypesError::CapabilityMissing(client_id).into());
        }
        if self.get_game_by_clientid(client_id).is_some() {
            return Err(EntityTypesError::InGame(client_id).into());
        }

        let accepted = if game_id == 0 {
            true
        } else {
            self.games
                .get(&game_id)
                .map(|game| match game.entity_types.as_ref() {
                    Some(current) => current.same_content(&registry),
                    None => registry.is_empty(),
                })
                .unwrap_or(false)
        };

        if accepted {
            if let Some(client) = self
                .clients
                .iter_mut()
                .find(|client| client.id == client_id)
            {
                client.pending_entity_types = Some(registry.clone());
            } else {
                return Err(EntityTypesError::ClientNotFound(client_id).into());
            }
        }

        Ok(OnUpdateOk::Response(Packet::new(
            Action::ENTITY_TYPES_ACK,
            &codec::serialize_type_ack(EntityTypeAck {
                status: if accepted { 1 } else { 2 },
                count: registry.len() as u16,
                hash: registry.hash(),
            }),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;
    use crate::mod_entity::{
        EntityFieldSchema, EntityFieldType, EntityType, EntityTypeRegistry, Visibility,
        compute_object_type_content_hash,
    };

    fn make_type(name: &str, properties: Vec<EntityFieldSchema>) -> EntityType {
        let mut entity_type = EntityType {
            name: name.to_owned(),
            version: 1,
            visible_to: Visibility::SameWorld,
            team: None,
            content_hash: 0,
            properties,
        };
        entity_type.content_hash = compute_object_type_content_hash(&entity_type);
        entity_type
    }

    fn registry() -> EntityTypeRegistry {
        EntityTypeRegistry::seal(vec![make_type("example:beacon", Vec::new())]).unwrap()
    }

    #[test]
    fn accepts_a_new_registry_and_stores_it_on_the_client() {
        let mut srv = Server::new(Default::default());
        let client_id = 7;
        srv.clients
            .push(crate::client::test_client_with_id(client_id));
        let registry = registry();

        let mut data = 0u32.to_le_bytes().to_vec();
        data.extend_from_slice(&codec::serialize_types(&registry));
        let response = srv
            .entity_types(&Packet::new(Action::ENTITY_TYPES, &data), client_id)
            .unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                let ack = codec::parse_type_ack(&packet.data).unwrap();
                assert_eq!(ack.status, 1);
                assert_eq!(ack.count, 1);
                assert_eq!(ack.hash, registry.hash());
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert!(
            srv.clients[0]
                .pending_entity_types
                .as_ref()
                .unwrap()
                .same_content(&registry)
        );
    }

    #[test]
    fn rejects_a_changed_schema_for_the_same_type() {
        let mut srv = Server::new(Default::default());
        let client_id = 7;
        srv.clients
            .push(crate::client::test_client_with_id(client_id));
        let mut game = Game::new(1);
        game.entity_types = Some(registry());
        srv.games.insert(1, game);

        let changed = EntityTypeRegistry::seal(vec![make_type(
            "example:beacon",
            vec![EntityFieldSchema {
                name: "state".to_owned(),
                field_type: EntityFieldType::Int,
                min_value: 0,
                max_value: 2,
                max_text: 256,
                required: false,
                opaque: false,
            }],
        )])
        .unwrap();
        assert_ne!(changed.hash(), registry().hash());

        let mut data = 1u32.to_le_bytes().to_vec();
        data.extend_from_slice(&codec::serialize_types(&changed));
        let response = srv
            .entity_types(&Packet::new(Action::ENTITY_TYPES, &data), client_id)
            .unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                assert_eq!(codec::parse_type_ack(&packet.data).unwrap().status, 2);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn rejects_a_different_registry_for_an_existing_game() {
        let mut srv = Server::new(Default::default());
        let client_id = 7;
        srv.clients
            .push(crate::client::test_client_with_id(client_id));
        let mut game = Game::new(1);
        game.entity_types =
            Some(EntityTypeRegistry::seal(vec![make_type("example:other", Vec::new())]).unwrap());
        srv.games.insert(1, game);

        let mut data = 1u32.to_le_bytes().to_vec();
        data.extend_from_slice(&codec::serialize_types(&registry()));
        let response = srv
            .entity_types(&Packet::new(Action::ENTITY_TYPES, &data), client_id)
            .unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                assert_eq!(codec::parse_type_ack(&packet.data).unwrap().status, 2);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn rejects_a_client_without_the_objects_capability() {
        let mut srv = Server::new(Default::default());
        let client_id = 7;
        let mut client = crate::client::test_client_with_id(client_id);
        client.supports_objects = false;
        srv.clients.push(client);

        let mut data = 0u32.to_le_bytes().to_vec();
        data.extend_from_slice(&codec::serialize_types(&registry()));
        let error = srv
            .entity_types(&Packet::new(Action::ENTITY_TYPES, &data), client_id)
            .unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::EntityTypesError(EntityTypesError::CapabilityMissing(7))
        ));
    }
}
