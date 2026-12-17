//! An online server's character on a stand-in actor (docs/design/online-server.md §25,
//! "Server authority, stage 0"): `OnlineCharacter::put_on_actor` and `copy_of_actor` on an
//! actor that is not the game's own player.
use crate::common::*;
use crate::online::character::{Character, OnlineCharacter};
use crate::game::{ActiveEffect, GameConfig};
use crate::{Game, GameData};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
}

fn fixture() -> Fixture {
    let bytes = [tes4(), top(b"NPC_", &record(b"NPC_", 0, FormId::PLAYER_BASE.0, &[sub(b"EDID", z("Player"))]))].concat();
    let plugins = vec![Plugin::parse(&bytes, "OnlineActor.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalogue: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    Fixture { data, forms, refs }
}

fn effect(id: u32, target: FormId, magnitude: u32) -> ActiveEffect {
    ActiveEffect {
        id,
        target,
        source: FormId(0x15169),
        effect: FormId(0x1EA42),
        index: 0,
        magnitude,
        duration: 30.0,
        elapsed: 4.0,
        permanent: false,
        caster: None,
        script: None,
        change: None,
        usage: 0.0,
        worn: None,
        inactive: false,
    }
}

/// A saved player: items (one worn, damaged), health damage and an actor value, a faction,
/// one effect; its character.
fn saved() -> OnlineCharacter {
    let mut inv = fnv_sim::Inventory::new();
    inv.add(FormId(0x0000_000F), 125);
    inv.add_extra(FormId(0x0000_0E3D), 1, fnv_sim::inventory::Extra { condition: Some(0.5), equipped: true, ..Default::default() });
    let mut p: OnlineCharacter = serde_json::from_value(serde_json::json!({
        "slot": 2,
        "actor": { "base": "0x00000007", "cell": null, "pos": [9.0, 9.0, 9.0], "rot": [0.0, 0.0, 1.0], "enabled": true, "deleted": false, "count": 1, "open": false },
        "character": {},
    }))
    .unwrap();
    p.actor.inventory = Some(inv);
    p.extra.av_damage.insert(16, 35.0);
    p.extra.actor_values.insert(32, 55.0);
    p.extra.factions.insert(FormId(0x1234), 2);
    p.effects = vec![effect(7, FormId::PLAYER_REF, 20)];
    p.character = Character { name: Some("Six".into()), level: Some(5), xp: 1234.0, ..Default::default() };
    p
}

/// [hypothesis, checked here] A stand-in takes the inventory, actor values and effects of a
/// saved player and gives them back unchanged; it keeps its own place, base and flags; the
/// character is not on it (an actor that is not the player has no `PlayerState`).
#[test]
fn a_character_goes_on_a_stand_in_and_comes_back() {
    let f = fixture();
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    let r = g.world.place(FormId::PLAYER_BASE, None, [100.0, 200.0, 300.0], [0.0, 0.0, 0.5], 1).unwrap();
    assert_ne!(r, FormId::PLAYER_REF);
    g.world.set_enabled(r, false).unwrap();
    // Another actor's effect stays where it is.
    g.effects.push(effect(1, FormId(0x0002_0000), 5));
    g.next_effect = 2;
    let p = saved();
    p.put_on_actor(&mut g, r).unwrap();
    let s = g.world.peek(r).unwrap();
    assert_eq!((s.pos, s.rot, s.base, s.enabled()), ([100.0, 200.0, 300.0], [0.0, 0.0, 0.5], FormId::PLAYER_BASE, false), "the stand-in keeps where it is and its flags");
    assert_eq!(s.inventory.as_ref().map(|i| i.count(FormId(0xF))), Some(125));
    assert_eq!(g.extra.get(&r).map(|x| x.av_damage.get(&16).copied()), Some(Some(35.0)));
    let on: Vec<_> = g.effects.iter().filter(|e| e.target == r).collect();
    assert_eq!(on.len(), 1);
    assert_eq!(on[0].id, 2, "numbered after the game's own");
    assert!(g.effects.iter().any(|e| e.target == FormId(0x0002_0000) && e.id == 1), "another actor's effect stays");
    assert_eq!(g.player.name, None, "the game's own player is untouched");

    // Enabled as the saved player was, for the comparison below.
    g.world.set_enabled(r, true).unwrap();
    let mut back = OnlineCharacter::copy_of_actor(&g, r, 2).unwrap();
    assert_eq!(back.character, Character::default(), "no character on a stand-in");
    assert_eq!(back.effects[0].target, FormId::PLAYER_REF, "written aimed at the player, as saved");
    assert_eq!((back.actor.pos, back.actor.rot), ([100.0, 200.0, 300.0], [0.0, 0.0, 0.5]));
    // A stand-in is not the player: it stays outfitted, wearing what its player put on
    // (online-server.md §26.39), where the saved player is not.
    assert!(back.actor.outfitted && !p.actor.outfitted, "a stand-in wears its player's equipped items");
    // The rest is as it was put on, but the place, the effect's number and that flag.
    back.character = p.character.clone();
    (back.actor.pos, back.actor.rot) = (p.actor.pos, p.actor.rot);
    back.effects[0].id = p.effects[0].id;
    back.actor.outfitted = p.actor.outfitted;
    assert_eq!(back, p);

    // Put on again: its effects are replaced, not doubled.
    p.put_on_actor(&mut g, r).unwrap();
    assert_eq!(g.effects.iter().filter(|e| e.target == r).count(), 1);
    assert!(OnlineCharacter::copy_of_actor(&g, FormId(0x00FF_FFFF), 2).is_none());
}

/// The old functions are the new ones on the game's own player, with its character.
#[test]
fn the_player_is_one_actor_among_others() {
    let f = fixture();
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    let p = saved();
    if p.put_on_game(&mut g).is_err() {
        // A world with no player reference has none to put on.
        assert!(g.world.get(FormId::PLAYER_REF).is_err());
        return;
    }
    assert_eq!((g.player.name.as_deref(), g.player.level), (Some("Six"), Some(5)));
    let back = OnlineCharacter::copy_of_player(&g, 2).unwrap();
    assert_eq!(back.character, Character::of(&g.player));
    assert_eq!(back.actor.inventory, p.actor.inventory);
}

/// A level-up is taken by the menu's rules: the next level only, with its experience.
#[test]
fn a_level_up_needs_its_experience_and_comes_one_at_a_time() {
    use crate::online::rules::{take_level_up, LevelUpChoice};
    let f = fixture();
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    let level = g.player_level() as i32;
    // Every point the menu gives spent, as its Done needs.
    let mut sheet = crate::levelup::SkillSheet::of_player(&mut g, level + 1);
    while let Some(i) = (0..sheet.skills.len()).find(|&i| sheet.can_raise(i)) {
        sheet.raise(i);
    }
    let next = LevelUpChoice { level: level + 1, skills: sheet.gains(), ..Default::default() };
    assert!(take_level_up(&mut g, &LevelUpChoice { level: level + 1, ..Default::default() }).is_err(), "no experience");
    g.player.xp = 1_000_000.0;
    assert!(take_level_up(&mut g, &LevelUpChoice { level: level + 2, ..Default::default() }).is_err(), "two levels at once");
    if !sheet.skills.is_empty() {
        assert!(take_level_up(&mut g, &LevelUpChoice { level: level + 1, ..Default::default() }).is_err(), "points left");
        g.player.level = Some(level);
        g.sync_player_level();
    }
    assert_eq!(g.player_level() as i32, level, "refused before anything was taken");
    assert_eq!(take_level_up(&mut g, &next), Ok(0));
    assert_eq!(g.player_level() as i32, level + 1);
    // (A refusal may leave the game's player part-way: the server discards that copy.)
    assert!(take_level_up(&mut g, &LevelUpChoice { level: level + 2, perks: vec![FormId(0x00AB_CDEF)], ..Default::default() }).is_err(), "no such perk");
    // (The fixture's player has no attributes: only the level's lines are looked at.)
    let level_lines = |g: &mut Game| crate::online::rules::suspect(g).into_iter().filter(|l| l.starts_with("level")).count();
    assert_eq!(level_lines(&mut g), 0);
    g.player.xp = 0.0;
    assert_eq!(level_lines(&mut g), 1, "a level its experience does not reach");
}

/// On a server with no player of its own the character is the player while its rules run,
/// and nobody is again after: a perk's conditions on `0x14` read the character.
#[test]
fn a_character_is_the_player_while_the_rules_run() {
    let f = fixture();
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    let p = saved();
    if OnlineCharacter::copy_of_player(&g, 2).is_none() && g.world.get(FormId::PLAYER_REF).is_err() {
        return;
    }
    g.no_player = true;
    g.subject = Some(FormId(0x0002_0000));
    let was = g.player_level();
    let (inside, _) = p.as_player(&mut g, |g| (g.as_subject(FormId::PLAYER_REF), g.player_level())).unwrap();
    assert_eq!(inside, (FormId::PLAYER_REF, 5.0));
    assert!(g.no_player);
    assert_eq!((g.subject, g.player_level()), (Some(FormId(0x0002_0000)), was));
}

/// On an online server's client only what the server gives counts as experience.
#[test]
fn a_clients_own_experience_does_not_count() {
    use crate::experience::{award, Source};
    let f = fixture();
    let mut g = Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default());
    g.is_remote_client = true;
    for s in [Source::Discovery, Source::PickLock, Source::HackTerminal, Source::Script] {
        assert_eq!(award(&mut g, s, 50.0), 0.0);
    }
    assert_eq!(g.player.xp, 0.0);
    assert_eq!(award(&mut g, Source::Server, 30.0), 30.0);
    assert_eq!(award(&mut g, Source::Kill, 10.0), 10.0);
    g.is_remote_client = false;
    assert_eq!(award(&mut g, Source::Discovery, 5.0), 5.0);
    assert_eq!(g.player.xp, 45.0);
}

/// Online the XP multiplier is the server's alone; the level-up's rules come as they are
/// (the server's, by the settings page: nvf-play's `online::settings`).
#[test]
fn online_the_xp_multiplier_is_the_servers() {
    let t = crate::tweaks::Tweaks { xp_multiplier: 3.0, perks_per_level: 2, max_level: 80, subtitle_names: true, ..Default::default() };
    let (server, client) = (t.for_online(true), t.for_online(false));
    assert_eq!((server.xp_multiplier, client.xp_multiplier), (3.0, 1.0));
    for o in [&server, &client] {
        assert_eq!((o.perks_per_level, o.max_level, o.subtitle_names), (2, 80, true));
    }
}
