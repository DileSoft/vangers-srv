mod attach_to_game;
mod close_socket;
mod create_object;
mod delete_object;
mod direct_sending;
mod entity_create;
mod entity_delete;
mod entity_types;
mod entity_update;
mod game_config_query;
mod games_list_query;
mod get_game_data;
mod item_transfer;
mod leave_world;
mod mod_manifest;
mod register_name;
mod restore_connection;
mod server_time_query;
mod set_game_data;
mod set_player_data;
mod set_position;
mod set_world;
#[cfg(test)]
mod snake_acceptance;
mod top_list_query;
mod total_players_data_query;
mod update_object;

use attach_to_game::*;
pub(crate) use close_socket::*;
use create_object::*;
use delete_object::*;
use direct_sending::*;
use entity_create::*;
use entity_delete::*;
use entity_types::*;
use entity_update::*;
use game_config_query::*;
use games_list_query::*;
use get_game_data::*;
use item_transfer::*;
use leave_world::*;
use mod_manifest::*;
use register_name::*;
use restore_connection::*;
use server_time_query::*;
use set_game_data::*;
use set_player_data::*;
use set_position::*;
use set_world::*;
use top_list_query::*;
use total_players_data_query::*;
use update_object::*;

use ::tracing::{Span, debug, error, field, info, trace, warn};

use crate::client::ClientID;
use crate::protocol::{Action, Packet};
use crate::{Server, ServerConfig};

#[derive(Debug, ::thiserror::Error)]
pub enum OnUpdateError {
    // #[error("Handled Debug for: {:?}, Packet: {:?}")]
    // DebugError((Action, Vec<u8>)),
    #[error("{}", not_implemented_errdisplay(.0))]
    NotImplementedAction(Packet),
    #[error("response type for action {0:?} is not exists")]
    ResponsePacketTypeNotExist(Action),
    #[error("AttachToGameError: {0}")]
    AttachToGameError(#[from] AttachToGameError),
    #[error("RegisterNameError: {0}")]
    RegisterNameError(#[from] RegisterNameError),
    #[error("RestoreConnectionError: {0}")]
    RestoreConnectionError(#[from] RestoreConnectionError),
    #[error("ModManifestError: {0}")]
    ModManifestError(#[from] ModManifestHandlerError),
    #[error("GameConfigQueryError: {0}")]
    GameConfigQueryError(#[from] GameConfigQueryError),
    #[error("EntityTypesError: {0}")]
    EntityTypesError(#[from] EntityTypesError),
    #[error("EntityCreateError: {0}")]
    EntityCreateError(#[from] EntityCreateError),
    #[error("EntityUpdateError: {0}")]
    EntityUpdateError(#[from] EntityUpdateError),
    #[error("EntityDeleteError: {0}")]
    EntityDeleteError(#[from] EntityDeleteError),
    #[error("EntityStoreError: {0}")]
    EntityStoreError(#[from] crate::mod_entity::EntityStoreError),
    #[error("SetPlayerDataError: {0}")]
    SetPlayerDataError(#[from] SetPlayerDataError),
    #[error("SetPositionError: {0}")]
    SetPositionError(#[from] SetPositionError),
    #[error("SetGameDataError: {0}")]
    SetGameDataError(#[from] SetGameDataError),
    #[error("GetGameDataError: {0}")]
    GetGameDataError(#[from] GetGameDataError),
    #[error("CreateObjectError: {0}")]
    CreateObjectError(#[from] CreateObjectError),
    #[error("UpdateObjectError: {0}")]
    UpdateObjectError(#[from] UpdateObjectError),
    #[error("DeleteObjectError: {0}")]
    DeleteObjectError(#[from] DeleteObjectError),
    #[error("DirectSendingError: {0}")]
    DirectSendingError(#[from] DirectSendingError),
    #[error("ItemTransferError: {0}")]
    ItemTransferError(#[from] ItemTransferError),
    #[error("TotalPlayersDataQueryError: {0}")]
    TotalPlayersDataQueryError(#[from] TotalPlayersDataQueryError),
    #[error("SetWorldError: {0}")]
    SetWorldError(#[from] SetWorldError),
    #[error("LeaveWorldError: {0}")]
    LeaveWorldError(#[from] LeaveWorldError),
    #[error("CloseSocketError: {0}")]
    CloseSocketError(#[from] CloseSocketError),
    #[error("TopListQueryError: {0}")]
    TopListQueryError(#[from] TopListQueryError),
}

fn not_implemented_errdisplay(packet: &Packet) -> String {
    let mut out = format!("action {:?} is not implemented", &packet.action);
    if packet.action == Action::UNKNOWN {
        out.push_str(&format!(
            "{}({}): {:?}",
            out,
            packet.real_action,
            packet.as_bytes()
        ));
    }
    out
}

#[derive(Debug)]
pub enum OnUpdateOk {
    #[allow(dead_code)]
    Broadcast(Packet),
    Response(Packet),
    Complete,
}

fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub(super) fn object_rejected(
    operation: u8,
    client_seq: u32,
    object_id: u64,
    code: &str,
    message: impl AsRef<str>,
) -> OnUpdateOk {
    let message = message.as_ref();
    let rejection = crate::mod_entity::codec::ObjectRejection {
        operation,
        client_seq,
        object_id,
        code: truncate_utf8(code, 64).to_owned(),
        message: truncate_utf8(message, 256).to_owned(),
    };
    let data = crate::mod_entity::codec::serialize_rejected(&rejection);
    OnUpdateOk::Response(Packet::new(Action::OBJECT_REJECTED, &data))
}

pub(super) trait OnUpdate {
    fn on_update(&mut self, client_id: ClientID, packet: Packet);
}

impl OnUpdate for Server {
    #[tracing::instrument(
        skip_all,
        fields(
            p.action = packet.action.to_string(),
            p.event_size = packet.event_size,
            p.real_data_size = packet.data.len(),
            client_id = client_id,
            player_bind_id = field::Empty,
            player_name = field::Empty,
            game_id = field::Empty,
            player_world = field::Empty,
        )
    )]
    fn on_update(&mut self, client_id: ClientID, packet: Packet) {
        record_action_context(self, client_id);
        view("[<-]", &packet, &self.conf);

        let result = match packet.action {
            Action::ATTACH_TO_GAME => self.attach_to_game(&packet, client_id),
            Action::RESTORE_CONNECTION => self.restore_connection(&packet, client_id),
            Action::MOD_MANIFEST => self.mod_manifest(&packet, client_id),
            Action::GAME_CONFIG_QUERY => self.game_config_query(&packet, client_id),
            Action::ENTITY_TYPES => self.entity_types(&packet, client_id),
            Action::ENTITY_CREATE => self.entity_create(&packet, client_id),
            Action::ENTITY_UPDATE => self.entity_update(&packet, client_id),
            Action::ENTITY_DELETE => self.entity_delete(&packet, client_id),
            Action::SERVER_TIME_QUERY => self.server_time_query(&packet, client_id),
            Action::GAMES_LIST_QUERY => self.games_list_query(&packet, client_id),
            Action::TOP_LIST_QUERY => self.top_list_query(&packet, client_id),
            Action::TOTAL_PLAYERS_DATA_QUERY => self.total_players_data_query(&packet, client_id),
            Action::REGISTER_NAME => self.register_name(&packet, client_id),
            Action::SET_PLAYER_DATA => self.set_player_data(&packet, client_id),
            Action::SET_POSITION => self.set_position(&packet, client_id),
            Action::SET_GAME_DATA => self.set_game_data(&packet, client_id),
            Action::GET_GAME_DATA => self.get_game_data(&packet, client_id),
            Action::CREATE_OBJECT => self.create_object(&packet, client_id),
            Action::SET_WORLD => self.set_world(&packet, client_id),
            Action::LEAVE_WORLD => self.leave_world(&packet, client_id),
            Action::UPDATE_OBJECT => self.update_object(&packet, client_id),
            Action::DELETE_OBJECT => self.delete_object(&packet, client_id),
            Action::ITEM_TRANSFER => self.item_transfer(&packet, client_id),
            Action::DIRECT_SENDING => self.direct_sending(&packet, client_id),
            Action::CLOSE_SOCKET => self.close_socket(&packet, client_id),
            _ => Err(OnUpdateError::NotImplementedAction(packet.clone())),
        };

        match result {
            Ok(OnUpdateOk::Response(p)) => {
                if let Some(client) = self.clients.iter_mut().find(|c| c.id == client_id) {
                    view("[->]", &packet, &self.conf);
                    client.send(&p);
                } else {
                    warn!("Error: can't send response to client with id={}", client_id);
                }
            }
            Ok(OnUpdateOk::Broadcast(p)) => {
                view("[=>]", &packet, &self.conf);
                self.notify_all(client_id, &p);
            }
            Ok(OnUpdateOk::Complete) => {
                match &packet.action {
                    Action::CREATE_OBJECT | Action::UPDATE_OBJECT | Action::DELETE_OBJECT => {}
                    _ => view("[ok]", &packet, &self.conf),
                };
            }
            Err(err) => error!("{}", err),
        }
    }
}

fn record_action_context(server: &Server, client_id: ClientID) {
    let span = Span::current();
    if let Some(game) = server.get_game_by_clientid(client_id) {
        span.record("game_id", game.id as u64);
        if let Some(player) = game.get_player(client_id) {
            if let Some(bind) = player.bind {
                span.record("player_bind_id", bind.id() as u64);
            }
            if let Some(auth) = &player.auth {
                span.record("player_name", field::display(auth.name_utf8()));
            } else {
                span.record("player_name", "<none>");
            }
            if let Some(world) = &player.world {
                span.record("player_world", world.borrow().id as u64);
            } else {
                span.record("player_world", "<none>");
            }
        }
    } else {
        span.record("game_id", "<none>");
        span.record("player_bind_id", "<none>");
        span.record("player_name", "<none>");
        span.record("player_world", "<none>");
    }
}

fn view(prefix: &str, p: &Packet, conf: &ServerConfig) {
    use Action::*;

    match &p.action {
        a @ (CREATE_OBJECT | UPDATE_OBJECT | DELETE_OBJECT | ITEM_TRANSFER | ITEM_STATE
        | ITEM_REMOVED) => {
            trace!("{} {:?}: {:X?}", prefix, a, &p.data);
        }
        a @ (SERVER_TIME | SERVER_TIME_QUERY | SERVER_TIME_RESPONSE) => {
            if !conf.supress_log_server_time {
                trace!("{} {:?}: {:X?}", prefix, a, &p.data);
            }
        }
        a @ GAMES_LIST_QUERY => {
            if !conf.supress_log_games_list_query {
                debug!("{} {:?}", prefix, a)
            }
        }
        a => {
            info!("{} {:?}", prefix, a);
            debug!("{} {:?}: {:?}", prefix, a, &p.data);
        }
    }
}
