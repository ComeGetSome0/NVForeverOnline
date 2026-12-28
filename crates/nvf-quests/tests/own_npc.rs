//! An NPC of the editor's own (docs/design/online-server.md §26.269) in the game's own
//! hands: the plugin written here is loaded over a master built in memory (no game data),
//! the NPC is made at a spot as the server does it, and keeps to its place.

use fnv_ai::{Ai, AiConfig};
use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::ai::AiPhase;
use fnv_game::functions::Ctx;
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_nav::record::{NavMeshRecord, Triangle};
use fnv_nav::{NavGraph, Space};
use fnv_script::vm::{ArgValue, Value};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use nvf_quests::model::{Book, Carried, Lang, Record, Words};
use nvf_quests::plugin;

const RACE: u32 = 0x810;
const COAT: u32 = 0x812;
const HAT: u32 = 0x813;
const PETE: u32 = 0x820;
const YARD: u32 = 0x860;
const SPOT: [f32; 3] = [1000.0, 1000.0, 0.0];

fn sub(sig: &[u8; 4], data: &[u8]) -> Subrecord {
    Subrecord { sig: *sig, data: data.to_vec(), extended: false }
}

fn z(s: &str) -> Vec<u8> {
    [s.as_bytes(), &[0]].concat()
}

fn record(sig: &[u8; 4], form: u32, subs: &[Subrecord]) -> Vec<u8> {
    let body = write_subrecords(subs);
    [&sig[..], &(body.len() as u32).to_le_bytes(), &[0; 4], &form.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &body].concat()
}

fn group(label: [u8; 4], kind: i32, body: &[u8]) -> Vec<u8> {
    [&b"GRUP"[..], &((24 + body.len()) as u32).to_le_bytes(), &label, &kind.to_le_bytes(), &[0; 8], body].concat()
}

/// The master: a race, a coat and a hat, Pete (a woman of level 7 with 90 health and the
/// coat, to tell what is taken of her), and an empty yard.
fn master() -> Vec<u8> {
    let glob = |form, edid: &str, v: f32| record(b"GLOB", form, &[sub(b"EDID", &z(edid)), sub(b"FNAM", b"f"), sub(b"FLTV", &v.to_le_bytes())]);
    let globs = [(0x801, "GameYear", 2281.0), (0x802, "GameMonth", 9.0), (0x803, "GameDay", 19.0), (0x804, "GameHour", 12.0), (0x805, "GameDaysPassed", 5.0), (0x806, "TimeScale", 30.0)].map(|(f, e, v)| glob(f, e, v)).concat();
    let mut acbs = vec![0u8; 24];
    acbs[0] = 1;
    acbs[8] = 7;
    acbs[14] = 100;
    let things = [(COAT, "Coat"), (HAT, "Hat")].map(|(f, e)| record(b"ARMO", f, &[sub(b"EDID", &z(e)), sub(b"FULL", &z(e))])).concat();
    let pete = [
        sub(b"EDID", &z("Pete")),
        sub(b"FULL", &z("Easy Pete")),
        sub(b"ACBS", &acbs),
        sub(b"RNAM", &RACE.to_le_bytes()),
        sub(b"CNTO", &[COAT.to_le_bytes(), 1u32.to_le_bytes()].concat()),
        sub(b"DATA", &[&90i32.to_le_bytes()[..], &[1; 7]].concat()),
    ];
    let people = [record(b"NPC_", 7, &[sub(b"EDID", &z("Player"))]), record(b"NPC_", PETE, &pete)].concat();
    let cell = [record(b"CELL", YARD, &[sub(b"EDID", &z("Yard")), sub(b"DATA", &[1])]), group(YARD.to_le_bytes(), 6, &group(YARD.to_le_bytes(), 9, &[]))].concat();
    let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x900u32.to_le_bytes()].concat();
    [
        record(b"TES4", 0, &[sub(b"HEDR", &hedr)]),
        group(*b"GLOB", 0, &globs),
        group(*b"RACE", 0, &record(b"RACE", RACE, &[sub(b"EDID", &z("Folk"))])),
        group(*b"ARMO", 0, &things),
        group(*b"NPC_", 0, &people),
        group(*b"CELL", 0, &group([0; 4], 2, &group([0; 4], 3, &cell))),
    ]
    .concat()
}

/// The yard's floor: 20 by 20 squares of 100.
fn floor() -> NavGraph {
    const N: usize = 20;
    let at = |i: usize, j: usize| (j * (N + 1) + i) as u16;
    let vertices = (0..=N).flat_map(|j| (0..=N).map(move |i| [i as f32 * 100.0, j as f32 * 100.0, 0.0])).collect();
    let tri = |i: isize, j: isize, h: isize| if (0..N as isize).contains(&i) && (0..N as isize).contains(&j) { ((j * N as isize + i) * 2 + h) as i16 } else { -1 };
    let mut triangles = Vec::new();
    for j in 0..N {
        for i in 0..N {
            let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1));
            let (i, j) = (i as isize, j as isize);
            triangles.push(Triangle { v: [a, b, c], edges: [tri(i, j - 1, 1), tri(i + 1, j, 1), tri(i, j, 1)], flags: 0, cover: 0 });
            triangles.push(Triangle { v: [a, c, d], edges: [tri(i, j, 0), tri(i, j + 1, 0), tri(i - 1, j, 0)], flags: 0, cover: 0 });
        }
    }
    let mesh = NavMeshRecord { form_id: 1, vertices, triangles, ..Default::default() };
    NavGraph::assemble(&[(&mesh, Some(YARD), Some(Space::Interior(YARD)))])
}

/// A script function asked of `on`.
fn call(g: &mut Game, on: FormId, name: &str, args: &[ArgValue]) -> f64 {
    let ctx = Ctx { unit: "test".into(), opcode: g.data.table.by_name(name).unwrap(), on: Some(on), self_ref: None, action_ref: None, quest: None, inst: None, in_condition: false };
    match g.call_function(&ctx, args) {
        Value::Num(x) => x,
        Value::Ref(f) => f as f64,
    }
}

#[test]
fn it_is_made_as_it_was_told_and_keeps_to_its_place() {
    let mut book = Book::default();
    let like = || Record { edid: "Pete".into(), plugin: "FalloutNV.esm".into(), form: PETE };
    let guard = book.new_npc(like(), Words::new("Ivan", ""));
    let walker = book.new_npc(like(), Words::new("Anna", ""));
    let b = book.npcs.get_mut(&walker).unwrap().body.as_mut().unwrap();
    b.items = vec![Carried { edid: "Hat".into(), plugin: "FalloutNV.esm".into(), form: HAT, count: 3 }];
    (b.wander, b.mortal, b.coward) = (300, true, true);
    let esp = plugin::write(&book, Lang::En, &["FalloutNV.esm".into()]).unwrap().unwrap();
    let plugins = [Plugin::parse(&master(), "FalloutNV.esm".into()).unwrap(), Plugin::parse(&esp, plugin::NAME.into()).unwrap()];

    let schemas = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(schemas.join("fnv")).unwrap();
    let functions = schemas.join("script/functions.json");
    let json = serde_json::from_str(&std::fs::read_to_string(&functions).unwrap()).unwrap();
    let lo = LoadOrder::new(&plugins).unwrap();
    let (forms, refs) = (FormStore::build(&lo, &schema), RefTable::build(&lo, &schema));
    let data = GameData::build(&lo, &schema, FunctionTable::load(&functions).unwrap(), &json, &refs);
    let world = World::new(&forms, &refs, SimConfig::default());
    let mut game = Game::new(&data, world, GameConfig { strict: true, frame_seconds: 0.5, package_interval: Some(10.0), ..Default::default() });
    let mut ai = Ai::new(AiConfig { walk_speed: 100.0, run_speed: 400.0, ..Default::default() });
    let nav = floor();

    // As `nvf.world.spawn` makes one: by its Editor ID, at a point's spot.
    let mut make = |game: &mut Game, key: &str| {
        let base = data.by_edid(&book.npcs[key].npc).expect("the server knows it by its Editor ID");
        assert_eq!(base.0, 1 << 24 | book.npcs[key].npc_form);
        let from = game.world.next_created();
        game.place_at_spot(base, 1, FormId(YARD), SPOT, [0.0, 0.0, 1.0]).unwrap();
        let made = game.world.created().map(|(id, _)| id).find(|id| id.0 >= from).unwrap();
        ai.add(game, made).unwrap();
        made
    };
    let (ivan, anna) = (make(&mut game, &guard), make(&mut game, &walker));
    // The name and how it dies are its own; sex, health and level are Pete's.
    for (who, name, essential) in [(ivan, "Ivan", true), (anna, "Anna", false)] {
        let base = game.world.peek(who).unwrap().base;
        assert_eq!(data.full_names.get(&base).map(String::as_str), Some(name));
        assert_eq!(game.actor_level(who), 7.0);
        assert_eq!(call(&mut game, who, "IsEssential", &[]) != 0.0, essential);
        assert_eq!(game.max_health(who), 90.0);
    }
    // Ivan has Pete's coat; Anna her own hats, and no coat.
    let mut has = |who, item: u32| call(&mut game, who, "GetItemCount", &[ArgValue::Value(Value::Ref(item))]);
    assert_eq!((has(ivan, COAT), has(ivan, HAT), has(anna, COAT), has(anna, HAT)), (1.0, 0.0, 0.0, 3.0));

    // Moved off, Ivan walks back and stays; Anna goes about, and no further than told.
    game.world.get(ivan).unwrap().pos = [1600.0, 400.0, 0.0];
    let far = |ai: &Ai, who| {
        let f = ai.agents[&who].walker.feet;
        (f[0] - SPOT[0]).hypot(f[1] - SPOT[1])
    };
    let (mut widest, mut last) = (0f32, 0f32);
    for step in 0..600 {
        game.tick();
        ai.update(&mut game, &nav, 0.5);
        widest = widest.max(far(&ai, anna));
        if step > 200 {
            last = last.max(far(&ai, ivan));
        }
    }
    assert!(last < 40.0, "Ivan is {last} from his place");
    assert!((20.0..=340.0).contains(&widest), "Anna went {widest} from hers");

    // A route (§26.280): the server moves the place its package is near to, and it walks there
    // and stands; its level and health are what the server says.
    let post = [400.0, 1500.0, 0.0];
    game.world.get(ivan).unwrap().made_at = Some((Some(FormId(YARD)), post));
    let e = game.extra.entry(ivan).or_default();
    (e.ai_reset, e.level, e.full_health) = (true, Some(12), Some(400.0));
    assert_eq!((game.actor_level(ivan), game.max_health(ivan)), (12.0, 400.0));
    let mut walked = false;
    for _ in 0..200 {
        game.tick();
        ai.update(&mut game, &nav, 0.5);
        walked |= game.extra[&ivan].ai_phase == Some(AiPhase::Travelling);
    }
    let f = ai.agents[&ivan].walker.feet;
    assert!((f[0] - post[0]).hypot(f[1] - post[1]) < 40.0, "Ivan is at {f:?}");
    assert!(walked && game.extra[&ivan].ai_phase == Some(AiPhase::There));
}
