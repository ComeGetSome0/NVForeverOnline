//! An online server's world-event functions (`fnv_game::online_fns`,
//! docs/design/online-server.md §8, phase P3), called from script source as a plugin's
//! script calls them: compiled by NVForever's compiler, called by name. A synthetic
//! plugin with one quest; no game data.

use crate::common::*;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, RunCtx};
use fnv_game::online_fns::OnlineReward;
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

const QUEST: u32 = 0xC10;
const A: FormId = FormId(0xFF00_0000);
const B: FormId = FormId(0xFF00_0001);

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let q = [sub(b"EDID", z("OnlineEventQuest")), sub(b"DATA", [vec![0, 0, 0, 0], 0f32.to_le_bytes().to_vec()].concat())];
    let bytes = [tes4(), top(b"QUST", &record(b"QUST", 0, QUEST, &q))].concat();
    let plugins: &'static [Plugin] = Box::leak(vec![Plugin::parse(&bytes, "OnlineEvents.esm".into()).unwrap()].into_boxed_slice());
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

fn game(f: &Fixture) -> Game<'_> {
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig { strict: true, ..GameConfig::default() });
    g.new_game();
    g
}

fn query(g: &mut Game, body: &str) -> XVal {
    let source = format!("Begin Function {{ }}\n{body}\nEnd\n");
    g.run_query(&source, RunCtx::default()).unwrap_or_else(|e| panic!("{source}: {e}"))
}

fn n(g: &mut Game, body: &str) -> f64 {
    match query(g, &format!("SetFunctionValue {body}")) {
        XVal::Num(x) => x,
        other => panic!("{body}: {other:?}"),
    }
}

/// On a server: the players are its stand-ins, in join order; a script adds one as a
/// participant, rewards the participants (queued for the engine to send, one each) and
/// clears them for the next round.
#[test]
fn a_servers_event_rewards_its_participants_one_each() {
    let f = fixture();
    let mut g = game(&f);
    g.online_server = true;
    g.online_actors.insert(A, "A".into());
    g.online_actors.insert(B, "B".into());
    assert_eq!(n(&mut g, "IsOnlineServer"), 1.0);
    assert_eq!(n(&mut g, "GetPlayerCount"), 2.0);
    assert_eq!(query(&mut g, "ref r\nset r to GetNthPlayer 1\nSetFunctionValue r"), XVal::Ref(B.0));
    assert!(n(&mut g, "GetRealTimeSeconds") > 1.7e9, "seconds since 1970");
    assert_eq!(n(&mut g, "IsPlayer Player"), 0.0, "the server's own player is no player");

    let added = query(&mut g, "ref r\nset r to GetNthPlayer 0\nSetFunctionValue (AddQuestParticipant OnlineEventQuest r)");
    assert_eq!(added, XVal::Num(1.0));
    assert_eq!(n(&mut g, "GetQuestParticipantCount OnlineEventQuest"), 1.0);
    assert_eq!(n(&mut g, "RewardParticipants OnlineEventQuest 100 50"), 1.0);
    assert_eq!(g.take_online_rewards(), vec![OnlineReward { player: A, quest: FormId(QUEST), xp: 100.0, caps: 50, item: None }]);
    assert_eq!(n(&mut g, "ClearQuestParticipants OnlineEventQuest"), 1.0);
    assert_eq!(n(&mut g, "GetQuestParticipantCount OnlineEventQuest"), 0.0);
    assert_eq!(n(&mut g, "RewardParticipants OnlineEventQuest 100 50"), 0.0, "a new round has nobody yet");
}

/// In solo the player is the one player, and its own reward is given at once.
#[test]
fn in_solo_the_player_takes_its_own_reward() {
    let f = fixture();
    let mut g = game(&f);
    assert_eq!(n(&mut g, "IsOnlineServer"), 0.0);
    assert_eq!(n(&mut g, "GetPlayerCount"), 1.0);
    assert_eq!(n(&mut g, "IsPlayer Player"), 1.0);
    let before = g.player.xp;
    assert_eq!(n(&mut g, "AddQuestParticipant OnlineEventQuest Player"), 1.0);
    assert_eq!(n(&mut g, "RewardParticipants OnlineEventQuest 25 0"), 1.0);
    assert!(g.player.xp >= before + 25.0, "{} -> {}", before, g.player.xp);
    assert!(g.take_online_rewards().is_empty());
}
