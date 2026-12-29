//! What an online guest may say (`fnv_game::Game::guest_lines`): the lines that trade, deal
//! Caravan or exchange a casino's chips, the lines leading to them, and Goodbye. A
//! synthetic plugin built in memory; no game data.

use crate::common;

use common::*;
use fnv_esm::raw::Subrecord;
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::data::{info_flag, topic_type};
use fnv_game::game::{Game, GameConfig};
use fnv_game::GameData;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::Value as Json;

const CASH: u32 = 0x700;
const CHIP: u32 = 0x701;
/// A body suit, as a DLC's story puts on the Courier (the Sierra Madre jumpsuit).
const SUIT: u32 = 0x702;
const QC: u32 = 0x900;
const CASHIER: u32 = 0x920;
const CASHIER_REF: u32 = 0x320;
const CELL: u32 = 0x200;
const GREETING: u32 = 0x930;
const GOODBYE: u32 = 0x931;
const T_BUY: u32 = 0x932;
const T_CASH_IN: u32 = 0x933;
const T_STORY: u32 = 0x934;
const T_FREE: u32 = 0x935;
const T_MENU: u32 = 0x936;
const I_HELLO: u32 = 0xA01;
const I_BYE: u32 = 0xA02;
const I_BUY: u32 = 0xA03;
const I_CASH_IN: u32 = 0xA04;
const I_STORY: u32 = 0xA05;
const I_FREE: u32 = 0xA06;
const I_MENU: u32 = 0xA07;

const ADD_ITEM: u16 = 0x1002;
const REMOVE_ITEM: u16 = 0x1052;

fn u32b(v: u32) -> Vec<u8> {
    v.to_le_bytes().to_vec()
}

/// `player.<op> <ref slot> <count>`: the player is SCRO 1.
fn item_call(op: u16, item_slot: u16, count: i32) -> Vec<u8> {
    let params = [le16(2), vec![b'r'], le16(item_slot), vec![b'n'], count.to_le_bytes().to_vec()].concat();
    [le16(0x1C), le16(1), st(op, &params)].concat()
}

/// A result script of item calls: (opcode, item, count); SCRO 1 the player, then the items.
fn result(calls: &[(u16, u32, i32)]) -> Vec<Subrecord> {
    result_naming(calls, &[])
}

/// As [`result`], with more forms in the reference list after the items (a quest the
/// script names, as a StartQuest or SetStage call would).
fn result_naming(calls: &[(u16, u32, i32)], named: &[u32]) -> Vec<Subrecord> {
    let mut refs = vec![FormId::PLAYER_REF.0];
    let mut body = Vec::new();
    for &(op, item, count) in calls {
        let slot = match refs.iter().position(|r| *r == item) {
            Some(i) => i + 1,
            None => {
                refs.push(item);
                refs.len()
            }
        };
        body.extend(item_call(op, slot as u16, count));
    }
    refs.extend(named.iter().filter(|n| !refs.contains(n)).copied().collect::<Vec<_>>());
    unit(0, &body, &[], &refs)
}

fn info(id: u32, flags: u16, text: &str, choices: &[u32], end: &[(u16, u32, i32)]) -> Vec<u8> {
    info_naming(id, flags, text, choices, end, &[])
}

/// As [`info`], its end script naming the forms `named` too.
fn info_naming(id: u32, flags: u16, text: &str, choices: &[u32], end: &[(u16, u32, i32)], named: &[u32]) -> Vec<u8> {
    let trdt = [u32b(0), u32b(50), vec![0; 4], vec![1, 0, 0, 0], u32b(0), vec![0; 4]].concat();
    let mut s = vec![sub(b"DATA", vec![0, 0, flags as u8, (flags >> 8) as u8]), sub(b"QSTI", u32b(QC))];
    s.extend([sub(b"TRDT", trdt), sub(b"NAM1", z(text)), sub(b"NAM2", z("")), sub(b"NAM3", z(""))]);
    s.extend(choices.iter().map(|t| sub(b"TCLT", u32b(*t))));
    s.extend(result(&[]));
    s.push(sub(b"NEXT", vec![]));
    s.extend(result_naming(end, named));
    s.push(sub(b"ANAM", u32b(CASHIER)));
    record(b"INFO", 0, id, &s)
}

fn topic(id: u32, edid: &str, ty: u8, flags: u8, lines: Vec<u8>) -> Vec<u8> {
    let s = [sub(b"EDID", z(edid)), sub(b"FULL", z(edid)), sub(b"PNAM", 50f32.to_le_bytes().to_vec()), sub(b"DATA", vec![ty, flags])];
    [record(b"DIAL", 0, id, &s), group(id.to_le_bytes(), 7, &lines)].concat()
}

fn plugin_bytes() -> Vec<u8> {
    plugin_bytes_as(false)
}

/// `vendor`: the greeting offers the exchange (`T_BUY`) as its choice, and no exchange
/// topic is top-level, as Genaro's barter is reached only from his greeting [observed:
/// FalloutNV.esm INFO 0012936A].
fn plugin_bytes_as(vendor: bool) -> Vec<u8> {
    plugin_bytes_quest(vendor, "QCashier")
}

/// As [`plugin_bytes_as`], the lines' quest named `quest` (a story quest's Editor ID makes
/// the cashier a story NPC, `Game::story_npc`).
fn plugin_bytes_quest(vendor: bool, quest: &str) -> Vec<u8> {
    plugin_bytes_starting(vendor, quest, None)
}

/// A second quest (Editor ID `starts`) that the story line's end script names, as Jed's
/// greeting at Zion starts NVDLC02MQ01 from a line of NVDLC02DialogueCaravanMaster
/// [observed: HonestHearts.esm INFO 0x0100F195].
const QS: u32 = 0x901;

fn plugin_bytes_starting(vendor: bool, quest: &str, starts: Option<&str>) -> Vec<u8> {
    plugin_bytes_full(vendor, false, quest, starts)
}

/// `both`, with `vendor`: the greeting offers the exchange as its choice, and the cash-in
/// and menu topics are top-level too, as a mod casino's cashier in the game's cashier
/// faction gets the vanilla cashiers' top-level exchange topics [observed: Long15Reloaded.esm
/// NPC_ 060045E7 in VCasinoCashierDialogueFaction 001584D7].
fn plugin_bytes_full(vendor: bool, both: bool, quest: &str, starts: Option<&str>) -> Vec<u8> {
    let misc = record(b"MISC", 0, CASH, &[sub(b"EDID", z("TestCash")), sub(b"DATA", [1i32.to_le_bytes(), 0f32.to_le_bytes()].concat())]);
    let chip = record(b"CHIP", 0, CHIP, &[sub(b"EDID", z("TestChip"))]);
    let suit = record(b"ARMO", 0, SUIT, &[sub(b"EDID", z("TestSuit")), sub(b"BMDT", [u32s(&[1 << 2]), vec![0; 4]].concat()), sub(b"DATA", [u32s(&[1, 100]), 1f32.to_le_bytes().to_vec()].concat())]);
    let qust = |id: u32, edid: &str| record(b"QUST", 0, id, &[sub(b"EDID", z(edid)), sub(b"DATA", [vec![1u8, 50, 0, 0], 0f32.to_le_bytes().to_vec()].concat())]);
    let mut quest = qust(QC, quest);
    if let Some(e) = starts {
        quest.extend(qust(QS, e));
    }
    let story_named: &[u32] = if starts.is_some() { &[QS] } else { &[] };
    // The player's base form (0x7), whose reference carries the player's inventory.
    let npc = [record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player"))]), record(b"NPC_", 0, CASHIER, &[sub(b"EDID", z("Cashier"))])].concat();
    let top_level = 2u8;
    let exchange_level = if vendor && !both { 0 } else { top_level };
    let hello_choices: &[u32] = if vendor { &[T_BUY] } else { &[] };
    let dial = [
        // A greeting without choices: the conversation lists the top-level topics, as at
        // most casinos' cashiers [observed: FalloutNV.esm vDialogueCasinoCashier].
        topic(GREETING, "GREETING", topic_type::TOPIC, 0, info(I_HELLO, 0, "Welcome", hello_choices, &[])),
        topic(GOODBYE, "GOODBYE", topic_type::CONVERSATION, 0, info(I_BYE, info_flag::GOODBYE, "Enjoy your stay", &[], &[])),
        // Chips for cash, and cash for chips: the exchange.
        topic(T_BUY, "TestBuy", topic_type::TOPIC, 0, info(I_BUY, 0, "Here are your chips", &[], &[(REMOVE_ITEM, CASH, 10), (ADD_ITEM, CHIP, 10)])),
        topic(T_CASH_IN, "TestCashIn", topic_type::TOPIC, exchange_level, info(I_CASH_IN, 0, "Here is your money", &[], &[(REMOVE_ITEM, CHIP, 4), (ADD_ITEM, CASH, 4)])),
        // A line that leads to the exchange: the guest gets it too.
        topic(T_MENU, "TestMenu", topic_type::TOPIC, exchange_level, info(I_MENU, 0, "How many chips?", &[T_BUY], &[])),
        // A quest line, and a line that only hands chips out (a comp, not an exchange).
        topic(T_STORY, "TestStory", topic_type::TOPIC, top_level, info_naming(I_STORY, 0, "About the boss", &[], &[(ADD_ITEM, CHIP, 1)], story_named)),
        topic(T_FREE, "TestFree", topic_type::TOPIC, top_level, info(I_FREE, 0, "On the house", &[], &[(ADD_ITEM, CHIP, 50)])),
    ]
    .concat();
    let placed = record(b"ACHR", 0, CASHIER_REF, &[sub(b"EDID", z("CashierREF")), sub(b"NAME", u32b(CASHIER)), sub(b"DATA", vec![0; 24])]);
    let cell = record(b"CELL", 0, CELL, &[sub(b"EDID", z("CasinoCell"))]);
    let children = group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 9, &placed));
    [
        tes4(),
        top(b"MISC", &misc),
        top(b"CHIP", &chip),
        top(b"ARMO", &suit),
        top(b"NPC_", &npc),
        top(b"QUST", &quest),
        top(b"DIAL", &dial),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, children].concat()))),
    ]
    .concat()
}

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    fixture_of(plugin_bytes())
}

fn fixture_of(bytes: Vec<u8>) -> Fixture {
    fixture_of_all(&[("Casino.esm", bytes)])
}

fn fixture_of_all(files: &[(&str, Vec<u8>)]) -> Fixture {
    let plugins: Vec<Plugin> = files.iter().map(|(name, bytes)| Plugin::parse(bytes, (*name).into()).unwrap()).collect();
    let lo = LoadOrder::new(&plugins).unwrap();
    let schema = Schema::load_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/fnv")).unwrap();
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
    let j: Json = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
    let table = FunctionTable::load(&p).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, table, &j, &refs);
    assert!(data.issues.is_empty(), "{:?}", data.issues);
    Fixture { data, forms, refs }
}

fn game(f: &Fixture, guest: bool) -> Game<'_> {
    let world = World::new(&f.forms, &f.refs, SimConfig::default());
    let mut g = Game::new(&f.data, world, GameConfig { strict: true, ..GameConfig::default() });
    g.new_game();
    g.is_remote_client = guest;
    g
}

/// Frames until the actor has finished speaking (choices offered or conversation over).
fn listen(g: &mut Game) {
    for _ in 0..20_000 {
        if g.dialogue.as_ref().is_none_or(|c| !c.choices.is_empty()) {
            return;
        }
        g.tick();
    }
    panic!("the actor never stopped speaking");
}

fn offered(g: &Game) -> Vec<u32> {
    g.dialogue_choices().iter().map(|c| c.info.0).collect()
}

fn pick(g: &mut Game, info: u32) {
    let i = g.dialogue_choices().iter().position(|c| c.info.0 == info).unwrap_or_else(|| panic!("0x{info:X} is not offered: {:X?}", offered(g)));
    g.choose(i).unwrap();
    listen(g);
}

fn count(g: &mut Game, item: u32) -> i32 {
    g.world.item_count(FormId::PLAYER_REF, FormId(item)).unwrap()
}

#[test]
fn the_guest_lines_are_the_cashiers_exchange_and_what_leads_to_it() {
    let f = fixture();
    let g = game(&f, true);
    let lines: Vec<u32> = g.guest_lines().iter().map(|i| i.0).collect();
    assert_eq!(lines, vec![I_BUY, I_CASH_IN, I_MENU]);
}

/// A guest gets the cashier's exchange (both ways, and the line leading to it) and
/// Goodbye, not the quest line nor the free chips; a player alone gets every line.
#[test]
fn a_guest_gets_the_cashiers_exchange_lines_and_goodbye_only() {
    let f = fixture();
    let cashier = FormId(CASHIER_REF);
    let mut solo = game(&f, false);
    solo.start_dialogue(cashier, None).unwrap();
    listen(&mut solo);
    let all = offered(&solo);
    assert!(all.contains(&I_STORY) && all.contains(&I_FREE), "{all:X?}");

    let mut g = game(&f, true);
    assert!(g.guest_can_talk(cashier));
    g.start_dialogue(cashier, None).unwrap();
    listen(&mut g);
    let mut got = offered(&g);
    got.sort();
    assert_eq!(got, vec![I_BYE, I_CASH_IN, I_MENU]);
    // The menu line leads on to the exchange.
    pick(&mut g, I_MENU);
    assert!(offered(&g).contains(&I_BUY), "{:X?}", offered(&g));
}

/// A player of an online server (`Game::online_services`): the cashier's quest is barred
/// there and does not run, yet its exchange lines are offered; the story line is not.
/// Without the switch (an online guest whose host's quest stopped) they are not.
#[test]
fn an_online_servers_player_trades_though_the_quest_does_not_run() {
    let f = fixture();
    let cashier = FormId(CASHIER_REF);
    let mut g = game(&f, true);
    g.stop_quest(FormId(QC));
    g.online_services = true;
    // The cashier is a master's (load-order index 0): talked to here, not on the server
    // (`fnv_game::remote_talk`).
    g.story_plugins = vec![0];
    g.start_dialogue(cashier, None).unwrap();
    listen(&mut g);
    let got = offered(&g);
    assert!(got.contains(&I_CASH_IN) && got.contains(&I_MENU), "{got:X?}");
    assert!(!got.contains(&I_STORY) && !got.contains(&I_FREE), "{got:X?}");

    let mut co = game(&f, true);
    co.stop_quest(FormId(QC));
    if co.start_dialogue(cashier, None).is_ok() {
        listen(&mut co);
        let got = offered(&co);
        assert!(!got.contains(&I_CASH_IN) && !got.contains(&I_MENU), "{got:X?}");
    }
}

/// An online server's own topics and lines (`fnv_game::served_talk`): its greeting comes
/// before the plugin's, its player reads the words though its data has none of them, and
/// another list of them ends the talk that offers what is no more.
#[test]
fn a_served_line_is_said_there_and_read_here() {
    use fnv_game::remote_talk::{TalkOut, TalkView};
    use fnv_game::served_talk::{Line, ServedTalk, Topic, FIRST};
    let f = fixture();
    let cashier = FormId(CASHIER_REF);
    let id = |n: u32| FormId(FIRST + n);
    let line = |n, says: &[&str], offers: &[u32], leaves| Line { id: id(n), speaker: FormId(CASHIER), says: says.iter().map(|s| s.to_string()).collect(), offers: offers.iter().map(|o| id(*o)).collect(), leaves, acts: false };
    let mut server = game(&f, false);
    server.online_server = true;
    let me = server.world.place(FormId(CASHIER), Some(FormId(CELL)), [100.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
    server.online_actors.insert(me, "Me".into());
    let work = |answer: &str| Topic { id: id(1), edid: "MPE_work_Offer".into(), say: "Есть работа?".into(), line: line(2, &[answer, "Two."], &[1], false) };
    let talk = |topics: &[Topic]| ServedTalk::new(server.data, &[line(0, &["Hello there."], &[1], false)], topics, "None.esp");
    let (first, second, none) = (talk(&[work("One.")]), talk(&[work("Another.")]), talk(&[]));
    assert_eq!(server.set_served_talk(first), 0);
    assert_eq!((server.served_topic("mpe_WORK_offer"), server.served_edid(id(1)), server.served_speakers()), (Some(id(1)), Some("MPE_work_Offer"), vec![FormId(CASHIER)]));
    let mut client = game(&f, true);
    client.online_services = true;
    client.story_plugins = vec![0];
    // The cashier is a master's here: only the server's word sends the talk there.
    assert!(!client.talks_on_server(cashier));
    client.online_talkers.insert(FormId(CASHIER));
    assert!(client.talks_on_server(cashier));
    // The view goes over the wire as JSON.
    let show = |server: &Game, client: &mut Game| {
        let v = server.talk_view(me).map(|v| serde_json::from_slice::<TalkView>(&serde_json::to_vec(&v).unwrap()).unwrap());
        client.apply_remote_talk(v);
    };
    let text = |g: &Game| {
        let l = g.dialogue.as_ref()?.line.clone()?;
        Some(g.dialogue_view().info(&l.info)?.responses[l.response].text.clone())
    };
    server.run_remote_talk(me, TalkOut::Start(cashier)).unwrap();
    show(&server, &mut client);
    assert_eq!(text(&client).as_deref(), Some("Hello there."), "before the plugin's greeting");
    let choices = |server: &mut Game| {
        for _ in 0..20_000 {
            if server.talk_view(me).is_none_or(|v| !v.talk.choices.is_empty()) {
                break;
            }
            server.tick();
        }
    };
    choices(&mut server);
    show(&server, &mut client);
    let i = client.dialogue_choices().iter().position(|c| c.topic == id(1)).expect("offered");
    assert_eq!(client.shown_choice_text(&client.dialogue_choices()[i]), "Есть работа?");
    // The line changes while the list is up: the next word is the new one.
    assert_eq!(server.set_served_talk(second), 0);
    server.run_remote_talk(me, TalkOut::Choose(i)).unwrap();
    show(&server, &mut client);
    assert_eq!(text(&client).as_deref(), Some("Another."));
    choices(&mut server);
    assert!(server.talk_view(me).is_some_and(|v| v.talk.choices.iter().any(|c| c.topic == id(1) && !c.darkened)));
    // What it offers is no more: the talk is over, and its words are gone here too.
    assert_eq!(server.set_served_talk(none), 1);
    show(&server, &mut client);
    assert!(server.talk_view(me).is_none() && client.dialogue.is_none() && client.dialogue_view().topic(&id(1)).is_none());
}

/// A server's line that ends the talk and does something is no goodbye of the list: the
/// game's own is offered beside it, for Tab. One that only takes leave stands in for it.
#[test]
fn a_served_line_that_does_something_is_no_way_out() {
    use fnv_game::served_talk::{Line, ServedTalk, Topic, FIRST};
    let f = fixture();
    let id = |n: u32| FormId(FIRST + n);
    for acts in [true, false] {
        let line = |n, offers: Vec<FormId>, leaves| Line { id: id(n), speaker: FormId(CASHIER), says: vec!["Well.".into()], offers, leaves, acts: leaves && acts };
        let mut g = game(&f, false);
        g.online_server = true;
        let me = g.world.place(FormId(CASHIER), Some(FormId(CELL)), [100.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
        g.online_actors.insert(me, "Me".into());
        let work = Topic { id: id(1), edid: "MPE_work_Offer".into(), say: "I will do it.".into(), line: line(2, Vec::new(), true) };
        g.set_served_talk(ServedTalk::new(g.data, &[line(0, vec![id(1)], false)], &[work], "None.esp"));
        g.with_subject(me, |g| g.start_dialogue(FormId(CASHIER_REF), None)).unwrap();
        for _ in 0..20_000 {
            if g.conversation_of(me).is_none_or(|c| !c.choices.is_empty()) {
                break;
            }
            g.tick();
        }
        let got: Vec<_> = g.conversation_of(me).unwrap().choices.iter().map(|c| (c.info, c.goodbye)).collect();
        assert_eq!(got.iter().find(|c| c.0 == id(2)), Some(&(id(2), !acts)));
        assert_eq!(got.contains(&(FormId(I_BYE), true)), acts, "{got:X?}");
        // Chosen, it ends the talk either way.
        let at = got.iter().position(|c| c.0 == id(2)).unwrap();
        g.with_subject(me, |g| g.choose(at)).unwrap();
        for _ in 0..20_000 {
            if g.conversation_of(me).is_none() {
                break;
            }
            g.tick();
        }
        assert!(g.conversation_of(me).is_none());
    }
}

/// On a server (`fnv_game::personal`) two players talk to the cashier at the same time,
/// each in a conversation of its own: each has its own choices, the game's own stays
/// empty, and the frames carry both on.
#[test]
fn two_players_each_hold_their_own_conversation() {
    let f = fixture();
    let cashier = FormId(CASHIER_REF);
    let (a, b) = (FormId(0xFF00_0000), FormId(0xFF00_0001));
    let mut g = game(&f, false);
    g.online_server = true;
    g.online_actors.insert(a, "A".into());
    g.online_actors.insert(b, "B".into());
    g.with_subject(a, |g| g.start_dialogue(cashier, None)).unwrap();
    g.with_subject(b, |g| g.start_dialogue(cashier, None)).unwrap();
    assert!(g.dialogue.is_none(), "the server's own conversation stays empty");
    assert_eq!(g.personal_talkers(), vec![a, b]);
    for _ in 0..20_000 {
        let done = |p| g.conversation_of(p).is_some_and(|c| !c.choices.is_empty());
        if done(a) && done(b) {
            break;
        }
        g.tick();
    }
    let offered = |g: &Game, p| g.conversation_of(p).map(|c| c.choices.iter().map(|c| c.info.0).collect::<Vec<_>>()).unwrap_or_default();
    assert!(offered(&g, a).contains(&I_MENU), "{:X?}", offered(&g, a));
    assert_eq!(offered(&g, a), offered(&g, b));
    // A leaves; B's conversation goes on.
    let bye = g.conversation_of(a).unwrap().choices.iter().position(|c| c.info.0 == I_BYE).unwrap();
    g.with_subject(a, |g| g.choose(bye)).unwrap();
    for _ in 0..20_000 {
        if g.conversation_of(a).is_none() {
            break;
        }
        g.tick();
    }
    assert!(g.conversation_of(a).is_none() && g.conversation_of(b).is_some());
}

/// A client of an online server (`fnv_game::remote_talk`): a talk with the server's
/// content goes to the server, which runs it with the player as the subject; the client
/// shows the server's view, does not run it, and sends its pick and its leave.
#[test]
fn a_servers_conversation_is_run_there_and_shown_here() {
    use fnv_game::remote_talk::TalkOut;
    let f = fixture();
    let cashier = FormId(CASHIER_REF);
    let mut server = game(&f, false);
    server.online_server = true;
    // The player's stand-in, beside the cashier (the server starts a talk only in reach,
    // `remote_talk::REACH`).
    let me = server.world.place(FormId(CASHIER), Some(FormId(CELL)), [100.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
    server.online_actors.insert(me, "Me".into());
    let far = server.world.place(FormId(CASHIER), Some(FormId(CELL)), [5000.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
    server.online_actors.insert(far, "Far".into());
    assert!(server.run_remote_talk(far, fnv_game::remote_talk::TalkOut::Start(cashier)).is_err(), "out of reach");
    let mut client = game(&f, true);
    client.online_services = true;
    client.story_plugins = Vec::new();
    assert!(client.talks_on_server(cashier));
    client.start_dialogue(cashier, None).unwrap();
    assert!(client.dialogue.is_none(), "nothing runs here");
    let out = client.take_remote_talk();
    assert_eq!(out, vec![TalkOut::Start(cashier)]);
    server.run_remote_talk(me, out[0]).unwrap();
    for _ in 0..20_000 {
        if server.talk_view(me).is_some_and(|v| !v.talk.choices.is_empty()) {
            break;
        }
        server.tick();
    }
    client.apply_remote_talk(server.talk_view(me));
    assert!(client.remote_talk && offered(&client).contains(&I_MENU), "{:X?}", offered(&client));
    // Frames here do not run it.
    let shown = client.dialogue.clone();
    for _ in 0..30 {
        client.tick();
    }
    assert_eq!(client.dialogue, shown);
    let i = client.dialogue_choices().iter().position(|c| c.info.0 == I_MENU).unwrap();
    client.choose(i).unwrap();
    assert_eq!(client.take_remote_talk(), vec![TalkOut::Choose(i)]);
    assert!(client.dialogue_choices().is_empty(), "nothing to pick again until the server answers");
    server.run_remote_talk(me, TalkOut::Choose(i)).unwrap();
    assert!(server.talk_view(me).is_some_and(|v| v.talk.line.is_some_and(|l| l.info.0 == I_MENU)), "the server says the line");
    // A click cuts it short there, not here; the same click once more, late, cuts nothing.
    client.apply_remote_talk(server.talk_view(me));
    let said = client.dialogue.clone();
    assert!(client.skip_response() && client.skip_response());
    assert_eq!(client.dialogue, said, "the server's next view shows what follows");
    let out = client.take_remote_talk();
    let lines = said.unwrap().lines;
    assert_eq!(out, vec![TalkOut::Skip { lines, response: 0 }]);
    server.run_remote_talk(me, TalkOut::Skip { lines: lines + 1, response: 0 }).unwrap();
    assert!(server.talk_view(me).is_some_and(|v| v.talk.line.is_some()), "another line's click");
    server.run_remote_talk(me, out[0]).unwrap();
    assert!(server.talk_view(me).is_none_or(|v| v.talk.line.is_none()), "cut short");
    server.run_remote_talk(me, out[0]).unwrap();
    assert!(client.end_dialogue());
    assert_eq!(client.take_remote_talk(), vec![TalkOut::Leave]);
    assert!(client.dialogue.is_none() && !client.remote_talk);
    server.run_remote_talk(me, TalkOut::Leave).unwrap();
    for _ in 0..20_000 {
        if server.talk_view(me).is_none() {
            break;
        }
        server.tick();
    }
    assert!(server.talk_view(me).is_none());
}

const DAILY_QUEST: u32 = 0x0100_0800;
const I_DAILY_HELLO: u32 = 0x0100_0810;
const T_DAILY: u32 = 0x0100_0811;
const I_DAILY: u32 = 0x0100_0812;

/// The casino, and a server's plugin that gives its cashier a daily: a greeting of its own
/// quest that comes first and lists the daily alone (as OnlineDailySample.esp's to Chet).
fn fixture_with_a_daily() -> Fixture {
    let line = |id: u32, text: &str, choices: &[u32]| {
        let trdt = [u32b(0), u32b(50), vec![0; 4], vec![1, 0, 0, 0], u32b(0), vec![0; 4]].concat();
        let mut s = vec![sub(b"DATA", vec![0; 4]), sub(b"QSTI", u32b(DAILY_QUEST)), sub(b"TRDT", trdt), sub(b"NAM1", z(text)), sub(b"NAM2", z("")), sub(b"NAM3", z(""))];
        s.extend(choices.iter().map(|t| sub(b"TCLT", u32b(*t))));
        s.push(sub(b"ANAM", u32b(CASHIER)));
        record(b"INFO", 0, id, &s)
    };
    let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x900u32.to_le_bytes()].concat();
    let quest = record(b"QUST", 0, DAILY_QUEST, &[sub(b"EDID", z("TestDaily")), sub(b"DATA", [vec![1u8, 100, 0, 0], 0f32.to_le_bytes().to_vec()].concat())]);
    let dial = [
        topic(GREETING, "GREETING", topic_type::TOPIC, 0, line(I_DAILY_HELLO, "Looking for work?", &[T_DAILY])),
        topic(T_DAILY, "TestDailyAsk", topic_type::TOPIC, 0, line(I_DAILY, "Ten coyotes", &[])),
    ]
    .concat();
    let daily = [record(b"TES4", 0, 0, &[sub(b"HEDR", hedr), sub(b"MAST", z("Casino.esm")), sub(b"DATA", vec![0; 8])]), top(b"QUST", &quest), top(b"DIAL", &dial)].concat();
    fixture_of_all(&[("Casino.esm", plugin_bytes()), ("Daily.esp", daily)])
}

/// A server's daily at a master's vendor (§26.230): the server's conversation lists the
/// daily alone; the client lists the vendor's own trade beside it, says that in its own
/// game, and still sends the daily to the server by the server's index.
#[test]
fn a_vendors_trade_stands_beside_a_servers_daily() {
    use fnv_game::remote_talk::TalkOut;
    let f = fixture_with_a_daily();
    let cashier = FormId(CASHIER_REF);
    let mut server = game(&f, false);
    server.online_server = true;
    let me = server.world.place(FormId(CASHIER), Some(FormId(CELL)), [100.0, 0.0, 0.0], [0.0; 3], 1).unwrap();
    server.online_actors.insert(me, "Me".into());
    let mut client = game(&f, true);
    client.online_services = true;
    client.story_plugins = vec![0];
    assert!(client.talks_on_server(cashier));
    client.start_dialogue(cashier, None).unwrap();
    assert_eq!(client.take_remote_talk(), vec![TalkOut::Start(cashier)]);
    server.run_remote_talk(me, TalkOut::Start(cashier)).unwrap();
    for _ in 0..20_000 {
        if server.talk_view(me).is_some_and(|v| !v.talk.choices.is_empty()) {
            break;
        }
        server.tick();
    }
    let view = server.talk_view(me).unwrap();
    let served: Vec<u32> = view.talk.choices.iter().map(|c| c.info.0).collect();
    assert_eq!(served, vec![I_DAILY, I_BYE]);
    client.apply_remote_talk(Some(view.clone()));
    let shown = offered(&client);
    assert_eq!((shown.first(), shown.last()), (Some(&I_DAILY), Some(&I_BYE)), "{shown:X?}");
    assert!(shown.contains(&I_CASH_IN) && shown.contains(&I_MENU), "{shown:X?}");
    assert!(!shown.contains(&I_STORY) && !shown.contains(&I_FREE), "{shown:X?}");
    // The view again: the same list, no new screen.
    let serial = client.dialogue_serial;
    client.apply_remote_talk(Some(view.clone()));
    assert_eq!((offered(&client), client.dialogue_serial), (shown.clone(), serial));
    // Goodbye, last here, is the server's second.
    client.choose(shown.len() - 1).unwrap();
    assert_eq!(client.take_remote_talk(), vec![TalkOut::Choose(1)]);
    // The trade: the server's conversation is left, the line is said here.
    client.apply_remote_talk(Some(view.clone()));
    let i = offered(&client).iter().position(|&c| c == I_MENU).unwrap();
    client.choose(i).unwrap();
    assert_eq!(client.take_remote_talk(), vec![TalkOut::Leave]);
    assert!(!client.remote_talk);
    // A view still on its way does not come over it.
    client.apply_remote_talk(Some(view.clone()));
    assert!(!client.remote_talk && client.dialogue.is_some());
    listen(&mut client);
    assert!(offered(&client).contains(&I_BUY), "{:X?}", offered(&client));
    assert!(client.take_remote_talk().is_empty());
}

/// A server's view that comes while the client runs a conversation of its own is not shown
/// over it, and the server is told once.
#[test]
fn a_servers_view_does_not_replace_a_conversation_here() {
    use fnv_game::remote_talk::TalkOut;
    let f = fixture();
    let mut client = game(&f, true);
    client.start_dialogue(FormId(CASHIER_REF), None).unwrap();
    let here = client.dialogue.clone();
    let mut view = here.clone().unwrap();
    view.lines = 7;
    let view = fnv_game::remote_talk::TalkView { talk: view, texts: Default::default() };
    client.apply_remote_talk(Some(view.clone()));
    client.apply_remote_talk(Some(view));
    assert_eq!(client.dialogue, here);
    assert_eq!(client.take_remote_talk(), vec![TalkOut::Leave]);
}

/// The exchange is the guest's own: its game runs the cashier's script on its player.
#[test]
fn a_guests_exchange_uses_its_own_money_and_chips() {
    let f = fixture();
    let mut g = game(&f, true);
    g.world.add_item(FormId::PLAYER_REF, FormId(CASH), 25).unwrap();
    g.start_dialogue(FormId(CASHIER_REF), None).unwrap();
    listen(&mut g);
    pick(&mut g, I_MENU);
    pick(&mut g, I_BUY);
    assert_eq!((count(&mut g, CASH), count(&mut g, CHIP)), (15, 10));
}

/// Goodbye is offered to a guest even where nothing else is, so the conversation always
/// has a way out.
#[test]
fn goodbye_is_always_offered_to_a_guest() {
    let f = fixture();
    let mut g = game(&f, true);
    g.start_dialogue(FormId(CASHIER_REF), None).unwrap();
    listen(&mut g);
    assert!(offered(&g).contains(&I_BYE));
    pick(&mut g, I_MENU);
    assert!(offered(&g).contains(&I_BYE), "{:X?}", offered(&g));
}

/// No script of a guest's game starts a conversation with it.
#[test]
fn a_guest_is_never_force_greeted() {
    let f = fixture();
    let mut g = game(&f, true);
    assert!(g.force_greet(FormId(CASHIER_REF), None).is_err());
    assert!(g.dialogue.is_none());
}

/// A vendor whose trade is a choice of its greeting, and of no top-level topic: a guest
/// is offered Talk and gets that choice, though it hears no greeting (queue 2026-11-07
/// items 31, 39, 47: Genaro, the Tailor, travelling traders).
#[test]
fn a_guest_gets_the_trade_its_greeting_offers() {
    let f = fixture_of(plugin_bytes_as(true));
    let vendor = FormId(CASHIER_REF);
    let mut g = game(&f, true);
    assert!(g.guest_can_talk(vendor));
    g.start_dialogue(vendor, None).unwrap();
    listen(&mut g);
    let got = offered(&g);
    assert!(got.contains(&I_BUY), "{got:X?}");
    assert!(!got.contains(&I_STORY) && !got.contains(&I_HELLO), "{got:X?}");
    assert_eq!(got.last(), Some(&I_BYE), "{got:X?}");
}

/// A greeting with choices of its own replaces the top-level topics, for a guest as for a
/// player alone: a guest is offered the greeting's exchange and Goodbye, not the top-level
/// exchange topics as well (laptop online run 2026-11-15: the Black Chip cashier offered a
/// guest the vanilla cashiers' "exchange caps for chips" beside its own).
#[test]
fn a_guest_gets_only_its_greetings_choices_where_the_greeting_has_them() {
    let f = fixture_of(plugin_bytes_full(true, true, "QCashier", None));
    let cashier = FormId(CASHIER_REF);
    let mut solo = game(&f, false);
    solo.start_dialogue(cashier, None).unwrap();
    listen(&mut solo);
    let alone = offered(&solo);
    assert!(alone.contains(&I_BUY) && !alone.contains(&I_CASH_IN) && !alone.contains(&I_MENU), "{alone:X?}");

    // An online server's player gets a way out of such a list too (§26.214): its quests'
    // greetings name their topics only, and Tab needs a Goodbye to leave.
    let mut server = game(&f, false);
    server.online_server = true;
    server.start_dialogue(cashier, None).unwrap();
    listen(&mut server);
    assert_eq!(offered(&server), vec![I_BUY, I_BYE]);

    let mut g = game(&f, true);
    g.start_dialogue(cashier, None).unwrap();
    listen(&mut g);
    let got = offered(&g);
    assert_eq!(got, vec![I_BUY, I_BYE], "{got:X?}");
}

#[test]
fn a_guest_leaves_its_npcs_scripts_to_the_hosts_world() {
    // Overnight item 68: the host's world runs its NPCs' scripts (GameMode, OnDeath,
    // OnHit...); a guest's game runs only OnActivate, its own use of them.
    use fnv_game::game::event;
    let f = fixture();
    let npc = FormId(CASHIER_REF);
    let g = game(&f, true);
    assert!(g.host_runs_script_of(npc, event::GAME_MODE));
    assert!(g.host_runs_script_of(npc, event::ON_DEATH));
    assert!(!g.host_runs_script_of(npc, event::ON_ACTIVATE), "the guest's own use");
    assert!(!g.host_runs_script_of(FormId::PLAYER_REF, event::GAME_MODE));
    assert!(!g.host_runs_script_of(FormId(CELL), event::GAME_MODE), "not an actor");
    let solo = game(&f, false);
    assert!(!solo.host_runs_script_of(npc, event::GAME_MODE));
}

/// An NPC in a conversation with another player offers no second conversation: the
/// guest (or the host) waits ([`Game::in_another_players_talk`]); its own conversation
/// with it is not another player's.
#[test]
fn an_npc_talking_to_another_player_offers_no_second_talk() {
    let f = fixture();
    let mut g = game(&f, true);
    let cashier = FormId(CASHIER_REF);
    assert!(!g.in_another_players_talk(cashier), "nobody talks to it");
    g.online_talking.insert(cashier);
    assert!(g.in_another_players_talk(cashier), "the host talks to it");
    g.online_talking.clear();
    // This player's own conversation, told back in the set: not another's.
    g.start_dialogue(cashier, None).unwrap();
    g.online_talking.insert(cashier);
    assert!(!g.in_another_players_talk(cashier));
}

const T_OWN_BYE: u32 = 0x937;
const T_QUEST_BYE: u32 = 0x938;
const I_OWN_BYE: u32 = 0xA08;
const I_QUEST_BYE: u32 = 0xA09;

/// A cashier without the game's GOODBYE topic, ending its talk with a topic of its own
/// whose line is flagged Goodbye, as Long 15's Black Chip cashier does
/// (ALBakerCashierGoodbye) [observed: Long15Reloaded.esm INFO 06004667]; and a farewell
/// flagged Goodbye that runs a script (a quest's), which stays the host's.
fn plugin_bytes_own_goodbye() -> Vec<u8> {
    let misc = record(b"MISC", 0, CASH, &[sub(b"EDID", z("TestCash")), sub(b"DATA", [1i32.to_le_bytes(), 0f32.to_le_bytes()].concat())]);
    let chip = record(b"CHIP", 0, CHIP, &[sub(b"EDID", z("TestChip"))]);
    let quest = record(b"QUST", 0, QC, &[sub(b"EDID", z("QCashier")), sub(b"DATA", [vec![1u8, 50, 0, 0], 0f32.to_le_bytes().to_vec()].concat())]);
    let npc = [record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player"))]), record(b"NPC_", 0, CASHIER, &[sub(b"EDID", z("Cashier"))])].concat();
    let dial = [
        topic(GREETING, "GREETING", topic_type::TOPIC, 0, info(I_HELLO, 0, "Welcome", &[T_BUY, T_OWN_BYE, T_QUEST_BYE], &[])),
        topic(T_BUY, "TestBuy", topic_type::TOPIC, 0, info(I_BUY, 0, "Here are your chips", &[T_BUY, T_OWN_BYE], &[(REMOVE_ITEM, CASH, 10), (ADD_ITEM, CHIP, 10)])),
        topic(T_OWN_BYE, "TestOwnBye", topic_type::TOPIC, 0, info(I_OWN_BYE, info_flag::GOODBYE, "Come back soon", &[], &[])),
        topic(T_QUEST_BYE, "TestQuestBye", topic_type::TOPIC, 0, info(I_QUEST_BYE, info_flag::GOODBYE, "Off you go, then", &[], &[(ADD_ITEM, CHIP, 1)])),
    ]
    .concat();
    let placed = record(b"ACHR", 0, CASHIER_REF, &[sub(b"EDID", z("CashierREF")), sub(b"NAME", u32b(CASHIER)), sub(b"DATA", vec![0; 24])]);
    let cell = record(b"CELL", 0, CELL, &[sub(b"EDID", z("CasinoCell"))]);
    let children = group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 9, &placed));
    [
        tes4(),
        top(b"MISC", &misc),
        top(b"CHIP", &chip),
        top(b"NPC_", &npc),
        top(b"QUST", &quest),
        top(b"DIAL", &dial),
        top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, children].concat()))),
    ]
    .concat()
}

/// A guest at a cashier that ends its talk with its own Goodbye line gets that line (and
/// not the one with a script), buys, and leaves by it (overnight queue 2026-11-14 19:08,
/// the owner: "guests cant buy chips or say goodbye to this guuy").
#[test]
fn a_guest_leaves_by_the_cashiers_own_goodbye() {
    let f = fixture_of(plugin_bytes_own_goodbye());
    let mut g = game(&f, true);
    g.world.add_item(FormId::PLAYER_REF, FormId(CASH), 25).unwrap();
    assert!(g.guest_can_talk(FormId(CASHIER_REF)));
    g.start_dialogue(FormId(CASHIER_REF), None).unwrap();
    listen(&mut g);
    let mut got = offered(&g);
    got.sort();
    assert_eq!(got, vec![I_BUY, I_OWN_BYE]);
    pick(&mut g, I_BUY);
    assert_eq!((count(&mut g, CASH), count(&mut g, CHIP)), (15, 10));
    pick(&mut g, I_OWN_BYE);
    assert!(g.dialogue.is_none(), "{:X?}", offered(&g));
}

/// The travelling merchants' line that any merchant falls back on
/// (`fnv_game::online::traders::TRADE_LINE`), and what a merchant needs beside it.
const I_TRADE: u32 = 0x0016_3CA6;
const T_TRADE: u32 = 0x0016_3C9A;
const SHOW_BARTER_MENU: u16 = 0x1173;
const STOCK: u32 = 0x710;
const STOCK_REF: u32 = 0x310;
const CAPS_BOX: u32 = 0x711;
const CAPS_BOX_REF: u32 = 0x311;
const PLAYER_OF_CARDS_REF: u32 = 0x321;
const FOES: u32 = 0x940;
const PLAYERS: u32 = 0x941;

/// A merchant with goods and no line of its own, its faction an enemy of the player's, and a
/// card player whose container holds caps alone.
fn fixture_of_a_silent_merchant() -> Fixture {
    let line = |id: u32, flags: u8, text: &str, end: Vec<Subrecord>, only: bool| {
        let trdt = [u32b(0), u32b(50), vec![0; 4], vec![1, 0, 0, 0], u32b(0), vec![0; 4]].concat();
        let mut s = vec![sub(b"DATA", vec![0, 0, flags, 0]), sub(b"QSTI", u32b(QC)), sub(b"TRDT", trdt), sub(b"NAM1", z(text)), sub(b"NAM2", z("")), sub(b"NAM3", z(""))];
        s.extend(result(&[]));
        s.push(sub(b"NEXT", vec![]));
        s.extend(end);
        // The travelling merchants' line is another's.
        s.extend(only.then(|| sub(b"ANAM", u32b(0x7))));
        record(b"INFO", 0, id, &s)
    };
    let barter = unit(0, &st(SHOW_BARTER_MENU, &le16(0)), &[], &[]);
    let quest = record(b"QUST", 0, QC, &[sub(b"EDID", z("QTown")), sub(b"DATA", [vec![1u8, 50, 0, 0], 0f32.to_le_bytes().to_vec()].concat())]);
    let dial = [
        topic(GREETING, "GREETING", topic_type::TOPIC, 0, Vec::new()),
        topic(GOODBYE, "GOODBYE", topic_type::CONVERSATION, 0, line(I_BYE, 1, "Bye", result(&[]), false)),
        topic(T_TRADE, "I'd like to see your wares.", topic_type::TOPIC, 2, line(I_TRADE, 1, "Sure. Here's what I've got.", barter, true)),
    ]
    .concat();
    let aidt = |aggression: u8| [vec![aggression, 0, 50, 50, 0, 0, 0, 0], u32b(0), vec![0; 8]].concat();
    let snam = |f: u32| sub(b"SNAM", [u32b(f), vec![0; 4]].concat());
    let npc = [
        record(b"NPC_", 0, 0x7, &[sub(b"EDID", z("Player")), snam(PLAYERS)]),
        record(b"NPC_", 0, CASHIER, &[sub(b"EDID", z("Merchant")), snam(FOES), sub(b"AIDT", aidt(1))]),
    ]
    .concat();
    let foes = [sub(b"EDID", z("Foes")), sub(b"XNAM", [u32b(PLAYERS), u32b(0), u32b(1)].concat())];
    let fact = [record(b"FACT", 0, FOES, &foes), record(b"FACT", 0, PLAYERS, &[sub(b"EDID", z("Players"))])].concat();
    let holds = |id: u32, item: u32| record(b"CONT", 0, id, &[sub(b"CNTO", [u32b(item), 5i32.to_le_bytes().to_vec()].concat()), sub(b"DATA", vec![0; 5])]);
    let actor = |id: u32, stock: u32| record(b"ACHR", 0, id, &[sub(b"NAME", u32b(CASHIER)), sub(b"XMRC", u32b(stock)), sub(b"DATA", vec![0; 24])]);
    let chest = |id: u32, base: u32| record(b"REFR", 0, id, &[sub(b"NAME", u32b(base)), sub(b"DATA", vec![0; 24])]);
    let placed = [actor(CASHIER_REF, STOCK_REF), actor(PLAYER_OF_CARDS_REF, CAPS_BOX_REF), chest(STOCK_REF, STOCK), chest(CAPS_BOX_REF, CAPS_BOX)].concat();
    let cell = record(b"CELL", 0, CELL, &[sub(b"EDID", z("Shop"))]);
    let children = group(CELL.to_le_bytes(), 6, &group(CELL.to_le_bytes(), 8, &placed));
    let misc = |id: u32, edid: &str| record(b"MISC", 0, id, &[sub(b"EDID", z(edid)), sub(b"DATA", [1i32.to_le_bytes(), 0f32.to_le_bytes()].concat())]);
    fixture_of(
        [
            tes4(),
            top(b"MISC", &[misc(0xF, "Caps001"), misc(CASH, "Wares")].concat()),
            top(b"FACT", &fact),
            top(b"CONT", &[holds(STOCK, CASH), holds(CAPS_BOX, 0xF)].concat()),
            top(b"NPC_", &npc),
            top(b"QUST", &quest),
            top(b"DIAL", &dial),
            top(b"CELL", &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &[cell, children].concat()))),
        ]
        .concat(),
    )
}

/// Every merchant trades with an online server's player (§26.237): one with no line of its own
/// lists the travelling merchants', which opens its barter menu, and it does not attack the
/// player its faction dislikes. A card player with caps alone does not; offline nothing changes.
#[test]
fn a_merchant_without_a_line_trades_with_a_servers_player() {
    let f = fixture_of_a_silent_merchant();
    let (merchant, cards) = (FormId(CASHIER_REF), FormId(PLAYER_OF_CARDS_REF));
    let mut g = game(&f, true);
    assert!(!g.guest_can_talk(merchant));
    assert!(g.would_attack(merchant, FormId::PLAYER_REF), "an enemy by faction elsewhere");
    g.online_services = true;
    g.story_plugins = vec![0];
    assert!(!g.guest_can_talk(cards));
    assert!(g.would_attack(cards, FormId::PLAYER_REF));
    assert!(g.guest_can_talk(merchant));
    assert!(!g.would_attack(merchant, FormId::PLAYER_REF));
    g.start_dialogue(merchant, None).unwrap();
    assert_eq!(offered(&g), vec![I_TRADE, I_BYE]);
    pick(&mut g, I_TRADE);
    assert_eq!(g.barter_requests.iter().map(|r| (r.merchant, r.discount)).collect::<Vec<_>>(), vec![(merchant, 0)]);
}
