// Two-client acceptance for the relayed `example:snake` mode: both clients join
// one game with the same manifest/type registry, the host creates the nine
// checkpoints, a joiner advances its own progress entity in snake order, and
// both peers receive the same records through the server.

use std::cell::RefCell;
use std::rc::Rc;

use crate::client::test_client_with_queue;
use crate::game::{Config, Game, GameMode, Passembloss, Type, World};
use crate::game_config::{FieldValue, GameConfig, GameConfigField};
use crate::mod_entity::{
    EntityFieldSchema, EntityFieldType, EntityType, EntityTypeRegistry, codec,
};
use crate::mod_manifest::{ModEntry, ModManifest};
use crate::player::Player;
use crate::protocol::{Action, NetTransportSend, Packet};

use super::*;

fn int_field(name: &str, value: i64) -> GameConfigField {
    GameConfigField {
        name: name.to_owned(),
        value: FieldValue::Int(value),
    }
}

fn text_field(name: &str, value: &str) -> GameConfigField {
    GameConfigField {
        name: name.to_owned(),
        value: FieldValue::Text(value.to_owned()),
    }
}

fn manifest() -> ModManifest {
    ModManifest::new(0, vec![ModEntry::new("example", "1", 0x1234, 0)])
}

fn entity_types() -> EntityTypeRegistry {
    fn int_schema(name: &str, min_value: i64, max_value: i64) -> EntityFieldSchema {
        EntityFieldSchema {
            name: name.to_owned(),
            field_type: EntityFieldType::Int,
            min_value,
            max_value,
            max_text: 256,
            required: false,
            opaque: false,
        }
    }

    fn text_schema(name: &str, max_text: u16, required: bool, opaque: bool) -> EntityFieldSchema {
        EntityFieldSchema {
            name: name.to_owned(),
            field_type: EntityFieldType::Text,
            min_value: 0,
            max_value: 0,
            max_text,
            required,
            opaque,
        }
    }

    EntityTypeRegistry::seal(vec![EntityType {
        name: "example:snake_checkpoint".to_owned(),
        version: 2,
        flags: 0,
        content_hash: 0,
        state_schema: vec![
            text_schema("mode", 96, true, true),
            text_schema("role", 16, true, true),
            int_schema("checkpoint_index", 0, 63),
            int_schema("next", -1, 63),
            int_schema("origin_x", -1_000_000, 1_000_000),
            int_schema("origin_y", -1_000_000, 1_000_000),
            int_schema("z", 0, 4096),
            int_schema("scale_percent", 1, 1000),
            text_schema("label", 32, false, true),
            text_schema("model", 64, false, true),
            int_schema("expected", -1, 63),
        ],
    }])
    .unwrap()
}

fn typed_snake() -> GameConfig {
    let mut config = GameConfig {
        mode_name: "example:snake".to_owned(),
        mode_version: 1,
        rng_seed: 7,
        rules_hash: 0,
        fields: vec![
            int_field("checkpoints_number", 9),
            text_field("authority", "self"),
            text_field("authority.role_field", "role"),
            text_field("authority.checkpoint.create", "host"),
            text_field("authority.checkpoint.update", "host"),
            text_field("authority.checkpoint.delete", "host"),
            text_field("authority.progress.create", "self"),
            text_field("authority.progress.update", "self"),
            text_field("authority.progress.delete", "self"),
            int_field("mode_schema_hash", 0x55aa),
        ],
    };
    config.recompute_hash();
    config
}

fn game_data_packet() -> Vec<u8> {
    let legacy = Config {
        initial_rnd: 7,
        initial_cash: 100,
        artefacts_using: 0,
        in_escave_time: 60,
        color: 2,
        game_type: GameMode::Passembloss(Passembloss {
            checkpoints_number: 9,
            random_escave: -1,
        }),
    };
    let mut data = b"Snake\0".to_vec();
    let mut wire = legacy.to_vangers_byte();
    wire.resize(44, 0);
    data.extend(wire);
    data.extend(typed_snake().to_bytes());
    data
}

fn drain(receiver: &mut tokio::sync::mpsc::Receiver<Vec<u8>>) -> Vec<(u8, Vec<u8>)> {
    let mut packets = Vec::new();
    while let Ok(bytes) = receiver.try_recv() {
        assert!(bytes.len() >= 3, "packet header");
        packets.push((bytes[2], bytes[3..].to_vec()));
    }
    packets
}

fn count_action(packets: &[(u8, Vec<u8>)], action: Action) -> usize {
    packets
        .iter()
        .filter(|(actual, _)| *actual == action as u8)
        .count()
}

#[test]
fn two_clients_relay_nine_snake_checkpoints_and_progress() {
    let mut srv = Server::new(Default::default());

    let (mut client_a, mut rx_a) = test_client_with_queue(1, 128);
    client_a.mod_manifest = manifest();
    client_a.pending_entity_types = Some(entity_types());
    let (mut client_b, mut rx_b) = test_client_with_queue(2, 128);
    client_b.mod_manifest = manifest();
    client_b.pending_entity_types = Some(entity_types());
    srv.clients.push(client_a);
    srv.clients.push(client_b);

    srv.on_update(1, Packet::new(Action::ATTACH_TO_GAME, &0i32.to_le_bytes()));
    let game_id = srv.get_game_by_clientid(1).expect("host game").id;
    srv.on_update(
        2,
        Packet::new(Action::ATTACH_TO_GAME, &(game_id as i32).to_le_bytes()),
    );

    srv.on_update(1, Packet::new(Action::SET_GAME_DATA, &game_data_packet()));
    let stored = srv
        .games
        .get_game_by_id(game_id)
        .unwrap()
        .game_config
        .as_ref()
        .unwrap()
        .clone();
    assert_eq!(stored.mode_name, "example:snake");

    let world = Rc::new(RefCell::new(World::new(3, 1000)));
    {
        let game = srv.games.get_mut_game_by_id(game_id).unwrap();
        game.worlds.push(Rc::clone(&world));
        game.place_player(1, &world.borrow());
        game.place_player(2, &world.borrow());
    }

    let symbol = srv
        .games
        .get_game_by_id(game_id)
        .unwrap()
        .entity_types
        .as_ref()
        .unwrap()
        .symbol("example:snake_checkpoint")
        .unwrap();

    assert_eq!(
        srv.games.get_game_by_id(game_id).unwrap().host_client_id,
        Some(1),
        "the configuring client is the host"
    );

    // A joiner must not be able to spoof a host-authority checkpoint.
    let spoof = codec::EntityCreateRequest {
        client_seq: 999,
        type_symbol: symbol,
        type_version: 2,
        world: 3,
        x: 0,
        y: 0,
        radius: 16,
        state: vec![
            text_field("mode", "example:snake"),
            text_field("role", "checkpoint"),
            int_field("checkpoint_index", 0),
            int_field("next", 1),
        ],
    };
    srv.on_update(
        2,
        Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&spoof)),
    );
    assert_eq!(
        srv.games
            .get_game_by_id(game_id)
            .unwrap()
            .mod_entities
            .len(),
        0,
        "non-host checkpoint create is rejected"
    );
    drain(&mut rx_a);
    drain(&mut rx_b);

    // A rejected create must not consume the client sequence: the same
    // (owner, client_seq) retry with valid state must succeed.
    let invalid = codec::EntityCreateRequest {
        client_seq: 1,
        type_symbol: symbol,
        type_version: 2,
        world: 3,
        x: 0,
        y: 0,
        radius: 16,
        state: vec![int_field("checkpoint_index", 0), int_field("next", 1)],
    };
    srv.on_update(
        1,
        Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&invalid)),
    );
    assert_eq!(
        srv.games
            .get_game_by_id(game_id)
            .unwrap()
            .mod_entities
            .len(),
        0,
        "invalid create is rejected"
    );
    drain(&mut rx_a);
    drain(&mut rx_b);

    // Snake order: 0->1->2->5->4->3->6->7->8.
    let order = [0i64, 1, 2, 5, 4, 3, 6, 7, 8];
    let next = [1i64, 2, 5, 4, 3, 6, 7, 8, -1];
    for position in 0..9usize {
        let request = codec::EntityCreateRequest {
            client_seq: position as u32 + 1,
            type_symbol: symbol,
            type_version: 2,
            world: 3,
            x: (position as i32 % 3) * 64,
            y: (position as i32 / 3) * 64,
            radius: 16,
            state: vec![
                text_field("mode", "example:snake"),
                text_field("role", "checkpoint"),
                int_field("checkpoint_index", order[position]),
                int_field("next", next[position]),
                text_field("label", &format!("#{}", order[position])),
                text_field("model", "vxod10"),
            ],
        };
        srv.on_update(
            1,
            Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&request)),
        );
    }

    let a_packets = drain(&mut rx_a);
    let b_packets = drain(&mut rx_b);
    assert_eq!(
        count_action(&a_packets, Action::ENTITY_CREATED),
        9,
        "host actions: {:?}",
        a_packets.iter().map(|packet| packet.0).collect::<Vec<_>>()
    );
    assert_eq!(
        count_action(&b_packets, Action::ENTITY_CREATED),
        9,
        "joiner actions: {:?}",
        b_packets.iter().map(|packet| packet.0).collect::<Vec<_>>()
    );

    let game = srv.games.get_game_by_id(game_id).unwrap();
    assert_eq!(game.mod_entities.len(), 9, "stored entities");
    for packet in &b_packets {
        if packet.0 != Action::ENTITY_CREATED as u8 {
            continue;
        }
        let entity = codec::parse_entity(&packet.1).unwrap();
        assert_eq!(entity.type_symbol, symbol);
        assert_eq!(entity.world, 3);
        let index = entity
            .state
            .iter()
            .find(|field| field.name == "checkpoint_index")
            .map(|field| field.value.as_i64())
            .unwrap();
        assert!(order.contains(&index));
    }

    // Repeating a create with the same (owner, client_seq) is idempotent: the
    // relay returns the existing entity instead of inserting a duplicate.
    let duplicate = codec::EntityCreateRequest {
        client_seq: 1,
        type_symbol: symbol,
        type_version: 2,
        world: 3,
        x: 0,
        y: 0,
        radius: 16,
        state: vec![
            text_field("mode", "example:snake"),
            text_field("role", "checkpoint"),
            int_field("checkpoint_index", order[0]),
            int_field("next", next[0]),
            text_field("label", "#0"),
            text_field("model", "vxod10"),
        ],
    };
    srv.on_update(
        1,
        Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&duplicate)),
    );
    assert_eq!(
        srv.games
            .get_game_by_id(game_id)
            .unwrap()
            .mod_entities
            .len(),
        9,
        "duplicate create does not insert a new entity"
    );
    drain(&mut rx_a);
    drain(&mut rx_b);

    // The joiner creates and advances its own progress entity.
    let progress = codec::EntityCreateRequest {
        client_seq: 100,
        type_symbol: symbol,
        type_version: 2,
        world: 3,
        x: 10,
        y: 20,
        radius: 1,
        state: vec![
            text_field("mode", "example:snake"),
            text_field("role", "progress"),
            int_field("expected", 0),
        ],
    };
    srv.on_update(
        2,
        Packet::new(Action::ENTITY_CREATE, &codec::serialize_create(&progress)),
    );
    let progress_id = {
        let game = srv.games.get_game_by_id(game_id).unwrap();
        game.mod_entities
            .snapshot(3)
            .into_iter()
            .find(|entity| {
                entity
                    .state
                    .iter()
                    .any(|field| field.name == "role" && field.value.as_text() == "progress")
            })
            .map(|entity| entity.id)
            .expect("progress entity")
    };
    let update = codec::EntityUpdateRequest {
        id: progress_id,
        revision: 1,
        x: 10,
        y: 20,
        radius: 1,
        state: vec![
            text_field("mode", "example:snake"),
            text_field("role", "progress"),
            int_field("expected", 1),
        ],
    };
    srv.on_update(
        2,
        Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
    );

    let a_packets = drain(&mut rx_a);
    assert_eq!(count_action(&a_packets, Action::ENTITY_CREATED), 1);
    let updated = a_packets
        .iter()
        .find(|(action, _)| *action == Action::ENTITY_UPDATED as u8)
        .expect("joiner update relayed to host");
    let entity = codec::parse_entity(&updated.1).unwrap();
    assert_eq!(entity.id, progress_id);
    assert_eq!(entity.revision, 2);
    let expected = entity
        .state
        .iter()
        .find(|field| field.name == "expected")
        .map(|field| field.value.as_i64())
        .unwrap();
    assert_eq!(expected, 1);

    // The progress role is self-authority: even the host must not rewrite
    // another player's progress.
    let host_update = codec::EntityUpdateRequest {
        id: progress_id,
        revision: 2,
        x: 10,
        y: 20,
        radius: 1,
        state: vec![
            text_field("mode", "example:snake"),
            text_field("role", "progress"),
            int_field("expected", 5),
        ],
    };
    srv.on_update(
        1,
        Packet::new(
            Action::ENTITY_UPDATE,
            &codec::serialize_update(&host_update),
        ),
    );
    let stored = srv
        .games
        .get_game_by_id(game_id)
        .unwrap()
        .mod_entities
        .get(progress_id)
        .unwrap();
    assert_eq!(
        stored
            .state
            .iter()
            .find(|field| field.name == "expected")
            .map(|field| field.value.as_i64()),
        Some(1),
        "host progress rewrite is rejected"
    );
    assert_eq!(stored.revision, 2, "rejected update does not bump revision");

    // Advance to the last checkpoint and then to the -1 finished sentinel.
    // The declared schema must accept the sentinel or the race can never end.
    for (revision, next) in [(2u32, 2i64), (3u32, -1i64)] {
        let update = codec::EntityUpdateRequest {
            id: progress_id,
            revision,
            x: 10,
            y: 20,
            radius: 1,
            state: vec![
                text_field("mode", "example:snake"),
                text_field("role", "progress"),
                int_field("expected", next),
            ],
        };
        srv.on_update(
            2,
            Packet::new(Action::ENTITY_UPDATE, &codec::serialize_update(&update)),
        );
    }

    let stored = srv
        .games
        .get_game_by_id(game_id)
        .unwrap()
        .mod_entities
        .get(progress_id)
        .unwrap();
    assert_eq!(stored.revision, 4);
    let expected = stored
        .state
        .iter()
        .find(|field| field.name == "expected")
        .map(|field| field.value.as_i64())
        .unwrap();
    assert_eq!(expected, -1, "finished progress sentinel is accepted");

    let a_packets = drain(&mut rx_a);
    let finished = a_packets
        .iter()
        .rev()
        .find(|(action, _)| *action == Action::ENTITY_UPDATED as u8)
        .expect("finished progress update relayed to host");
    let entity = codec::parse_entity(&finished.1).unwrap();
    let expected = entity
        .state
        .iter()
        .find(|field| field.name == "expected")
        .map(|field| field.value.as_i64())
        .unwrap();
    assert_eq!(expected, -1);
}
