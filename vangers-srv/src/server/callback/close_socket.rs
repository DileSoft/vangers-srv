use crate::player::Status as PlayerStatus;
use crate::protocol::{Action, Packet};
// use crate::vanject::{VanjectError};
use crate::Server;
use crate::client::ClientID;

use super::{LeaveWorldError, OnUpdate_LeaveWorld, OnUpdateError, OnUpdateOk};

#[derive(Debug, ::thiserror::Error)]
pub enum CloseSocketError {
    // #[error("fail read slice as vanject: [too small slice]")]
    // SliceTooSmall,
    // SliceToVanjectParse(VanjectError),
    #[error("player with `client_id`={0} not found")]
    PlayerNotFound(ClientID),
    // VanjectNotFound(i32),
    #[error("player with `client_id`={0} not bind")]
    PlayerNotBind(ClientID),
}

#[allow(non_camel_case_types)]
pub(in crate::server) trait OnUpdate_CloseSocket {
    fn close_socket(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError>;
}

impl OnUpdate_CloseSocket for Server {
    #[tracing::instrument(skip_all)]
    fn close_socket(
        &mut self,
        packet: &Packet,
        client_id: ClientID,
    ) -> Result<OnUpdateOk, OnUpdateError> {
        match self.leave_world(packet, client_id) {
            Ok(_) => {}
            Err(OnUpdateError::LeaveWorldError(LeaveWorldError::WorldEmpty(_))) => {}
            Err(err) => return Err(err),
        }

        let game = match self.get_mut_game_by_clientid(client_id) {
            Some(game) => game,
            None => return Err(CloseSocketError::PlayerNotFound(client_id).into()),
        };

        let mut finished_packet = None;
        {
            let player = game.get_mut_player(client_id).unwrap();
            let player_bind_id = match player.bind {
                Some(bind) => bind.id(),
                None => return Err(CloseSocketError::PlayerNotBind(client_id).into()),
            };

            player.world = None;
            if player.status == PlayerStatus::GAMING {
                player.status = PlayerStatus::FINISHED;
                finished_packet = Some(Packet::new(
                    Action::PLAYERS_STATUS,
                    &[player_bind_id, PlayerStatus::FINISHED as u8],
                ));
            }

            if let Some(snapshot) = crate::game::RemovedPlayer::from_player(player) {
                game.removed_players
                    .retain(|removed| removed.bind_id != snapshot.bind_id);
                game.removed_players.push(snapshot);
            }
        }

        if let Some(packet) = finished_packet {
            self.notify_game(client_id, &packet);
        }

        let game = self.get_mut_game_by_clientid(client_id).unwrap();

        game.players.retain(|p| p.client_id != client_id);

        let mut host_changed = None;
        if game.host_client_id == Some(client_id) {
            host_changed = game.replace_host(client_id);
        }

        // TODO: recalc game ratings
        // self.process_ratings(game.gmtype);

        if game.players.is_empty() {
            let game_id = game.id;
            self.games.remove(&game_id);
        }

        // Tell the remaining players who is authoritative now. The new host
        // may need to create mode entities that the old host never created.
        if let Some((new_host, bind)) = host_changed {
            self.notify_all(new_host, &Packet::new(Action::HOST_CHANGED, &[bind]));
        }

        Ok(OnUpdateOk::Complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Game, World};
    use crate::player::Player;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn close_socket_propagates_leave_world_failures() {
        let mut srv = Server::new(Default::default());
        let mut game = Game::new(1);
        let client_id: ClientID = 11;
        game.attach_player(Player::new(client_id));

        let world = Rc::new(RefCell::new(World::new(1, 100)));
        game.worlds.push(Rc::clone(&world));
        game.place_player(client_id, &world.borrow());

        srv.games.insert(1, game);

        let _borrow_guard = world.borrow_mut();
        let err = srv
            .close_socket(&Packet::new(Action::CLOSE_SOCKET, &[]), client_id)
            .unwrap_err();

        match err {
            OnUpdateError::LeaveWorldError(LeaveWorldError::BorrowWorld(id, _)) => {
                assert_eq!(id, client_id);
            }
            other => panic!("unexpected error: {other:?}"),
        }
    }

    #[test]
    fn close_socket_promotes_host_and_notifies_remaining_players() {
        use crate::client::test_client_with_queue;

        let mut srv = Server::new(Default::default());
        let host_client_id: ClientID = 11;
        let other_client_id: ClientID = 22;
        let (host, _host_rx) = test_client_with_queue(host_client_id, 16);
        let (other, mut other_rx) = test_client_with_queue(other_client_id, 16);
        srv.clients.push(host);
        srv.clients.push(other);

        let mut game = Game::new(1);
        game.attach_player(Player::new(host_client_id));
        let other_bind = game.attach_player(Player::new(other_client_id)).unwrap();
        let world = Rc::new(RefCell::new(World::new(1, 100)));
        game.worlds.push(Rc::clone(&world));
        game.place_player(host_client_id, &world.borrow());
        game.place_player(other_client_id, &world.borrow());
        game.host_client_id = Some(host_client_id);
        srv.games.insert(1, game);

        srv.close_socket(&Packet::new(Action::CLOSE_SOCKET, &[]), host_client_id)
            .unwrap();

        let game = srv.games.get(&1).unwrap();
        assert_eq!(game.host_client_id, Some(other_client_id));
        assert!(game.get_player(host_client_id).is_none());

        let mut changed = None;
        while let Ok(bytes) = other_rx.try_recv() {
            if bytes.len() >= 4 && bytes[2] == Action::HOST_CHANGED as u8 {
                changed = Some(bytes[3]);
            }
        }
        assert_eq!(changed, Some(other_bind));
    }
}
