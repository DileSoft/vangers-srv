use crate::Server;
use crate::client::ClientID;
use crate::protocol::{Action, Packet};
use crate::utils::slice_le_to_i32;

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum RestoreConnectionError {
    #[error("required payload `game_id: i32, player_id: u8` not found")]
    PayloadInvalid,
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_RestoreConnection {
    fn restore_connection(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_RestoreConnection for Server {
    #[tracing::instrument(skip_all)]
    fn restore_connection(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        if packet.data.len() != 5 {
            return Err(RestoreConnectionError::PayloadInvalid.into());
        }

        let game_id = slice_le_to_i32(&packet.data[..4]) as u32;
        let player_id = packet.data[4];

        let Some(client) = self.clients.iter().find(|client| client.id == client_id) else {
            return Ok(OnUpdateOk::Response(Packet::new(
                Action::RESTORE_CONNECTION_RESPONSE,
                &[0],
            )));
        };
        let client_manifest = client.mod_manifest.clone();
        let client_types = client.pending_entity_types.clone();
        let supports_mods = client.supports_mods;
        let supports_objects = client.supports_objects;
        let supports_game_config = client.supports_game_config;
        let Some(game_ref) = self.games.get(&game_id) else {
            return Ok(OnUpdateOk::Response(Packet::new(
                Action::RESTORE_CONNECTION_RESPONSE,
                &[0],
            )));
        };
        let needs_mods = !game_ref.mod_manifest.is_empty();
        let needs_objects = game_ref
            .entity_types
            .as_ref()
            .map(|types| !types.is_empty())
            .unwrap_or(false);
        let needs_config = game_ref
            .game_config
            .as_ref()
            .map(|config| config.requires_mod_capability())
            .unwrap_or(false);
        if (needs_mods && !supports_mods)
            || (needs_objects && !supports_objects)
            || (needs_config && !supports_game_config)
        {
            return Ok(OnUpdateOk::Response(Packet::new(
                Action::RESTORE_CONNECTION_RESPONSE,
                &[0],
            )));
        }
        if !game_ref.mod_manifest.same_content(&client_manifest) {
            if let Some(detail) = game_ref.mod_manifest.mismatch_detail(&client_manifest) {
                ::tracing::warn!(client_id, game_id, "restore manifest mismatch: {detail}");
            }
            return Ok(OnUpdateOk::Response(Packet::new(
                Action::RESTORE_CONNECTION_RESPONSE,
                &[0],
            )));
        }
        let types_match = match (&game_ref.entity_types, &client_types) {
            (Some(current), Some(offered)) => current.same_content(offered),
            (None, Some(offered)) => offered.is_empty(),
            (Some(current), None) => current.is_empty(),
            (None, None) => true,
        };
        if !types_match {
            return Ok(OnUpdateOk::Response(Packet::new(
                Action::RESTORE_CONNECTION_RESPONSE,
                &[0],
            )));
        }

        let mut restored_client_id = None;
        if let Some(game) = self.games.get_mut_game_by_id(game_id) {
            let target = game.players.iter().position(|player| {
                player
                    .bind
                    .map(|bind| bind.id())
                    .map(|bind_id| bind_id == player_id)
                    .unwrap_or(false)
            });
            if let Some(index) = target {
                let old_client_id = game.players[index].client_id;
                game.players[index].client_id = client_id;
                game.players[index].disconnected_until = None;
                // Keep host authority attached to the player, not to the old
                // connection id.
                if game.host_client_id == Some(old_client_id) {
                    game.host_client_id = Some(client_id);
                }
                restored_client_id = Some(old_client_id);
            }
        }

        if let Some(old_client_id) = restored_client_id {
            if old_client_id != client_id {
                self.clients.retain(|client| client.id != old_client_id);
            }
        }

        let restored = restored_client_id.is_some();

        Ok(OnUpdateOk::Response(Packet::new(
            Action::RESTORE_CONNECTION_RESPONSE,
            &[if restored { 1 } else { 0 }],
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;
    use crate::player::Player;
    use std::time::{Duration, Instant};

    #[test]
    fn restore_connection_rebinds_player_to_new_client_id() {
        let mut srv = Server::new(Default::default());
        let mut game = Game::new(1);
        let old_client_id: ClientID = 11;
        let new_client_id: ClientID = 22;
        srv.clients
            .push(crate::client::test_client_with_id(new_client_id));
        let bind_id = game.attach_player(Player::new(old_client_id)).unwrap();
        game.get_mut_player(old_client_id)
            .unwrap()
            .disconnected_until = Some(Instant::now() + Duration::from_secs(60));
        game.host_client_id = Some(old_client_id);
        srv.games.insert(1, game);

        let packet = Packet::new(
            Action::RESTORE_CONNECTION,
            &[
                1u32.to_le_bytes()[0],
                1u32.to_le_bytes()[1],
                1u32.to_le_bytes()[2],
                1u32.to_le_bytes()[3],
                bind_id,
            ],
        );

        let response = srv.restore_connection(&packet, new_client_id).unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::RESTORE_CONNECTION_RESPONSE);
                assert_eq!(packet.data, vec![1]);
            }
            other => panic!("unexpected response: {other:?}"),
        }

        let game = srv.games.get(&1).unwrap();
        let player = game.get_player(new_client_id).unwrap();
        assert_eq!(player.bind.unwrap().id(), bind_id);
        assert!(player.disconnected_until.is_none());
        assert!(game.get_player(old_client_id).is_none());
        assert_eq!(game.host_client_id, Some(new_client_id));
    }

    #[test]
    fn restore_connection_restores_host_and_rejects_manifest_mismatch() {
        use crate::mod_manifest::{ModEntry, ModManifest};

        let mut srv = Server::new(Default::default());
        let old_client_id: ClientID = 11;
        let new_client_id: ClientID = 22;
        let wrong_client_id: ClientID = 33;
        let manifest = ModManifest::new(0, vec![ModEntry::new("example", "1", 7, 0)]);
        let mut new_client = crate::client::test_client_with_id(new_client_id);
        new_client.mod_manifest = manifest.clone();
        let mut wrong_client = crate::client::test_client_with_id(wrong_client_id);
        wrong_client.mod_manifest = ModManifest::new(0, vec![ModEntry::new("example", "2", 8, 0)]);
        srv.clients.push(new_client);
        srv.clients.push(wrong_client);

        let mut game = Game::new(1);
        game.mod_manifest = manifest;
        let bind_id = game.attach_player(Player::new(old_client_id)).unwrap();
        game.host_client_id = Some(old_client_id);
        srv.games.insert(1, game);

        let packet = Packet::new(Action::RESTORE_CONNECTION, &[1, 0, 0, 0, bind_id]);
        match srv.restore_connection(&packet, wrong_client_id).unwrap() {
            OnUpdateOk::Response(response) => {
                assert_eq!(response.action, Action::RESTORE_CONNECTION_RESPONSE);
                assert_eq!(response.data, vec![0]);
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(
            srv.games.get(&1).unwrap().host_client_id,
            Some(old_client_id)
        );

        match srv.restore_connection(&packet, new_client_id).unwrap() {
            OnUpdateOk::Response(response) => {
                assert_eq!(response.action, Action::RESTORE_CONNECTION_RESPONSE);
                assert_eq!(response.data, vec![1]);
            }
            other => panic!("unexpected response: {other:?}"),
        }
        let game = srv.games.get(&1).unwrap();
        assert_eq!(game.host_client_id, Some(new_client_id));
        assert!(game.get_player(new_client_id).is_some());
        assert!(game.get_player(old_client_id).is_none());
    }

    #[test]
    fn restore_connection_returns_zero_for_missing_player() {
        let mut srv = Server::new(Default::default());
        srv.games.insert(1, Game::new(1));

        let packet = Packet::new(
            Action::RESTORE_CONNECTION,
            &[
                1u32.to_le_bytes()[0],
                1u32.to_le_bytes()[1],
                1u32.to_le_bytes()[2],
                1u32.to_le_bytes()[3],
                1,
            ],
        );

        let response = srv.restore_connection(&packet, 22).unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::RESTORE_CONNECTION_RESPONSE);
                assert_eq!(packet.data, vec![0]);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }
}
