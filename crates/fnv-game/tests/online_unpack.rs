//! Boxes that turn into what is in them (`fnv_game::online::unpack`, online-server.md
//! §26.261): what the server reads off their scripts, and what the player's game notes.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig};
use fnv_game::online::unpack::contents;
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const ROUNDS: u32 = 0x900;
const CASE: u32 = 0x901;
const CRATE: u32 = 0x902;
/// Opens in GameMode, in OnAdd, two ways, a random count, and stays.
const ROUND_BOX: u32 = 0x910;
const CASE_BOX: u32 = 0x911;
const EITHER_BOX: u32 = 0x912;
const LUCKY_BOX: u32 = 0x913;
const BAG: u32 = 0x914;

fn misc(fid: u32, edid: &str, script: Option<u32>) -> Vec<u8> {
    let mut subs = vec![sub(b"EDID", z(edid)), sub(b"FULL", z(edid))];
    subs.extend(script.map(|s| sub(b"SCRI", s.to_le_bytes().to_vec())));
    subs.push(sub(b"DATA", [10i32.to_le_bytes(), 0f32.to_le_bytes()].concat()));
    record(b"MISC", 0, fid, &subs)
}

/// A script compiled from its source at load (it declares a string variable).
fn source_script(fid: u32, edid: &str, source: &str) -> Vec<u8> {
    let mut subs = unit(0, &script(&[(0, None, Vec::new())]), &[], &[]);
    subs.push(sub(b"SCTX", format!("scn {edid}\nstring_var sText\nshort nOpen\n{source}").into_bytes()));
    record(b"SCPT", 0, fid, &[vec![sub(b"EDID", z(edid))], subs].concat())
}

fn plugin_bytes() -> Vec<u8> {
    let boxes = [
        (ROUND_BOX, "RoundBox", "begin OnAdd player\nset nOpen to 1\nend\nbegin GameMode\nif nOpen == 1\nplayer.AddItem TestRounds 100\nRemoveMe\nendif\nend\n"),
        (CASE_BOX, "CaseBox", "begin OnAdd player\nplayer.AddItem TestCase 25\nRemoveMe\nend\n"),
        (EITHER_BOX, "EitherBox", "begin OnAdd player\nif nOpen == 1\nplayer.AddItem TestCase 25\nelse\nplayer.AddItem TestRounds 5\nendif\nRemoveMe\nend\n"),
        (LUCKY_BOX, "LuckyBox", "begin OnAdd player\nset nOpen to GetRandomPercent\nplayer.AddItem TestRounds nOpen\nRemoveMe\nend\n"),
        (BAG, "Bag", "begin OnAdd\nplayer.AddItem TestRounds 7\nend\n"),
    ];
    let scripts: Vec<u8> = boxes.iter().flat_map(|(f, e, s)| source_script(f + 0x20, &format!("{e}Script"), s)).collect();
    let items: Vec<u8> = [misc(ROUNDS, "TestRounds", None), misc(CASE, "TestCase", None)].into_iter().chain(boxes.iter().map(|(f, e, _)| misc(*f, e, Some(f + 0x20)))).flatten().collect();
    let npc = record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player"))]);
    let cont = record(b"CONT", 0, CRATE, &[sub(b"EDID", z("TestCrate")), sub(b"DATA", vec![0; 5])]);
    [tes4(), top(b"SCPT", &scripts), top(b"NPC_", &npc), top(b"MISC", &items), top(b"CONT", &cont)].concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let plugins = vec![Plugin::parse(&plugin_bytes(), "Boxes.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    Fixture { data, forms, refs }
}

#[test]
fn what_a_box_gives_is_read_off_its_script() {
    let f = fixture();
    let of = |item: u32| contents(&f.data, FormId(item));
    assert_eq!(of(ROUND_BOX), Some(vec![(FormId(ROUNDS), 100)]));
    assert_eq!(of(CASE_BOX), Some(vec![(FormId(CASE), 25)]));
    // Nothing guessed; one that stays, or is no box, gives nothing by being spent.
    for item in [EITHER_BOX, LUCKY_BOX, BAG, ROUNDS] {
        assert_eq!(of(item), None, "{item:#x}");
    }
}

/// Three boxes bought at once all open, and each is noted for the server; not off one.
#[test]
fn every_box_of_several_opens_and_is_noted() {
    let f = fixture();
    let world = World::new(&f.forms, &f.refs, SimConfig::default());
    let mut g = Game::new(&f.data, world, GameConfig { strict: true, ..GameConfig::default() });
    let me = FormId::PLAYER_REF;
    for online in [false, true] {
        (g.is_remote_client, g.online_services) = (online, online);
        let had = g.world.item_count(me, FormId(CASE)).unwrap();
        g.world.add_item(me, FormId(CASE_BOX), 3).unwrap();
        g.items_reached_player(FormId(CASE_BOX), 3);
        assert_eq!(g.world.item_count(me, FormId(CASE_BOX)).unwrap(), 0);
        assert_eq!(g.world.item_count(me, FormId(CASE)).unwrap() - had, 75);
        assert_eq!(g.take_unpacked(), vec![FormId(CASE_BOX); if online { 3 } else { 0 }]);
    }
    // One that stays runs its OnAdd once for the lot, as before.
    g.world.add_item(me, FormId(BAG), 3).unwrap();
    g.items_reached_player(FormId(BAG), 3);
    assert_eq!(g.world.item_count(me, FormId(ROUNDS)).unwrap(), 7);
}
