//! Devices that take the player somewhere a moment after it used them
//! (`fnv_game::online::trips`, online-server.md §26.304): in a guest's game their scripts go on
//! once its player used them, and only then; the world's story does not.

use crate::common;

use common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{ActMode, Game, GameConfig, InstKey, MessageBox};
use fnv_game::online::trips::TRIP_RUN;
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const CAVE: u32 = 0x200;
const VAULT: u32 = 0x201;
const PANEL: u32 = 0x900;
const LIFT: u32 = 0x901;
const LAUNCH: u32 = 0x902;
const GEAR: u32 = 0x903;
const PANEL_REF: u32 = 0x300;
const LIFT_REF: u32 = 0x301;
const LAUNCH_REF: u32 = 0x302;
const GEAR_REF: u32 = 0x303;
const INNER_REF: u32 = 0x304;
const HATCH_PANEL_REF: u32 = 0x305;
const HATCH_REF: u32 = 0x306;

fn source_script(fid: u32, edid: &str, source: &str) -> Vec<u8> {
    let mut subs = unit(0, &script(&[(0, None, Vec::new())]), &[], &[]);
    subs.push(sub(b"SCTX", format!("scn {edid}\nstring_var sText\nshort nMode\nref myLink\n{source}").into_bytes()));
    record(b"SCPT", 0, fid, &[vec![sub(b"EDID", z(edid))], subs].concat())
}

fn placed(id: u32, edid: &str, base: u32, more: Vec<fnv_esm::raw::Subrecord>) -> Vec<u8> {
    let subs = [vec![sub(b"EDID", z(edid)), sub(b"NAME", base.to_le_bytes().to_vec())], more, vec![sub(b"DATA", vec![0; 24])]].concat();
    record(b"REFR", 0x400, id, &subs)
}

fn cell(id: u32, edid: &str, refs: &[u8]) -> Vec<u8> {
    let children = group(id.to_le_bytes(), 6, &group(id.to_le_bytes(), 8, refs));
    [record(b"CELL", 0, id, &[sub(b"EDID", z(edid)), sub(b"DATA", vec![1])]), children].concat()
}

fn plugin_bytes() -> Vec<u8> {
    let used = "begin OnActivate\nset nMode to 1\nend\n";
    let scripts = [
        source_script(PANEL + 0x20, "PanelScript", &format!("{used}begin GameMode\nif nMode == 1\nset nMode to 2\nset myLink to GetLinkedRef\nmyLink.Activate player\nendif\nend\n")),
        source_script(LIFT + 0x20, "LiftScript", &format!("{used}begin GameMode\nif nMode == 1\nset nMode to 2\nplayer.MoveTo InnerREF\nendif\nend\n")),
        source_script(LAUNCH + 0x20, "LaunchScript", &format!("{used}begin GameMode\nif nMode == 1\nset nMode to 2\nLaunchREF.KillActor\nplayer.MoveTo InnerREF\nendif\nend\n")),
    ]
    .concat();
    let base = |sig: &[u8; 4], id: u32, edid: &str, script: bool| {
        let mut s = vec![sub(b"EDID", z(edid)), sub(b"FULL", z(edid))];
        if script {
            s.push(sub(b"SCRI", (id + 0x20).to_le_bytes().to_vec()));
        }
        record(sig, 0, id, &s)
    };
    let link = |to: u32| vec![sub(b"XLKR", to.to_le_bytes().to_vec())];
    let leads = |to: u32| vec![sub(b"XTEL", [to.to_le_bytes().to_vec(), vec![0; 28]].concat())];
    let cave = [
        placed(PANEL_REF, "PanelREF", PANEL, link(GEAR_REF)),
        placed(LIFT_REF, "LiftREF", LIFT, vec![]),
        placed(LAUNCH_REF, "LaunchREF", LAUNCH, vec![]),
        placed(GEAR_REF, "GearREF", GEAR, leads(INNER_REF)),
        placed(HATCH_PANEL_REF, "HatchPanelREF", PANEL, link(HATCH_REF)),
        placed(HATCH_REF, "HatchREF", GEAR, vec![]),
    ]
    .concat();
    let cells = [cell(CAVE, "Cave", &cave), cell(VAULT, "Vault", &placed(INNER_REF, "InnerREF", GEAR, leads(GEAR_REF)))].concat();
    [
        tes4(),
        top(b"SCPT", &scripts),
        top(b"ACTI", &[base(b"ACTI", PANEL, "Panel", true), base(b"ACTI", LIFT, "Lift", true), base(b"ACTI", LAUNCH, "Launch", true)].concat()),
        top(b"DOOR", &base(b"DOOR", GEAR, "Gear", false)),
        top(b"NPC_", &record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player"))])),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cells))),
    ]
    .concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let plugins = vec![Plugin::parse(&plugin_bytes(), "Trips.esm".into()).unwrap()];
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

/// A guest's game with its player in the cave.
fn guest(f: &Fixture) -> Game<'_> {
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    g.new_game();
    (g.is_remote_client, g.world_logic_off, g.story_plugins) = (true, true, vec![0]);
    g.world.get(FormId::PLAYER_REF).unwrap().cell = Some(FormId(CAVE));
    g.player_entered(Some(FormId(CAVE)));
    g
}

fn uses(g: &mut Game, r: u32) {
    g.activate(FormId::PLAYER_REF, FormId(r), ActMode::Hand).unwrap();
    for _ in 0..3 {
        g.tick();
    }
}

fn at(g: &Game) -> Option<FormId> {
    g.world.peek(FormId::PLAYER_REF).unwrap().cell
}

#[test]
fn a_panel_and_a_lift_take_a_guest_through() {
    let f = fixture();
    for r in [PANEL_REF, LIFT_REF] {
        let mut g = guest(&f);
        assert!(g.trip_elsewhere(FormId(r)));
        g.tick();
        assert_eq!(at(&g), Some(FormId(CAVE)), "nothing before it is used");
        uses(&mut g, r);
        assert_eq!(at(&g), Some(FormId(VAULT)), "{r:#x}");
    }
}

/// A gear door in place opens, and is noted once for the server.
#[test]
fn a_panel_of_a_door_in_place_opens_it_and_the_server_is_told() {
    let f = fixture();
    let mut g = guest(&f);
    assert!(!g.trip_elsewhere(FormId(HATCH_PANEL_REF)));
    uses(&mut g, HATCH_PANEL_REF);
    assert_eq!(at(&g), Some(FormId(CAVE)));
    assert!(g.world.peek(FormId(HATCH_REF)).unwrap().open);
    assert_eq!(g.take_trip_doors(), vec![FormId(HATCH_REF)]);
    assert!(g.take_trip_doors().is_empty());
}

/// One that kills someone (or moves a quest on) is the server's story.
#[test]
fn the_worlds_story_does_not_run_in_a_guests_game() {
    let f = fixture();
    let mut g = guest(&f);
    assert!(!g.trip_elsewhere(FormId(LAUNCH_REF)));
    uses(&mut g, LAUNCH_REF);
    assert_eq!(at(&g), Some(FormId(CAVE)));
    assert!(g.guest_own_refs.is_empty());
}

/// Its time runs out, but not while its list is unanswered.
#[test]
fn a_lift_waits_for_the_answer_to_its_list() {
    let f = fixture();
    let mut g = guest(&f);
    let lift = FormId(LIFT_REF);
    g.guest_own_refs.insert(lift, TRIP_RUN);
    let owner = Some(MessageBox::owner_of(Some(InstKey::Ref { reference: lift }), ""));
    g.message_box = Some(MessageBox { message: FormId(0), buttons: 2, pressed: None, owner, hidden: Vec::new() });
    g.no_pause = true;
    let ticks = (f64::from(TRIP_RUN) / g.cfg.frame_seconds) as usize + 60;
    for _ in 0..ticks {
        g.tick();
    }
    assert!(g.guest_own_refs.contains_key(&lift));
    g.message_box = None;
    for _ in 0..ticks {
        g.tick();
    }
    assert!(g.guest_own_refs.is_empty());
}
