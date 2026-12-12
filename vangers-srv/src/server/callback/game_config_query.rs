use crate::Server;
use crate::client::ClientID;
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum GameConfigQueryError {
    #[error("player with client_id `{0}` is not in a game")]
    NotInGame(ClientID),
    #[error("game `{0}` is not configured")]
    NotConfigured(u32),
    #[error("client `{0}` does not support the game-config extension")]
    Unsupported(ClientID),
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_GameConfigQuery {
    fn game_config_query(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_GameConfigQuery for Server {
    #[tracing::instrument(skip_all)]
    fn game_config_query(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let supports = self
            .clients
            .iter()
            .find(|client| client.id == client_id)
            .map(|client| client.supports_game_config)
            .unwrap_or(false);
        if !supports {
            return Err(GameConfigQueryError::Unsupported(client_id).into());
        }

        let game = self
            .get_game_by_clientid(client_id)
            .ok_or(GameConfigQueryError::NotInGame(client_id))?;
        let config = game
            .game_config
            .as_ref()
            .ok_or(GameConfigQueryError::NotConfigured(game.id))?;

        Ok(OnUpdateOk::Response(Packet::new(
            Action::GAME_CONFIG_RESPONSE,
            &config.to_bytes(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;
    use crate::game_config::GameConfig;
    use crate::player::Player;

    #[test]
    fn returns_the_stored_typed_config() {
        let mut srv = Server::new(Default::default());
        let client_id = 7;
        srv.clients
            .push(crate::client::test_client_with_id(client_id));

        let mut game = Game::new(1);
        game.attach_player(Player::new(client_id));
        let legacy = crate::game::Config::new(crate::game::Type::PASSEMBLOSS);
        game.game_config = Some(GameConfig::from_legacy(&legacy));
        let expected = game.game_config.clone().unwrap();
        srv.games.insert(1, game);

        let response = srv
            .game_config_query(&Packet::new(Action::GAME_CONFIG_QUERY, &[]), client_id)
            .unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::GAME_CONFIG_RESPONSE);
                assert_eq!(GameConfig::from_bytes(&packet.data).unwrap(), expected);
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }

    #[test]
    fn rejects_clients_without_the_capability() {
        let mut srv = Server::new(Default::default());
        let client_id = 7;
        let mut client = crate::client::test_client_with_id(client_id);
        client.supports_game_config = false;
        srv.clients.push(client);

        let error = srv
            .game_config_query(&Packet::new(Action::GAME_CONFIG_QUERY, &[]), client_id)
            .unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::GameConfigQueryError(GameConfigQueryError::Unsupported(7))
        ));
    }
}
