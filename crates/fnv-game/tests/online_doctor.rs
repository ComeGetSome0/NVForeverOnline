//! A doctor's care of an online server's player (`fnv_game::online::services`,
//! docs/design/online-server.md §26.246): what the doctor does in the player's own game is
//! noted, and the server gives the same to the player's stand-in though the doctors' quest is
//! barred there. A synthetic plugin built in memory; no game data.

use crate::common;

use common::*;
use fnv_esm::raw::Subrecord;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{HEALTH, LIMB_CONDITIONS};
use fnv_game::aid::RAD_LEVEL;
use fnv_game::data::topic_type;
use fnv_game::game::{Game, GameConfig};
use fnv_game::online::services::Care;
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const CAPS: u32 = 0xF;
const LIMB: u16 = *LIMB_CONDITIONS.start();
const QDOC: u32 = 0x900;
const SCRIPT: u32 = 0x901;
const DOCTOR: u32 = 0x920;
const DOCTOR_REF: u32 = 0x320;
const OTHER: u32 = 0x921;
const OTHER_REF: u32 = 0x321;
const CELL: u32 = 0x200;
const TOPIC: u32 = 0x930;
const I_HEAL: u32 = 0xA01;
const I_RADS: u32 = 0xA02;
const I_SELF: u32 = 0xA03;

const GET_AV: u16 = 0x100E;
const SET_AV: u16 = 0x100F;
const SET_STAGE: u16 = 0x1039;
const REMOVE_ITEM: u16 = 0x1052;
const RESET_HEALTH: u16 = 0x1150;
const RESTORE_AV: u16 = 0x1182;
/// Variable01, the actor value the doctors' scripts go by.
const VARIABLE01: u16 = 62;

fn r(slot: u16) -> Vec<u8> {
    [vec![b'r'], le16(slot)].concat()
}

fn n(v: i32) -> Vec<u8> {
    [vec![b'n'], v.to_le_bytes().to_vec()].concat()
}

fn args(params: &[Vec<u8>]) -> Vec<u8> {
    [le16(params.len() as u16), params.concat()].concat()
}

/// `<ref slot>.<op> params`, or without a reference for slot 0.
fn call(on: u16, op: u16, params: &[Vec<u8>]) -> Vec<u8> {
    let c = st(op, &args(params));
    if on == 0 { c } else { [le16(0x1C), le16(on), c].concat() }
}

fn info(id: u32, body: &[u8], refs: &[u32]) -> Vec<u8> {
    let trdt = [vec![0; 4], 50u32.to_le_bytes().to_vec(), vec![0; 4], vec![1, 0, 0, 0], vec![0; 8]].concat();
    let mut s = vec![sub(b"DATA", vec![0; 4]), sub(b"QSTI", QDOC.to_le_bytes().to_vec())];
    s.extend([sub(b"TRDT", trdt), sub(b"NAM1", z("There.")), sub(b"NAM2", z("")), sub(b"NAM3", z(""))]);
    s.extend(unit(0, &[], &[], &[]));
    s.push(sub(b"NEXT", vec![]));
    s.extend(unit(0, body, &[], refs));
    s.push(sub(b"ANAM", DOCTOR.to_le_bytes().to_vec()));
    record(b"INFO", 0, id, &s)
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let player = FormId::PLAYER_REF.0;
    let misc = record(b"MISC", 0, CAPS, &[sub(b"EDID", z("Caps001")), sub(b"DATA", [1i32.to_le_bytes(), 0f32.to_le_bytes()].concat())]);
    // The doctors' quest: 10 heals, 30 takes the rads.
    let stage = |s: i16, body: Vec<u8>| -> Vec<Subrecord> { [vec![sub(b"INDX", s.to_le_bytes().to_vec()), sub(b"QSDT", vec![0])], unit(0, &body, &[], &[player])].concat() };
    let quest = [
        // Repeated stages, as VDoctors.
        vec![sub(b"EDID", z("QDoctors")), sub(b"DATA", [vec![0x08u8, 50, 0, 0], 0f32.to_le_bytes().to_vec()].concat())],
        stage(10, call(1, RESET_HEALTH, &[])),
        stage(30, call(1, RESTORE_AV, &[le16(RAD_LEVEL), n(1000)])),
    ]
    .concat();
    // The doctor's own script: Variable01 at 1, it heals and puts it to 3.
    let cond = ex(&[xcall(GET_AV, &args(&[le16(VARIABLE01)])), a("1"), a("==")]);
    let then = [call(0, SET_STAGE, &[r(1), n(10)]), call(0, SET_AV, &[le16(VARIABLE01), n(3)])].concat();
    let body = [st(0x16, &[le16(2), le16(cond.len() as u16), cond].concat()), then, st(0x19, &[])].concat();
    let scpt = [vec![sub(b"EDID", z("DoctorScript"))], unit(0, &script(&[(0, None, body)]), &[], &[QDOC])].concat();
    let npc = |id: u32, edid: &str, script: Option<u32>| {
        let mut s = vec![sub(b"EDID", z(edid))];
        s.extend(script.map(|f| sub(b"SCRI", f.to_le_bytes().to_vec())));
        record(b"NPC_", 0, id, &s)
    };
    let lines = [
        info(I_HEAL, &[call(0, SET_AV, &[le16(VARIABLE01), n(1)]), call(1, REMOVE_ITEM, &[r(2), n(75)])].concat(), &[player, CAPS]),
        info(I_RADS, &[call(0, SET_STAGE, &[r(3), n(30)]), call(1, REMOVE_ITEM, &[r(2), n(100)])].concat(), &[player, CAPS, QDOC]),
        info(I_SELF, &call(1, RESET_HEALTH, &[]), &[player]),
    ]
    .concat();
    let topic = [record(b"DIAL", 0, TOPIC, &[sub(b"EDID", z("Heal")), sub(b"FULL", z("Heal")), sub(b"DATA", vec![topic_type::TOPIC, 2])]), group(TOPIC.to_le_bytes(), 7, &lines)].concat();
    let placed = |id: u32, base: u32| record(b"ACHR", 0, id, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])]);
    let children = group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 9, &[placed(DOCTOR_REF, DOCTOR), placed(OTHER_REF, OTHER)].concat()));
    let cell = [record(b"CELL", 0, CELL, &[sub(b"EDID", z("Clinic"))]), children].concat();
    let bytes = [
        tes4(),
        top(b"MISC", &misc),
        top(b"SCPT", &record(b"SCPT", 0, SCRIPT, &scpt)),
        top(b"NPC_", &[npc(0x7, "Player", None), npc(DOCTOR, "Doctor", Some(SCRIPT)), npc(OTHER, "Other", None)].concat()),
        top(b"QUST", &record(b"QUST", 0, QDOC, &quest)),
        top(b"DIAL", &topic),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell))),
    ]
    .concat();
    let plugins = vec![Plugin::parse(&bytes, "Clinic.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(root.join("schemas/fnv")).unwrap();
    let p = root.join("schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    assert!(data.issues.is_empty(), "{:?}", data.issues);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    g.new_game();
    g
}

/// `r` hurt: 40 health, a crippled limb, 300 rads.
fn hurt(g: &mut Game, r: FormId) {
    let x = g.extra.entry(r).or_default();
    x.av_damage.insert(HEALTH, 40.0);
    x.av_damage.insert(LIMB, 100.0);
    x.actor_values.insert(RAD_LEVEL, 300.0);
}

/// `r`'s damage of health and of the limb, and its rads.
fn state(g: &mut Game, r: FormId) -> (f64, f64, f64) {
    let of = |g: &Game, c: u16| g.extra.get(&r).and_then(|x| x.av_damage.get(&c)).copied().unwrap_or(0.0);
    (of(g, HEALTH), of(g, LIMB), fnv_game::functions::actor_value(g, r, RAD_LEVEL).unwrap())
}

fn say(g: &mut Game, line: u32) {
    let d = g.data.infos[&FormId(line)].clone();
    for u in [d.begin, d.end].into_iter().flatten() {
        g.run_info_result(FormId(DOCTOR_REF), FormId(line), u, d.quest);
    }
}

/// The player's own game notes who saw to it, by which line and how: a stage the line sets, one
/// the doctor's script sets later, and a line that heals itself. Off a server nothing is noted.
#[test]
fn a_players_game_notes_the_care_it_was_given() {
    let f = fixture();
    let mut g = game(&f);
    (g.is_remote_client, g.world_logic_off, g.online_services, g.story_plugins) = (true, true, true, vec![0]);
    let me = FormId::PLAYER_REF;
    g.world.add_item(me, FormId(CAPS), 500).unwrap();
    g.world.get(me).unwrap().cell = Some(FormId(CELL));
    g.world.get(FormId(DOCTOR_REF)).unwrap();
    hurt(&mut g, me);
    assert_eq!((g.care_price(FormId(I_HEAL)), g.care_price(FormId(I_RADS)), g.care_price(FormId(I_SELF))), (75, 100, 0));
    let care = |line: u32, stage: Option<i32>| Care { doctor: FormId(DOCTOR_REF), line: FormId(line), stage: stage.map(|s| (FormId(QDOC), s)) };
    say(&mut g, I_RADS);
    assert_eq!(g.take_cares(), vec![care(I_RADS, Some(30))]);
    assert_eq!(state(&mut g, me), (40.0, 100.0, 0.0));
    say(&mut g, I_HEAL);
    assert_eq!(g.take_cares(), vec![], "the doctor is still to do it");
    for _ in 0..5 {
        g.tick();
    }
    assert_eq!(g.take_cares(), vec![care(I_HEAL, Some(10))], "once");
    assert_eq!(state(&mut g, me), (0.0, 0.0, 0.0));
    say(&mut g, I_SELF);
    assert_eq!(g.take_cares(), vec![care(I_SELF, None)]);
    g.online_services = false;
    say(&mut g, I_RADS);
    assert_eq!(g.take_cares(), vec![]);
}

/// The server, the doctors' quest barred, gives the stand-in the same care, and that alone;
/// one that player cannot have been given is refused.
#[test]
fn the_server_gives_the_stand_in_the_same_care() {
    let f = fixture();
    let mut g = game(&f);
    g.set_quest_gate(fnv_game::quest_gate::QuestGate::new(vec![0], ""));
    (g.online_server, g.no_player) = (true, true);
    let mut stand_in = |x: f32| {
        let r = g.world.place(FormId(0x7), Some(FormId(CELL)), [x, 0.0, 0.0], [0.0; 3], 1).unwrap();
        g.online_actors.insert(r, format!("At {x}"));
        hurt(&mut g, r);
        r
    };
    let (me, far) = (stand_in(100.0), stand_in(5000.0));
    let care = |line: u32, stage: Option<(u32, i32)>| Care { doctor: FormId(DOCTOR_REF), line: FormId(line), stage: stage.map(|(q, s)| (FormId(q), s)) };
    assert!(!g.set_stage(FormId(QDOC), 10), "barred");
    let refused = [
        (far, care(I_HEAL, Some((QDOC, 10)))),
        (me, care(I_HEAL, Some((QDOC, 20)))),
        (me, care(I_HEAL, Some((0x999, 10)))),
        (me, care(I_HEAL, None)),
        (me, care(0x999, Some((QDOC, 10)))),
        (me, Care { doctor: FormId(OTHER_REF), ..care(I_RADS, Some((QDOC, 30))) }),
    ];
    for (who, c) in refused {
        assert!(g.give_care(who, c).is_err(), "{c:?}");
    }
    assert_eq!(state(&mut g, me), (40.0, 100.0, 300.0), "nothing changed");
    g.give_care(me, care(I_RADS, Some((QDOC, 30)))).unwrap();
    assert_eq!(state(&mut g, me), (40.0, 100.0, 0.0));
    g.give_care(me, care(I_HEAL, Some((QDOC, 10)))).unwrap();
    assert_eq!(state(&mut g, me), (0.0, 0.0, 0.0));
    hurt(&mut g, me);
    g.give_care(me, care(I_SELF, None)).unwrap();
    assert_eq!(state(&mut g, me), (0.0, 0.0, 300.0));
    assert_eq!(state(&mut g, far), (40.0, 100.0, 300.0), "the other player as it was");
}
