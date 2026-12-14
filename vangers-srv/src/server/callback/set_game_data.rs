use std::ffi::CStr;

use ::tracing::{error, info};

use crate::Server;
use crate::client::ClientID;
use crate::game_config::GameConfig;
use crate::protocol::{NetTransportReceive, Packet};

// Frozen protocol-6 `ServerData` wire size: 2 header ints + the largest mode
// union member (VAN_WAR, 9 ints). The C++ client always writes this many bytes
// even for smaller modes, so a capability-gated typed config starts here.
const SERVER_DATA_WIRE_SIZE: usize = 44;

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum SetGameDataError {
    #[error("parse name failed")]
    NameParse,
    #[error("name is empty")]
    NameEmpty,
    #[error("fail read slice as game config: {0}")]
    SliceToGameConfigParse(&'static str),
    #[error("player with client_id `{0}` not found")]
    PlayerNotFound(ClientID),
    #[error("game with game_id `{0}` already configured")]
    AlreadyConfigured(u32),
    #[error("client `{0}` sent VANGERS-GAMECONFIG/4 without the capability")]
    GameConfigUnsupported(ClientID),
    #[error("typed game config is invalid: {0}")]
    GameConfigInvalid(String),
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_SetGameData {
    fn set_game_data(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_SetGameData for Server {
    #[tracing::instrument(skip_all)]
    fn set_game_data(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let supports_game_config = self
            .clients
            .iter()
            .find(|client| client.id == client_id)
            .map(|client| client.supports_game_config)
            .unwrap_or(false);
        let game = match self.games.get_mut_game_by_client_id(client_id) {
            Some(g) if g.is_configured() => Err(SetGameDataError::AlreadyConfigured(g.id))?,
            Some(g) => g,
            None => Err(SetGameDataError::PlayerNotFound(client_id))?,
        };

        let name = match CStr::from_bytes_until_nul(&packet.data) {
            Ok(name) if name.is_empty() => Err(SetGameDataError::NameEmpty)?,
            Ok(name) => name,
            Err(err) => {
                error!("cannot extract name of the game: {err:?}");
                Err(SetGameDataError::NameParse)?
            }
        };

        let rest = &packet.data[name.to_bytes_with_nul().len()..];
        let legacy = crate::game::Config::from_slice(rest).ok_or(
            SetGameDataError::SliceToGameConfigParse("fail converting slice to config"),
        )?;
        let typed = if supports_game_config && rest.len() > SERVER_DATA_WIRE_SIZE {
            Some(
                GameConfig::from_bytes(&rest[SERVER_DATA_WIRE_SIZE..])
                    .map_err(|error| SetGameDataError::GameConfigInvalid(error.to_string()))?,
            )
        } else if !supports_game_config && rest.len() > SERVER_DATA_WIRE_SIZE {
            return Err(SetGameDataError::GameConfigUnsupported(client_id).into());
        } else {
            None
        };
        game.set_config(legacy, typed)
            .map_err(SetGameDataError::SliceToGameConfigParse)?;
        // The client that configures the game becomes the host. Host migration
        // follows the player on restore and replaces it after the restore TTL.
        game.host_client_id = Some(client_id);
        info!(
            "changed config for game_id=`{}`: mode=`{}` slots={} settings={}",
            game.id,
            game.game_config
                .as_ref()
                .map(|config| config.mode_name.as_str())
                .unwrap_or(""),
            game.game_config
                .as_ref()
                .map(|config| config.slots.len())
                .unwrap_or(0),
            game.game_config
                .as_ref()
                .map(|config| config.settings_values.len())
                .unwrap_or(0),
        );
        game.name = name.to_bytes_with_nul().to_vec();

        Ok(OnUpdateOk::Complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Config, Game, Type};
    use crate::game_config::{
        Access, GameConfig, GameConfigAccess, GameConfigSettingSchema, GameConfigSettingValue,
        GameConfigSlot,
    };
    use crate::player::Player;
    use crate::protocol::{Action, NetTransportSend};

    fn server_with_attached_client(client_id: ClientID, supports_game_config: bool) -> Server {
        let mut srv = Server::new(Default::default());
        let mut client = crate::client::test_client_with_id(client_id);
        client.supports_game_config = supports_game_config;
        srv.clients.push(client);

        let mut game = Game::new(1);
        game.attach_player(Player::new(client_id));
        srv.games.insert(1, game);
        srv
    }

    fn typed_snake() -> GameConfig {
        let mut typed = GameConfig {
            mode_name: "example:snake".to_owned(),
            mode_version: 1,
            slots: vec![GameConfigSlot {
                slot: "checkpoint".to_owned(),
                object_name: "example:snake_checkpoint".to_owned(),
            }],
            access: vec![GameConfigAccess::uniform("checkpoint", Access::Host)],
            default_access: Access::Owner,
            settings_schema: vec![
                GameConfigSettingSchema {
                    name: "checkpoints_number".to_owned(),
                    field_type: 1,
                    min_value: 1,
                    max_value: 16,
                    max_text: 256,
                },
                GameConfigSettingSchema {
                    name: "mode_label".to_owned(),
                    field_type: 3,
                    min_value: 0,
                    max_value: 0,
                    max_text: 32,
                },
            ],
            settings_values: vec![
                GameConfigSettingValue {
                    name: "checkpoints_number".to_owned(),
                    field_type: 1,
                    int_value: 9,
                    text_value: String::new(),
                },
                GameConfigSettingValue {
                    name: "mode_label".to_owned(),
                    field_type: 3,
                    int_value: 0,
                    text_value: "snake".to_owned(),
                },
            ],
            mod_schema_hash: 0x55aa,
            behavior_hash: 0xaa55,
            rules_hash: 0,
        };
        typed.finalize();
        typed
    }

    fn packet_with_typed(typed: &GameConfig) -> Vec<u8> {
        let legacy = Config {
            initial_rnd: 7,
            initial_cash: 100,
            artefacts_using: 0,
            in_escave_time: 60,
            color: 2,
            game_type: crate::game::GameMode::Passembloss(crate::game::Passembloss {
                checkpoints_number: 9,
                random_escave: -1,
            }),
        };
        let mut data = b"Snake\0".to_vec();
        let mut wire = legacy.to_vangers_byte();
        wire.resize(SERVER_DATA_WIRE_SIZE, 0);
        data.extend(wire);
        data.extend(typed.to_bytes());
        data
    }

    #[test]
    fn stores_typed_config_appended_after_legacy() {
        let client_id = 7;
        let mut srv = server_with_attached_client(client_id, true);
        let typed = typed_snake();
        let packet = Packet::new(Action::SET_GAME_DATA, &packet_with_typed(&typed));

        srv.set_game_data(&packet, client_id).unwrap();

        let game = srv.games.get_game_by_id(1).unwrap();
        assert!(game.config.is_some());
        assert_eq!(game.game_config.as_ref(), Some(&typed));
        assert_eq!(game.host_client_id, Some(client_id));
        assert_eq!(game.game_config.as_ref().unwrap().slots.len(), 1);
    }

    #[test]
    fn accepts_plain_legacy_with_union_padding_and_builds_v4_config() {
        let client_id = 7;
        let mut srv = server_with_attached_client(client_id, false);
        let legacy = Config {
            initial_rnd: 7,
            initial_cash: 100,
            artefacts_using: 0,
            in_escave_time: 60,
            color: 2,
            game_type: crate::game::GameMode::Passembloss(crate::game::Passembloss {
                checkpoints_number: 9,
                random_escave: -1,
            }),
        };
        let mut data = b"Snake\0".to_vec();
        let mut wire = legacy.to_vangers_byte();
        wire.resize(SERVER_DATA_WIRE_SIZE, 0x7f);
        data.extend(wire);
        let packet = Packet::new(Action::SET_GAME_DATA, &data);

        srv.set_game_data(&packet, client_id).unwrap();
        let game = srv.games.get_game_by_id(1).unwrap();
        assert!(game.config.is_some());
        let typed = game.game_config.as_ref().unwrap();
        assert_eq!(typed.mode_name, "passembloss");
        assert_eq!(typed.mode_version, 1);
        assert!(typed.slots.is_empty());
        assert_eq!(typed.default_access, Access::Owner);
        let bytes = typed.to_bytes();
        assert_eq!(&bytes[0..2], &4u16.to_le_bytes());
        assert_eq!(GameConfig::from_bytes(&bytes).unwrap(), *typed);
    }

    #[test]
    fn rejects_typed_config_without_capability() {
        let client_id = 7;
        let mut srv = server_with_attached_client(client_id, false);
        let typed = typed_snake();
        let packet = Packet::new(Action::SET_GAME_DATA, &packet_with_typed(&typed));

        let error = srv.set_game_data(&packet, client_id).unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::SetGameDataError(SetGameDataError::GameConfigUnsupported(7))
        ));
        let game = srv.games.get_game_by_id(1).unwrap();
        assert!(game.config.is_none());
    }

    #[test]
    fn rejects_legacy_v1_typed_config_with_named_error() {
        let client_id = 7;
        let mut srv = server_with_attached_client(client_id, true);
        let typed = typed_snake();
        let mut bytes = packet_with_typed(&typed);
        let typed_start = bytes.len() - typed.to_bytes().len();
        bytes[typed_start] = 1;
        let packet = Packet::new(Action::SET_GAME_DATA, &bytes);
        let error = srv.set_game_data(&packet, client_id).unwrap_err();
        assert!(matches!(
            error,
            OnUpdateError::SetGameDataError(SetGameDataError::GameConfigInvalid(_))
        ));
        assert!(error.to_string().contains("version 1"), "{error}");
    }
}
