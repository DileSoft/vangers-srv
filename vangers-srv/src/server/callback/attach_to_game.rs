use ::tracing::info;

use crate::Server;
use crate::client::ClientID;
use crate::player::Player;
use crate::protocol::*;
use crate::utils::slice_le_to_i32;

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum AttachToGameError {
    #[error("game with id `{0}` not found")]
    NotExists(u32),
    #[error("required byte `game_id` not found")]
    IdEmpty,
    #[error("game have no free player slots")]
    Full(u32),
    #[error("client `{client_id}` is missing required capability `{capability}`")]
    CapabilityMissing {
        client_id: ClientID,
        capability: &'static str,
    },
    #[error("game `{game_id}` uses a different mod manifest: {detail}")]
    ModManifestMismatch { game_id: u32, detail: String },
    #[error("game `{game_id}` uses a different object type registry: {detail}")]
    EntityTypeMismatch { game_id: u32, detail: String },
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_AttachToGame {
    fn attach_to_game(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_AttachToGame for Server {
    #[tracing::instrument(skip_all)]
    fn attach_to_game(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        if packet.data.len() != 4 {
            return Err(AttachToGameError::IdEmpty.into());
        }

        let requested_game_id = slice_le_to_i32(&packet.data);
        let is_new_game = requested_game_id == 0;
        let Some(client) = self.clients.iter().find(|client| client.id == client_id) else {
            return Err(AttachToGameError::CapabilityMissing {
                client_id,
                capability: "connected client",
            }
            .into());
        };
        let supports_mods = client.supports_mods;
        let supports_objects = client.supports_objects;
        let supports_game_config = client.supports_game_config;
        let client_manifest = client.mod_manifest.clone();
        let client_entity_types = client.pending_entity_types.clone();
        let types_non_empty = client_entity_types
            .as_ref()
            .map(|registry| !registry.is_empty())
            .unwrap_or(false);

        if !client_manifest.is_empty() && !supports_mods {
            return Err(AttachToGameError::CapabilityMissing {
                client_id,
                capability: "VANGERS-MODS/2",
            }
            .into());
        }
        if types_non_empty && !supports_objects {
            return Err(AttachToGameError::CapabilityMissing {
                client_id,
                capability: "VANGERS-OBJECTS/4",
            }
            .into());
        }
        if (!client_manifest.is_empty() || types_non_empty) && !supports_game_config {
            return Err(AttachToGameError::CapabilityMissing {
                client_id,
                capability: "VANGERS-GAMECONFIG/4",
            }
            .into());
        }

        let gmid = match requested_game_id {
            0 => {
                let gmid = self.get_game_uniq_id();
                self.games.create(gmid).ok();
                gmid as i32
            }
            gmid => gmid,
        };

        let game = match self.games.get_mut_game_by_id(gmid as u32) {
            Some(game) => game,
            None => return Err(AttachToGameError::NotExists(gmid as u32).into()),
        };

        if is_new_game {
            game.mod_manifest = client_manifest;
            game.entity_types = client_entity_types;
        } else {
            let game_needs_mods = !game.mod_manifest.is_empty();
            let game_needs_objects = game
                .entity_types
                .as_ref()
                .map(|registry| !registry.is_empty())
                .unwrap_or(false);
            let game_needs_config = game
                .game_config
                .as_ref()
                .map(|config| config.requires_mod_capability())
                .unwrap_or(false);
            if game_needs_mods && !supports_mods {
                return Err(AttachToGameError::CapabilityMissing {
                    client_id,
                    capability: "VANGERS-MODS/2",
                }
                .into());
            }
            if game_needs_objects && !supports_objects {
                return Err(AttachToGameError::CapabilityMissing {
                    client_id,
                    capability: "VANGERS-OBJECTS/4",
                }
                .into());
            }
            if game_needs_config && !supports_game_config {
                return Err(AttachToGameError::CapabilityMissing {
                    client_id,
                    capability: "VANGERS-GAMECONFIG/4",
                }
                .into());
            }
            if !game.mod_manifest.same_content(&client_manifest) {
                let detail = game
                    .mod_manifest
                    .mismatch_detail(&client_manifest)
                    .unwrap_or_else(|| "manifest content differs".to_owned());
                return Err(AttachToGameError::ModManifestMismatch {
                    game_id: game.id,
                    detail,
                }
                .into());
            }
            let same_types = match (&game.entity_types, &client_entity_types) {
                (Some(current), Some(offered)) => current.same_content(offered),
                (None, Some(offered)) => offered.is_empty(),
                (Some(current), None) => current.is_empty(),
                (None, None) => true,
            };
            if !same_types {
                let detail = match (&game.entity_types, &client_entity_types) {
                    (Some(current), Some(offered)) => current
                        .mismatch_detail(offered)
                        .unwrap_or_else(|| "object type registry content differs".to_owned()),
                    (Some(current), None) => format!(
                        "server expects {} object types, client did not send a registry",
                        current.len()
                    ),
                    (None, Some(offered)) => format!(
                        "server expects an empty registry, client sent {} object types",
                        offered.len()
                    ),
                    (None, None) => "object type registry differs".to_owned(),
                };
                return Err(AttachToGameError::EntityTypeMismatch {
                    game_id: game.id,
                    detail,
                }
                .into());
            }
        }

        let player_id = match game.attach_player(Player::new(client_id)) {
            None => return Err(AttachToGameError::Full(game.id).into()),
            Some(p_id) => p_id,
        };

        info!("attached player_id=`{player_id}` to game_id=`{gmid}`");

        let data = {
            // vanject ID offsets.
            // it is need to correct sync ID of vanjects if at least one player slot will
            // be free before. I don't know what actually algorithm do, but it just works
            let offsets = {
                let mut offsets = [0u16; 16];
                for (id, v) in &game.vanjects {
                    let index = ((id >> 16) & 63) as usize;
                    if v.get_station() == player_id as i32 && offsets[index] < (id & 0xFFFF) as u16
                    {
                        offsets[index] = (id & 0xFFFF) as u16;
                    }
                }
                offsets
                    .iter()
                    .flat_map(|&o| if o != 0 { o + 1 } else { o }.to_le_bytes().to_vec())
                    .collect::<Vec<_>>()
            };

            std::iter::empty()
                .chain(&game.id.to_le_bytes())
                .chain(&(if game.is_configured() { 1u8 } else { 0u8 }).to_le_bytes())
                .chain(&(game.birth_time.as_secs_u32() as i32).to_le_bytes())
                .chain(&player_id.to_le_bytes())
                .chain(&offsets[..]) //object_ID_offsets
                .copied()
                .collect()
        };

        let packets = game
            .vanjects
            .values()
            .filter(|v| !v.is_non_global())
            .map(|v| v.to_vangers_byte())
            .map(|v| Packet::new(Action::UPDATE_OBJECT, &v[..]))
            .collect::<Vec<_>>();

        if let Some(packet) = packet.create_answer(data) {
            self.notify_player(client_id, &packet);
        }

        let now = std::time::SystemTime::now();
        let unix = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as u32;
        let packet = Packet::new(Action::Z_TIME_RESPONSE, &unix.to_le_bytes());
        self.notify_player(client_id, &packet);

        packets
            .iter()
            .for_each(|packet| self.notify_player(client_id, packet));

        Ok(OnUpdateOk::Complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;
    use crate::mod_entity::{
        EntityType, EntityTypeRegistry, Visibility, compute_object_type_content_hash,
    };
    use crate::mod_manifest::{ModEntry, ModManifest};

    fn manifest(name: &str, version: &str, package_hash: u64) -> ModManifest {
        ModManifest::new(0, vec![ModEntry::new(name, version, package_hash, 0)])
    }

    fn types(name: &str) -> EntityTypeRegistry {
        let mut entity_type = EntityType {
            name: name.to_owned(),
            version: 1,
            visible_to: Visibility::SameWorld,
            team: None,
            content_hash: 0,
            properties: Vec::new(),
        };
        entity_type.content_hash = compute_object_type_content_hash(&entity_type);
        EntityTypeRegistry::seal(vec![entity_type]).unwrap()
    }

    #[test]
    fn new_game_freezes_the_attached_client_manifest() {
        let mut srv = Server::new(Default::default());
        let mut client = crate::client::test_client_with_id(5);
        client.mod_manifest = manifest("example:snake", "1.0.0", 7);
        let expected = client.mod_manifest.clone();
        srv.clients.push(client);

        let packet = Packet::new(Action::ATTACH_TO_GAME, &0i32.to_le_bytes());
        assert!(matches!(
            srv.attach_to_game(&packet, 5),
            Ok(OnUpdateOk::Complete)
        ));

        let game = srv.get_game_by_clientid(5).unwrap();
        assert_eq!(game.mod_manifest, expected);
    }

    #[test]
    fn existing_game_rejects_a_different_manifest_with_named_detail() {
        let mut srv = Server::new(Default::default());
        let mut client = crate::client::test_client_with_id(5);
        client.mod_manifest = manifest("example:snake", "2.0.0", 8);
        srv.clients.push(client);

        let mut game = Game::new(1);
        game.mod_manifest = manifest("example:snake", "1.0.0", 7);
        srv.games.insert(1, game);

        let packet = Packet::new(Action::ATTACH_TO_GAME, &1i32.to_le_bytes());
        let error = srv.attach_to_game(&packet, 5).unwrap_err();
        match error {
            OnUpdateError::AttachToGameError(AttachToGameError::ModManifestMismatch {
                game_id,
                detail,
            }) => {
                assert_eq!(game_id, 1);
                assert!(detail.contains("example:snake"), "{detail}");
                assert!(detail.contains("version"), "{detail}");
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert!(srv.get_game_by_clientid(5).is_none());
    }

    #[test]
    fn rejects_old_capability_client_for_modded_game() {
        let mut srv = Server::new(Default::default());
        let mut client = crate::client::test_client_with_id(5);
        client.supports_mods = false;
        client.supports_objects = false;
        client.supports_game_config = false;
        srv.clients.push(client);
        let mut game = Game::new(1);
        game.mod_manifest = manifest("example:snake", "1.0.0", 7);
        game.entity_types = Some(types("example:beacon"));
        srv.games.insert(1, game);

        let packet = Packet::new(Action::ATTACH_TO_GAME, &1i32.to_le_bytes());
        let error = srv.attach_to_game(&packet, 5).unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::AttachToGameError(AttachToGameError::CapabilityMissing {
                capability: "VANGERS-MODS/2",
                ..
            })
        ));
        assert!(srv.get_game_by_clientid(5).is_none());
    }

    #[test]
    fn rejects_mismatched_object_registry_with_named_type() {
        let mut srv = Server::new(Default::default());
        let mut client = crate::client::test_client_with_id(5);
        client.pending_entity_types = Some(types("example:beacon"));
        srv.clients.push(client);
        let mut game = Game::new(1);
        game.entity_types = Some(types("example:other"));
        srv.games.insert(1, game);

        let packet = Packet::new(Action::ATTACH_TO_GAME, &1i32.to_le_bytes());
        let error = srv.attach_to_game(&packet, 5).unwrap_err();
        match error {
            OnUpdateError::AttachToGameError(AttachToGameError::EntityTypeMismatch {
                detail,
                ..
            }) => {
                assert!(
                    detail.contains("example:beacon") || detail.contains("example:other"),
                    "{detail}"
                );
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }
}
