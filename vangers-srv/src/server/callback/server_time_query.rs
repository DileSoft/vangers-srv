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
        let requested = requested_capabilities(&packet.data);
        if self.get_game_by_clientid(client_id).is_none() {
            if let Some(client) = self
                .clients
                .iter_mut()
                .find(|client| client.id == client_id)
            {
                if requested.utf8 {
                    client.unicode_text = true;
                    data.extend_from_slice(crate::network_text::CAPABILITY);
                }
                if requested.mods {
                    client.supports_mods = true;
                    data.extend_from_slice(crate::mod_manifest::CAPABILITY);
                }
                if requested.game_config {
                    client.supports_game_config = true;
                    data.extend_from_slice(crate::game_config::CAPABILITY);
                }
                if requested.objects {
                    client.supports_objects = true;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RequestedCapabilities {
    utf8: bool,
    mods: bool,
    game_config: bool,
    objects: bool,
}

fn requested_capabilities(data: &[u8]) -> RequestedCapabilities {
    let mut result = RequestedCapabilities {
        utf8: false,
        mods: false,
        game_config: false,
        objects: false,
    };
    for capability in data.split(|byte| *byte == b',') {
        if capability == crate::network_text::CAPABILITY {
            result.utf8 = true;
        } else if capability == crate::mod_manifest::CAPABILITY {
            result.mods = true;
        } else if capability == crate::game_config::CAPABILITY {
            result.game_config = true;
        } else if capability == crate::mod_entity::codec::CAPABILITY {
            result.objects = true;
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(utf8: bool, mods: bool, game_config: bool, objects: bool) -> RequestedCapabilities {
        RequestedCapabilities {
            utf8,
            mods,
            game_config,
            objects,
        }
    }

    #[test]
    fn capability_list_is_parsed_exactly() {
        assert_eq!(
            requested_capabilities(b""),
            flags(false, false, false, false)
        );
        assert_eq!(
            requested_capabilities(crate::network_text::CAPABILITY),
            flags(true, false, false, false)
        );
        assert_eq!(
            requested_capabilities(crate::mod_manifest::CAPABILITY),
            flags(false, true, false, false)
        );
        assert_eq!(
            requested_capabilities(crate::game_config::CAPABILITY),
            flags(false, false, true, false)
        );
        assert_eq!(
            requested_capabilities(crate::mod_entity::codec::CAPABILITY),
            flags(false, false, false, true)
        );
        assert_eq!(
            requested_capabilities(
                b"VANGERS-UTF8/1,VANGERS-MODS/2,VANGERS-GAMECONFIG/4,VANGERS-OBJECTS/4"
            ),
            flags(true, true, true, true)
        );
        assert_eq!(
            requested_capabilities(b"VANGERS-OTHER/1"),
            flags(false, false, false, false)
        );
        assert_eq!(
            requested_capabilities(b"VANGERS-MODS/2,VANGERS-OBJECTS/9"),
            flags(false, true, false, false)
        );
    }
}
