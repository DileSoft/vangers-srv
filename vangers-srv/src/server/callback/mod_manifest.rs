use ::tracing::warn;

use crate::Server;
use crate::client::ClientID;
use crate::mod_manifest::{
    ModManifest, ModManifestAck, ModManifestRejectReason, ModManifestStatus,
};
use crate::protocol::{Action, Packet};

use super::{OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum ModManifestHandlerError {
    #[error("client with id `{0}` not found")]
    ClientNotFound(ClientID),
}

#[allow(non_camel_case_types)]
pub(super) trait OnUpdate_ModManifest {
    fn mod_manifest(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_ModManifest for Server {
    #[tracing::instrument(skip_all)]
    fn mod_manifest(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        let manifest = match ModManifest::from_packet(packet) {
            Ok(manifest) => manifest,
            Err(err) => {
                warn!(client_id, "rejected malformed mod manifest: {err}");
                return Ok(OnUpdateOk::Response(
                    ModManifestAck::rejected(0, 0, ModManifestRejectReason::Malformed).to_packet(),
                ));
            }
        };

        let Some(client) = self.clients.iter().find(|client| client.id == client_id) else {
            return Err(ModManifestHandlerError::ClientNotFound(client_id).into());
        };
        if !client.supports_mods {
            warn!(
                client_id,
                "rejected mod manifest without VANGERS-MODS/2 capability"
            );
            return Ok(OnUpdateOk::Response(
                ModManifestAck::rejected(0, 0, ModManifestRejectReason::Malformed).to_packet(),
            ));
        }

        if self.get_game_by_clientid(client_id).is_some() {
            return Ok(OnUpdateOk::Response(
                ModManifestAck::rejected(
                    manifest.game_id,
                    manifest.hash,
                    ModManifestRejectReason::InGame,
                )
                .to_packet(),
            ));
        }

        let ack = if manifest.game_id == 0 {
            ModManifestAck::accepted(0, manifest.hash)
        } else if let Some(game) = self.games.get(&manifest.game_id) {
            if game.mod_manifest.same_content(&manifest) {
                ModManifestAck::accepted(manifest.game_id, game.mod_manifest.hash)
            } else {
                if let Some(detail) = game.mod_manifest.mismatch_detail(&manifest) {
                    warn!(
                        client_id,
                        game_id = manifest.game_id,
                        "manifest mismatch: {detail}"
                    );
                }
                ModManifestAck::rejected(
                    manifest.game_id,
                    game.mod_manifest.hash,
                    ModManifestRejectReason::Mismatch,
                )
            }
        } else {
            ModManifestAck::rejected(
                manifest.game_id,
                manifest.hash,
                ModManifestRejectReason::UnknownGame,
            )
        };

        if ack.status == ModManifestStatus::Accepted {
            if let Some(client) = self
                .clients
                .iter_mut()
                .find(|client| client.id == client_id)
            {
                client.mod_manifest = manifest;
            }
        }

        Ok(OnUpdateOk::Response(ack.to_packet()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Game;

    #[test]
    fn accepted_manifest_is_stored_on_client() {
        let mut srv = Server::new(Default::default());
        // The handler requires a client row; the TCP client constructor is not
        // needed for the pure manifest path, so inject the minimum state.
        srv.clients.push(test_client(7));

        let manifest = ModManifest::new(
            0,
            vec![crate::mod_manifest::ModEntry::new(
                "example:snake",
                "1.0.0",
                42,
                1,
            )],
        );
        let packet = Packet::new(Action::MOD_MANIFEST, &manifest.to_bytes());
        let response = srv.mod_manifest(&packet, 7).unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.action, Action::MOD_MANIFEST_ACK);
                assert_eq!(packet.data[0], ModManifestStatus::Accepted as u8);
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert_eq!(srv.clients[0].mod_manifest, manifest);
    }

    #[test]
    fn existing_game_rejects_a_different_manifest() {
        let mut srv = Server::new(Default::default());
        srv.clients.push(test_client(7));
        let mut game = Game::new(1);
        game.mod_manifest = ModManifest::new(
            0,
            vec![crate::mod_manifest::ModEntry::new("base", "6", 1, 0)],
        );
        srv.games.insert(1, game);

        let manifest = ModManifest::new(
            1,
            vec![crate::mod_manifest::ModEntry::new("base", "7", 2, 0)],
        );
        let packet = Packet::new(Action::MOD_MANIFEST, &manifest.to_bytes());
        let response = srv.mod_manifest(&packet, 7).unwrap();

        match response {
            OnUpdateOk::Response(packet) => {
                assert_eq!(packet.data[0], ModManifestStatus::Rejected as u8);
                assert_eq!(packet.data[13], ModManifestRejectReason::Mismatch as u8);
            }
            other => panic!("unexpected response: {other:?}"),
        }
        assert!(srv.clients[0].mod_manifest.is_empty());
    }

    fn test_client(id: ClientID) -> crate::client::Client {
        // The manifest handler only reads id, game membership and the manifest
        // slot. Build the client through the test helper in client.rs.
        crate::client::test_client_with_id(id)
    }
}
