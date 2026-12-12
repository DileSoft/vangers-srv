use crate::Server;
use crate::client::ClientID;
use crate::protocol::Packet;

use super::{OnUpdateError, OnUpdateOk};

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_ServerTimeQuery {
    fn server_time_query(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_ServerTimeQuery for Server {
    #[tracing::instrument(skip_all)]
    fn server_time_query(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let mut data = (self.uptime() * 256).to_le_bytes().to_vec();
        let (wants_utf8, wants_mods, wants_game_config, wants_entities) =
            requested_capabilities(&packet.data);
        if self.get_game_by_clientid(client_id).is_none() {
            if let Some(client) = self
                .clients
                .iter_mut()
                .find(|client| client.id == client_id)
            {
                if wants_utf8 {
                    client.unicode_text = true;
                    data.extend_from_slice(crate::network_text::CAPABILITY);
                }
                if wants_mods {
                    client.supports_mods = true;
                    data.extend_from_slice(crate::mod_manifest::CAPABILITY);
                }
                if wants_game_config {
                    client.supports_game_config = true;
                    data.extend_from_slice(crate::game_config::CAPABILITY);
                }
                if wants_entities {
                    client.supports_entities = true;
                    data.extend_from_slice(crate::mod_entity::codec::CAPABILITY);
                }
            }
        }

        packet
            .create_answer(data)
            .map(OnUpdateOk::Response)
            .ok_or(OnUpdateError::ResponsePacketTypeNotExist(packet.action))
    }
}

fn requested_capabilities(data: &[u8]) -> (bool, bool, bool, bool) {
    let mut utf8 = false;
    let mut mods = false;
    let mut game_config = false;
    let mut entities = false;
    for capability in data.split(|byte| *byte == b',') {
        if capability == crate::network_text::CAPABILITY {
            utf8 = true;
        } else if capability == crate::mod_manifest::CAPABILITY {
            mods = true;
        } else if capability == crate::game_config::CAPABILITY {
            game_config = true;
        } else if capability == crate::mod_entity::codec::CAPABILITY {
            entities = true;
        }
    }
    (utf8, mods, game_config, entities)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_list_is_parsed_exactly() {
        assert_eq!(requested_capabilities(b""), (false, false, false, false));
        assert_eq!(
            requested_capabilities(crate::network_text::CAPABILITY),
            (true, false, false, false)
        );
        assert_eq!(
            requested_capabilities(crate::mod_manifest::CAPABILITY),
            (false, true, false, false)
        );
        assert_eq!(
            requested_capabilities(crate::game_config::CAPABILITY),
            (false, false, true, false)
        );
        assert_eq!(
            requested_capabilities(crate::mod_entity::codec::CAPABILITY),
            (false, false, false, true)
        );
        assert_eq!(
            requested_capabilities(
                b"VANGERS-UTF8/1,VANGERS-MODS/1,VANGERS-GAMECONFIG/1,VANGERS-ENTITIES/1"
            ),
            (true, true, true, true)
        );
        assert_eq!(
            requested_capabilities(b"VANGERS-MODS/10"),
            (false, false, false, false)
        );
    }
}
