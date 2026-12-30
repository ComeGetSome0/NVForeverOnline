//! A rigged trap of an online server (`fnv_game::online::rigs`, docs/design/online-server.md
//! §26.306): its script runs on the server for the player whose hand is on it, what it says
//! goes to that player alone, and the button comes back. A synthetic plugin built in memory;
//! no game data.

use crate::common;

use common::*;
use fnv_esm::raw::Subrecord;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::actor_values::{HEALTH, LIMB_CONDITIONS};
use fnv_game::game::{event, Game, GameConfig};
use fnv_game::online::rigs::{Harm, TRAP_QUEST};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const CELL: u32 = 0x200;
const SCRIPT: u32 = 0x901;
const OTHER_SCRIPT: u32 = 0x902;
const TRAP: u32 = 0x920;
const LAMP: u32 = 0x921;
const TRAP_REF: FormId = FormId(0x320);
const LAMP_REF: FormId = FormId(0x321);
const BOX: FormId = FormId(0x940);
const DONE: FormId = FormId(0x941);
const LIMB: u16 = *LIMB_CONDITIONS.start();
const BUTTON: u16 = 1;

const SHOW_MESSAGE: u16 = 0x1059;
const GET_BUTTON: u16 = 0x101F;
const DAMAGE_AV: u16 = 0x1181;
const IS_ACTION_REF: u16 = 0x1069;

fn r(slot: u16) -> Vec<u8> {
    [vec![b'r'], le16(slot)].concat()
}

fn n(v: i32) -> Vec<u8> {
    [vec![b'n'], v.to_le_bytes().to_vec()].concat()
}

fn args(params: &[Vec<u8>]) -> Vec<u8> {
    [le16(params.len() as u16), params.concat()].concat()
}

fn on(slot: u16, op: u16, params: &[Vec<u8>]) -> Vec<u8> {
    [le16(0x1C), le16(slot), st(op, &args(params))].concat()
}

/// `ShowMessage <ref slot>` with no numbers and no duration.
fn show(slot: u16) -> Vec<u8> {
    st(SHOW_MESSAGE, &args(&[[r(slot), le16(0), 0i32.to_le_bytes().to_vec()].concat()]))
}

/// `if button == <v>`, one statement, `endif`.
fn if_button(v: &str, then: &[u8]) -> Vec<u8> {
    if_so(ex(&[var(b's', BUTTON), a(v), a("==")]), then)
}

/// `if <cond>`, one statement, `endif`.
fn if_so(cond: Vec<u8>, then: &[u8]) -> Vec<u8> {
    [st(0x16, &[le16(1), le16(cond.len() as u16), cond].concat()), then.to_vec(), st(0x19, &[])].concat()
}

/// The masters' traps' shape: a box from OnActivate for the player's own hand
/// (`IsActionRef player`), its button read by GameMode. Button 0
/// says it is done, button 1 springs it on the player's health and leg.
fn trap_script(quest: u32) -> Vec<Subrecord> {
    let touch = if_so(ex(&[xcall(IS_ACTION_REF, &args(&[r(4)])), a("1"), a("==")]), &show(1));
    let game_mode = [
        set(var(b's', BUTTON), ex(&[xcall(GET_BUTTON, &args(&[]))])),
        if_button("0", &show(2)),
        if_button("1", &on(4, DAMAGE_AV, &[le16(HEALTH), n(10)])),
        if_button("1", &on(4, DAMAGE_AV, &[le16(LIMB), n(25)])),
    ]
    .concat();
    let body = script(&[(event::ON_ACTIVATE, None, touch), (event::GAME_MODE, None, game_mode)]);
    [vec![sub(b"EDID", z("TrapScript"))], unit(0, &body, &[(u32::from(BUTTON), "button", 1)], &[BOX.0, DONE.0, quest, FormId::PLAYER_REF.0])].concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let qdata = || sub(b"DATA", [vec![0u8, 50, 0, 0], 0f32.to_le_bytes().to_vec()].concat());
    let quest = |id: u32, edid: &str| record(b"QUST", 0, id, &[sub(b"EDID", z(edid)), qdata()]);
    let acti = |id: u32, edid: &str, script: u32| record(b"ACTI", 0, id, &[sub(b"EDID", z(edid)), sub(b"SCRI", script.to_le_bytes().to_vec())]);
    let mesg = |id: FormId, edid: &str, buttons: &[&str]| {
        let mut s = vec![sub(b"EDID", z(edid)), sub(b"DESC", z("words")), sub(b"DNAM", u32::from(!buttons.is_empty()).to_le_bytes().to_vec())];
        s.extend(buttons.iter().map(|b| sub(b"ITXT", z(b))));
        record(b"MESG", 0, id.0, &s)
    };
    let placed = |id: FormId, base: u32| record(b"REFR", 0, id.0, &[sub(b"NAME", base.to_le_bytes().to_vec()), sub(b"DATA", vec![0; 24])]);
    let children = group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 9, &[placed(TRAP_REF, TRAP), placed(LAMP_REF, LAMP)].concat()));
    let cell = [record(b"CELL", 0, CELL, &[sub(b"EDID", z("Shack"))]), children].concat();
    let bytes = [
        tes4(),
        top(b"SCPT", &[record(b"SCPT", 0, SCRIPT, &trap_script(TRAP_QUEST.0)), record(b"SCPT", 0, OTHER_SCRIPT, &trap_script(0x903))].concat()),
        top(b"ACTI", &[acti(TRAP, "Trap", SCRIPT), acti(LAMP, "Lamp", OTHER_SCRIPT)].concat()),
        top(b"NPC_", &record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player"))])),
        top(b"MESG", &[mesg(BOX, "TrapBox", &["Disarm", "Spring", "Leave"]), mesg(DONE, "TrapDone", &[])].concat()),
        top(b"QUST", &[quest(TRAP_QUEST.0, "Traps"), quest(0x903, "Lamps")].concat()),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell))),
    ]
    .concat();
    let plugins = vec![Plugin::parse(&bytes, "Traps.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let schema = Schema::load_dir(root.join("schemas/fnv")).unwrap();
    let p = root.join("schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture) -> Game<'_> {
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    g.new_game();
    g
}

/// A server's game with one player's stand-in in the traps' cell.
fn server(f: &Fixture) -> (Game<'_>, FormId) {
    let mut g = game(f);
    (g.online_server, g.no_player) = (true, true);
    let me = g.world.place(FormId(0x7), Some(FormId(CELL)), [10.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
    g.online_actors.insert(me, "One".into());
    (g, me)
}

#[test]
fn a_rigged_trap_is_known_by_its_script() {
    let f = fixture();
    let g = game(&f);
    assert!(g.is_rigged(TRAP_REF));
    assert!(!g.is_rigged(LAMP_REF), "a box of its own, no trap");
    assert!(!g.is_rigged(FormId(0x999)));
}

/// The box goes to the player who touched it and not to the server's own screen; its button
/// runs the script on, once, and nobody else's.
#[test]
fn a_hand_on_a_trap_is_answered_and_its_button_read() {
    let f = fixture();
    let (mut g, me) = server(&f);
    let said = g.touch_rig(me, TRAP_REF);
    assert_eq!(said.iter().map(|s| (s.message, s.asks)).collect::<Vec<_>>(), vec![(BOX, true)]);
    assert!(g.message_box.is_none(), "the server shows none");
    let said = g.answer_rig(me, TRAP_REF, 0, true).unwrap();
    assert_eq!(said.iter().map(|s| (s.message, s.asks)).collect::<Vec<_>>(), vec![(DONE, false)]);
    assert!(g.answer_rig(me, TRAP_REF, 2, true).unwrap().is_empty(), "left alone");
    assert!(g.rigs.harms.is_empty());
}

/// What the script takes off the player is noted for its game, health and limb; an NPC's is not.
#[test]
fn a_traps_harm_is_noted_for_the_player() {
    let f = fixture();
    let (mut g, me) = server(&f);
    g.answer_rig(me, TRAP_REF, 1, true).unwrap();
    let harm = |av: u16, amount: f64| Harm { player: me, by: TRAP_REF, av, amount };
    assert_eq!(std::mem::take(&mut g.rigs.harms), vec![harm(HEALTH, 10.0), harm(LIMB, 25.0)]);
    let npc = g.world.place(FormId(0x7), Some(FormId(CELL)), [10.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
    g.answer_rig(npc, TRAP_REF, 1, true).unwrap();
    assert!(g.rigs.harms.is_empty());
}

/// The player's game shows the server's box and gives its button back once.
#[test]
fn the_players_game_shows_the_box_and_sends_the_button() {
    let f = fixture();
    let mut g = game(&f);
    g.is_remote_client = true;
    g.rig_says(TRAP_REF, BOX, &[]).unwrap();
    assert!(g.take_rig_asks().is_empty(), "not pressed yet");
    g.message_box.as_mut().unwrap().pressed = Some(1);
    assert_eq!(g.take_rig_asks(), vec![(TRAP_REF, Some(1))]);
    assert!(g.take_rig_asks().is_empty() && g.message_box.is_none());
    // A corner line asks nothing.
    g.rig_says(TRAP_REF, DONE, &[]).unwrap();
    assert!(g.take_rig_asks().is_empty() && g.message_box.is_none());
    assert!(g.rig_says(TRAP_REF, FormId(0x999), &[]).is_err());
}
