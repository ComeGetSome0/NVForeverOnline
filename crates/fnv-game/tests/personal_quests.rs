//! Subjects and personal quests (`fnv_game::personal`, docs/design/online-server.md §5.1,
//! §6.2, phase P5b): with a subject, a script's `player` is the subject's actor and a
//! personal quest is the subject's own copy. A synthetic plugin; no game data.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const QUEST: FormId = FormId(0xC20);
const HIDE: FormId = FormId(0xC21);
/// The base of the players' stand-ins.
const STAND_IN: FormId = FormId(0xC22);
const A: FormId = FormId(0xFF00_0000);
const B: FormId = FormId(0xFF00_0001);

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let q = [
        sub(b"EDID", z("OnlinePersonalQuest")),
        sub(b"DATA", [vec![0, 0, 0, 0], 0f32.to_le_bytes().to_vec()].concat()),
        sub(b"INDX", 10i16.to_le_bytes().to_vec()),
        sub(b"QSDT", vec![0]),
        sub(b"INDX", 20i16.to_le_bytes().to_vec()),
        sub(b"QSDT", vec![0]),
    ];
    let hide = [sub(b"EDID", z("OnlineHide")), sub(b"DATA", [5i32.to_le_bytes(), 1f32.to_le_bytes()].concat())];
    let npc = [sub(b"EDID", z("OnlineStandIn")), sub(b"DATA", [100i32.to_le_bytes().to_vec(), vec![5; 7]].concat())];
    let bytes = [tes4(), top(b"MISC", &record(b"MISC", 0, HIDE.0, &hide)), top(b"NPC_", &record(b"NPC_", 0, STAND_IN.0, &npc)), top(b"QUST", &record(b"QUST", 0, QUEST.0, &q))].concat();
    let plugins: &'static [Plugin] = Box::leak(vec![Plugin::parse(&bytes, "OnlinePersonal.esm".into()).unwrap()].into_boxed_slice());
    let lo = Box::leak(Box::new(LoadOrder::new(plugins).unwrap()));
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema: &'static Schema = Box::leak(Box::new(Schema::load_dir(root.join("fnv")).unwrap()));
    let path = root.join("script/functions.json");
    let catalogue: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let forms = FormStore::build(lo, schema);
    let refs = RefTable::build(lo, schema);
    let data = GameData::build(lo, schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    Fixture { data, forms, refs }
}

fn server(f: &Fixture) -> Game<'_> {
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    g.new_game();
    g.online_server = true;
    g.online_actors.insert(A, "A".into());
    g.online_actors.insert(B, "B".into());
    g.set_personal(QUEST);
    g
}

fn query(g: &mut Game, body: &str) -> XVal {
    let source = format!("Begin Function {{ }}\n{body}\nEnd\n");
    g.run_query(&source, RunCtx::default()).unwrap_or_else(|e| panic!("{source}: {e}"))
}

fn stage(g: &mut Game) -> XVal {
    query(g, "SetFunctionValue (GetStage OnlinePersonalQuest)")
}

/// Each player's SetStage and GetStage touch its own copy; the shared copy and the other
/// player's stay as they were.
#[test]
fn a_personal_quest_has_a_copy_per_player() {
    let f = fixture();
    let mut g = server(&f);
    g.with_subject(A, |g| query(g, "SetStage OnlinePersonalQuest 10\nSetFunctionValue 1"));
    g.with_subject(B, |g| query(g, "SetStage OnlinePersonalQuest 20\nSetFunctionValue 1"));
    assert_eq!(g.with_subject(A, stage), XVal::Num(10.0));
    assert_eq!(g.with_subject(B, stage), XVal::Num(20.0));
    assert_eq!(stage(&mut g), XVal::Num(0.0), "the shared copy is untouched");
    assert!(g.personal_copy(A, QUEST).is_some_and(|c| c.state.running && c.state.stages_done.contains(&10) && !c.state.stages_done.contains(&20)));
    assert_eq!(g.personal_owners(), vec![A, B]);
    assert!(g.subject.is_none() && !g.quests.get(&QUEST).is_some_and(|s| s.running));
}

/// With a subject a script's `player` is the subject's actor, in an expression and as a
/// calling reference; without one it is the player.
#[test]
fn with_a_subject_player_is_its_actor() {
    let f = fixture();
    let mut g = server(&f);
    let me = |g: &mut Game| query(g, "ref r\nset r to player\nSetFunctionValue r");
    assert_eq!(g.with_subject(B, me), XVal::Ref(B.0));
    assert_eq!(me(&mut g), XVal::Ref(FormId::PLAYER_REF.0));
    assert_eq!(g.with_subject(A, |g| query(g, "SetFunctionValue (player.GetIsReference player)")), XVal::Num(1.0));
    // Nested for another player: the outer subject is back afterwards.
    let inner = g.with_subject(A, |g| {
        let b = g.with_subject(B, me);
        (b, me(g))
    });
    assert_eq!(inner, (XVal::Ref(B.0), XVal::Ref(A.0)));
}

/// On a server with no player of its own (phase G, `--server`) a script's `player` with
/// no subject names nobody, counted; with a subject it is still the subject's actor.
#[test]
fn with_no_player_of_its_own_player_names_nobody() {
    let f = fixture();
    let mut g = server(&f);
    g.no_player = true;
    let me = |g: &mut Game| query(g, "ref r\nset r to player\nSetFunctionValue r");
    assert_eq!(me(&mut g), XVal::Ref(0));
    assert!(g.player_named_nobody.load(std::sync::atomic::Ordering::Relaxed) >= 1);
    assert_eq!(g.with_subject(B, me), XVal::Ref(B.0));
}

/// Such a server loads the scripts' cells round its players only: none round 0x14's.
#[test]
fn with_no_player_of_its_own_only_the_players_cells_are_loaded() {
    let f = fixture();
    let mut g = server(&f);
    let (start, theirs) = (FormId(0x0001_0001), FormId(0x0001_0002));
    g.player_entered(Some(start));
    assert!(g.loaded_cells.contains(&start));
    g.set_no_player();
    assert!(g.loaded_cells.is_empty(), "{:?}", g.loaded_cells);
    g.set_online_cells([theirs].into());
    assert_eq!(g.loaded_cells.iter().copied().collect::<Vec<_>>(), vec![theirs]);
    g.player_entered(Some(start));
    assert!(!g.loaded_cells.contains(&start));
}

/// What a script run for a subject gives or takes (XP, karma, items) goes to that
/// player's game (`fnv_game::online_fns::PlayerChange`), not to the server's own player;
/// the player's game takes it.
#[test]
fn a_subjects_rewards_go_to_its_player() {
    use fnv_game::online_fns::PlayerChange;
    let f = fixture();
    let mut g = server(&f);
    // The player's stand-in, as the server makes one (any reference with an inventory).
    let a = g.world.place(STAND_IN, None, [0.0; 3], [0.0; 3], 1).unwrap();
    g.online_actors.insert(a, "A".into());
    let xp = g.player.xp;
    g.with_subject(a, |g| query(g, "player.AddItem OnlineHide 3
player.RemoveItem OnlineHide 1
RewardXP 20
RewardKarma 5
SetFunctionValue 1"));
    assert_eq!(g.player.xp, xp, "the server's own player gets nothing");
    let got = g.take_player_changes();
    assert_eq!(got, vec![
        PlayerChange { player: a, item: Some((HIDE, 3)), ..Default::default() },
        PlayerChange { player: a, item: Some((HIDE, -1)), ..Default::default() },
        PlayerChange { player: a, xp: 20.0, ..Default::default() },
        PlayerChange { player: a, karma: 5.0, ..Default::default() },
    ]);
    // The player's own game takes the XP (its items go through the world's AddItem and
    // RemoveItem; this synthetic world's player has no inventory record to hold them).
    let mut mine = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    mine.new_game();
    let before = mine.player.xp;
    for c in got.iter().filter(|c| c.item.is_none()) {
        mine.take_player_change(c).unwrap();
    }
    assert_eq!(mine.player.xp, before + 20.0);
}
