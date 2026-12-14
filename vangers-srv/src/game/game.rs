use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CStr;
use std::rc::Rc;

use crate::client::ClientID;
use crate::game_config::{GameConfig, GameOperation};
use crate::mod_entity::{EntityStore, EntityTypeRegistry, ModEntity, Visibility};
use crate::mod_manifest::ModManifest;
use crate::player::{Player, Status as PlayerStatus};
use crate::protocol::{NetTransportReceive, NetTransportSend};
use crate::utils::Uptime;
use crate::vanject::Pos;
use crate::vanject::Vanject;

use super::Config;
use super::Type;
use super::World;

const MAX_PLAYER_ID: u8 = 30u8; // or 31 (?)
const MIN_PLAYER_ID: u8 = 1u8;

pub type GameID = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntityOperation {
    Create,
    Update,
    Delete,
}

pub struct Game {
    pub id: GameID,
    pub name: Vec<u8>,
    pub players: Vec<Player>,
    pub removed_players: Vec<RemovedPlayer>,
    pub worlds: Vec<Rc<RefCell<World>>>,
    pub birth_time: Uptime,
    pub config: Option<Config>,
    pub game_config: Option<GameConfig>,
    /// Client that configured the game. Host-authority entities may only be
    /// created or modified by it.
    pub host_client_id: Option<ClientID>,
    pub mod_manifest: ModManifest,
    pub entity_types: Option<EntityTypeRegistry>,
    pub mod_entities: EntityStore,
    pub vanjects: HashMap<i32, Vanject>,
    // Bitwise field. Used to marks which players' ids already taken.
    // Each bit marks its own player.
    // used_players_ids: u32
}

impl std::fmt::Debug for Game {
    fn fmt(&self, fmt: &mut std::fmt::Formatter) -> std::fmt::Result {
        let name = match CStr::from_bytes_with_nul(&self.name) {
            Ok(cstr) => cstr.to_string_lossy(),
            Err(_) => Cow::Borrowed("[CORRUPT NAME]"),
        };

        fmt.debug_struct("Game")
            .field("id", &self.id)
            .field("name", &name)
            .field("birth_time", &self.birth_time)
            .field("players", &self.players)
            .field("removed_players", &self.removed_players)
            .field("worlds", &self.worlds)
            .field("config", &self.config)
            .field(
                "mod_entity_types",
                &self.entity_types.as_ref().map(EntityTypeRegistry::len),
            )
            .field("mod_entities_count", &self.mod_entities.len())
            .field("vanjects_count", &self.vanjects.len())
            .finish()
    }
}

impl Game {
    pub fn is_configured(&self) -> bool {
        self.config.is_some()
    }

    pub fn new(id: u32) -> Self {
        Self {
            id,
            name: vec![],
            players: vec![],
            removed_players: vec![],
            worlds: vec![],
            birth_time: Uptime::new(),
            config: None, // used_players_ids: 0,
            game_config: None,
            host_client_id: None,
            mod_manifest: ModManifest::default(),
            entity_types: None,
            mod_entities: EntityStore::default(),
            vanjects: HashMap::new(),
        }
    }

    pub fn get_player(&self, client_id: ClientID) -> Option<&Player> {
        self.players.iter().find(|p| p.client_id == client_id)
    }

    pub fn get_mut_player(&mut self, client_id: ClientID) -> Option<&mut Player> {
        self.players.iter_mut().find(|p| p.client_id == client_id)
    }

    /// Returns new unique `player_id` if the game has free player slots.
    fn get_uniq_player_id(&self) -> Option<u8> {
        let mut ids = self
            .players
            .iter()
            .filter(|&p| p.bind.is_some())
            .map(|p| p.bind.unwrap().id())
            .collect::<Vec<_>>();
        ids.sort();

        let mut iter = ids.iter();

        for i in MIN_PLAYER_ID..=MAX_PLAYER_ID {
            match iter.next() {
                Some(&id) if id == i => continue,
                _ => return Some(i),
            }
        }

        None
    }

    // pub fn add_vanject(
    //     &mut self,
    //     vanject: Vanject,
    //     client_id: ClientID,
    // ) -> Result<Option<crate::protocol::Packet>, &'static str> {
    //     let player = match self.players.iter_mut().find(|p| p.client_id == client_id) {
    //         Some(p) => p,
    //         None => return Err("player not found"),
    //     };

    //     if vanject.is_non_global() && player.world.is_none() {
    //         return Err("create vanject before set world");
    //     }

    //     let player_bind_id = match &player.bind {
    //         Some(bind) => bind.id,
    //         None => return Err("player not bind"),
    //     };

    //     if vanject.get_type() == NID::VANGER {
    //         let mut world = player.world.as_ref().unwrap().borrow_mut();
    //         player.pos_x = vanject.pos.x;
    //         player.pos_y = vanject.pos.y;
    //         world.vanjects.insert(vanject.id, vanject);

    //         let data = std::iter::empty()
    //             .chain(&[player_bind_id])
    //             .chain(&player.pos_x.to_le_bytes())
    //             .chain(&player.pos_y.to_le_bytes())
    //             .map(|&b| b)
    //             .collect::<Vec<_>>();

    //         let answer =
    //             crate::protocol::Packet::new(crate::protocol::Action::PLAYERS_POSITION, &data);
    //         // self.notify_game(&answer, client_id);
    //         return Ok(Some(answer));
    //     //Original-C: world.process_set_position(player);
    //     } else {
    //         // println!("ignore non-vanger vanject");
    //     }

    //     return Ok(None);

    //     // if vanject.is_non_global() {
    //     //     let mut world = player.world.as_ref().unwrap().borrow_mut();
    //     //     if world.vanjects.contains_key(&vanject.id) {
    //     //         println!(
    //     //             "CREATE_OBJECT: vanject with that id is already exists in the WORLD, ignore"
    //     //         );
    //     //         // todo!()
    //     //     }

    //     //     if vanject.get_type() == NID::VANGER {
    //     //         player.pos_x = vanject.pos.x;
    //     //         player.pos_y = vanject.pos.y;
    //     //         world.vanjects.insert(vanject.id, vanject);
    //     //     //Original-C: world.process_set_position(player);
    //     //     } else if !vanject.is_players() {
    //     //         world.vanjects.insert(vanject.id, vanject);
    //     //     } else {
    //     //         world.vanjects.insert(vanject.id, vanject);
    //     //         //Original-C:  world -> process_create_inventory(this, obj);
    //     //     }
    //     // } else {
    //     //     if self.vanjects.contains_key(&vanject.id) {
    //     //         println!(
    //     //             "CREATE_OBJECT: vanject with id=`{}` is already exists in the GAME, ignore",
    //     //             vanject.id
    //     //         );
    //     //         // todo!()
    //     //     }
    //     //     self.vanjects.insert(vanject.id, vanject);
    //     //     //Original-C:  game -> process_create_globals(!(in_buffer.current_event() & ECHO_EVENT) ? this : 0, obj);
    //     // }

    //     // Ok(())
    // }

    /// Assign player to the world.
    /// Returns `true` if player status has been changed
    pub fn place_player(&mut self, client_id: ClientID, world: &World) -> bool {
        if let (Some(p), Some(w)) = (
            self.players.iter_mut().find(|p| p.client_id == client_id),
            self.worlds.iter().find(|w| w.borrow().id == world.id),
        ) {
            p.world = Some(Rc::clone(w));
            if p.status != PlayerStatus::GAMING {
                p.status = PlayerStatus::GAMING;
                true
            } else {
                false
            }
        } else {
            panic!("given player or\\and world are not includes in internal arrays");
        }
    }

    /// Try to attach `p` player to the game.
    /// Returns attached player's id if player was attached sucessfully, otherwise `0`.
    pub fn attach_player(&mut self, mut p: Player) -> Option<u8> {
        match self.get_uniq_player_id() {
            Some(uniq_id) if uniq_id > 0 => {
                self.removed_players
                    .retain(|player| player.bind_id != uniq_id);
                p.set_bind(uniq_id);
                self.players.push(p);
                Some(uniq_id)
            }
            _ => None,
        }
    }

    /// Stores an already parsed legacy config and an optional typed config
    /// appended by a capability-gated client.
    pub fn set_config(
        &mut self,
        config: Config,
        typed: Option<GameConfig>,
    ) -> Result<(), &'static str> {
        if self.is_configured() {
            return Err("already configured");
        }

        let typed = typed.unwrap_or_else(|| GameConfig::from_legacy(&config));
        if let Err(error) = typed.validate() {
            return Err(Box::leak(error.to_string().into_boxed_str()));
        }
        self.game_config = Some(typed);
        self.config = Some(config);
        Ok(())
    }

    /// Enforces the active mode's declared slot `access` policy for a
    /// replicated object action. A type without a slot uses `default_access`;
    /// before configuration the owner policy is used as the default.
    pub fn authorize_entity(
        &self,
        client_id: ClientID,
        bind: u8,
        operation: EntityOperation,
        object_type: &str,
        owner: u8,
    ) -> bool {
        let operation = match operation {
            EntityOperation::Create => GameOperation::Create,
            EntityOperation::Update => GameOperation::Update,
            EntityOperation::Delete => GameOperation::Delete,
        };
        let is_host = self.host_client_id == Some(client_id);
        let is_owner = owner == bind;
        match &self.game_config {
            Some(config) => config.allows(object_type, operation, is_host, is_owner),
            None => operation == GameOperation::Create || is_owner,
        }
    }

    /// Team identity for replicated visibility. The legacy player body color is
    /// the team key; modes that do not use teams still get a stable value.
    pub fn team_of(&self, bind: u8) -> u8 {
        self.players
            .iter()
            .find(|player| player.bind.map(|bind| bind.id()) == Some(bind))
            .and_then(|player| player.body.as_ref())
            .map(|body| body.color)
            .unwrap_or(0)
    }

    /// Whether `viewer_bind` may see `entity` through the snapshot/relay.
    /// World filtering for `SameWorld` is done by the caller.
    pub fn entity_visible_to(&self, entity: &ModEntity, viewer_bind: u8) -> bool {
        match entity.visible_to {
            Visibility::SameWorld => true,
            Visibility::Owner => entity.owner == viewer_bind,
            Visibility::Team => {
                let team = entity.team.unwrap_or_else(|| self.team_of(entity.owner));
                self.team_of(viewer_bind) == team
            }
            Visibility::Everyone => true,
        }
    }

    /// Chooses a deterministic replacement when the current host leaves the
    /// game. Prefers a player who is currently in a world and falls back to
    /// join order. Returns the new host's client id and player binding.
    pub fn replace_host(&mut self, departed: ClientID) -> Option<(ClientID, u8)> {
        if self.host_client_id != Some(departed) {
            return None;
        }
        let replacement = self
            .players
            .iter()
            .find(|player| player.world.is_some())
            .or_else(|| self.players.first());
        let Some(replacement) = replacement else {
            self.host_client_id = None;
            return None;
        };
        let client_id = replacement.client_id;
        let bind = replacement.bind.map(|bind| bind.id()).unwrap_or(0);
        self.host_client_id = Some(client_id);
        Some((client_id, bind))
    }

    #[allow(dead_code)]
    pub fn get_gmtype(&self) -> Type {
        match self.config {
            Some(ref a) => a.get_gametype(),
            _ => Type::UNCONFIGURED,
        }
    }
}

#[derive(Debug)]
pub struct RemovedPlayer {
    pub bind_id: u8,
    pub status: PlayerStatus,
    pub world: u8,
    pub pos: Pos<i16>,
    pub name: Vec<u8>,
    pub unicode_name: Option<Vec<u8>>,
    pub body: Vec<u8>,
}

impl RemovedPlayer {
    pub fn from_player(player: &Player) -> Option<Self> {
        let bind_id = player.bind.map(|bind| bind.id())?;
        let auth = player.auth.as_ref()?;
        let name = auth.name().to_vec();
        let unicode_name = auth.unicode_name().map(<[u8]>::to_vec);
        let body = player.body.as_ref()?.to_vangers_byte();
        let world = player
            .world
            .as_ref()
            .map(|world| world.borrow().id)
            .unwrap_or(0);

        Some(Self {
            bind_id,
            status: player.status,
            world,
            pos: player.pos,
            name,
            unicode_name,
            body,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game_with_players(players: &[ClientID]) -> Game {
        let mut game = Game::new(1);
        for &client_id in players {
            game.attach_player(Player::new(client_id));
        }
        game
    }

    #[test]
    fn replace_host_prefers_a_player_in_a_world() {
        let mut game = game_with_players(&[11, 22, 33]);
        let world = Rc::new(RefCell::new(World::new(1, 100)));
        game.worlds.push(Rc::clone(&world));
        // 22 is in the world, 33 is in the menu.
        game.place_player(22, &world.borrow());
        game.host_client_id = Some(11);
        game.players.retain(|player| player.client_id != 11);

        assert_eq!(game.replace_host(11), Some((22, 2)));
        assert_eq!(game.host_client_id, Some(22));
    }

    #[test]
    fn replace_host_ignores_non_host_departure() {
        let mut game = game_with_players(&[11, 22]);
        game.host_client_id = Some(11);

        assert_eq!(game.replace_host(22), None);
        assert_eq!(game.host_client_id, Some(11));
    }
}
