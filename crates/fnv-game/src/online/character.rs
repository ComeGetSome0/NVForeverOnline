//! The other players of an online game (docs/design/online-save.md): what a save keeps of
//! players 2–4. Player 1 is the game's own player (`FormId::PLAYER_REF`, [`PlayerState`],
//! its `RefExtra`); each other player has a [`OnlineCharacter`] holding the same kinds of state
//! for that character alone. The quests, the world and everything else the game saves
//! stay shared and are saved once, as before.
//!
//! This is the save format's groundwork: nothing plays these characters yet. The game
//! keeps them ([`Game::online`]) so that a save loaded and saved again keeps them unchanged.

use crate::data::{GameData, InfoDef};
use crate::game::{ActiveEffect, Game, PlayerState, RefExtra};
use fnv_sim::world::RefState;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};



/// Players in an online game, the game's own player included.
pub const MAX_PLAYERS: u8 = 4;
/// The first slot a [`OnlineCharacter`] takes (slot 1 is the game's own player).
pub const FIRST_ONLINE_SLOT: u8 = 2;

/// ShowBarterMenu and ShowCaravanMenu (`crate::functions`).
const SHOW_BARTER_MENU: u16 = 0x1173;
const SHOW_CARAVAN_MENU: u16 = 0x125A;
/// The services a guest may also buy, as a companion's player would (owner, item 130
/// Q1): repair (ShowRepairMenu), crafting at a vendor (ShowRecipeMenu) and a doctor's
/// healing (ResetHealth) [observed: `schemas/script/functions.json` opcodes]; the masters'
/// doctors' own lines are found apart (`crate::online::services`).
/// Random encounters every player sets off in online play, not only the host (owner, item 131:
/// the first few, then "add all" 2026-11-09). In their scripts the player is any player
/// [design]:
/// - `player.GetDistance X` and `GetDistance player`: the nearest player's distance,
/// - `player.GetInCell X`: whether any player is in that cell,
/// - `StartCombat player`: the fight is with the player nearest the attacker,
/// - `OnTriggerEnter player`, `OnHit player`, `OnDeath player`: any player's.
///
/// The encounter still runs once, in the host's world (a guest's game runs no world
/// scripts), so each fires once per world. `player.HasPerk` and `player.GetItemCount` stay
/// the host's (VERT5AlienWWScript's Wild Wasteland check). FalloutNV.esm scripts
/// [observed: `fnvtool script decompile`, `fnvtool esm inventory`]:
/// - 0x00168CFD VERT1GeckoAmbushScript (Goodsprings geckos, player within 3000),
/// - 0x00168995 VERT1PrimmJackalAmbushScript (Primm jackals, within 4760),
/// - 0x00168993 VERT2IvanpahJackalAmbushScript (Ivanpah jackals, within 5500),
/// - 0x00156A96 VERT1CoyoteDenGSTriggerScript (Goodsprings coyote den trigger),
/// - 0x0015F18E / 0x0015F18D VERT2ViperSLTrigger01/02Script (Vipers' ambush triggers),
/// - 0x001024C4 FiendAmbushTriggerScript (Fiends' ambush trigger),
/// - 0x00168CFE VERT1GSRoachHuntedScript (OnDeath),
/// - 0x00165077 VERT2NiptonCaravanScript (player within 5000 of the caravan),
/// - 0x0016122A / 0x00164A2B / 0x0016122F VERT2ViperNipton, ViperCampNipton,
///   ViperNiptonTrigger01,
/// - 0x00173F94 / 0x00173F93 VERT2PrimmDenEnterTrigger, PrimmProspectorDenQuest
///   (player.GetInCell, player within 15000),
/// - 0x0015E8F9 / 0x0015E8FA / 0x0015E8FB VERT3BarkScorpionGulch and its Trigger01/02
///   (GetDistance player 4000, StartCombat player),
/// - 0x0015E8F6 / 0x0015E8F8 / 0x0015E8F7 VERT3CentaurBM and its Trigger01/02,
/// - 0x0015E8F4 / 0x0015E8F5 VERT4AntSV and its trigger,
/// - 0x0015675C / 0x0015675D / 0x0015675E / 0x0015675F VERT4NightStalkerDen01, its
///   Trigger1/2 and BabyScript (OnHit player, OnDeath player, StartCombat player),
/// - 0x00168994 VERT4BloodborneStalkerScript, 0x00166DDD VERT4WalkingBoxStalkerScript,
/// - 0x00166DDF / 0x00166DDE VERT5SilverPeakCazador and its Trigger1,
/// - 0x001672DE VERT5NopahFireGeckoScript,
/// - 0x00174364 VERT5AlienWWScript (GetDistance player 6000; Wild Wasteland only).
pub const ONLINE_ENCOUNTERS: [u32; 32] = [
    0x0016_8CFD, 0x0016_8995, 0x0016_8993, 0x0015_6A96, 0x0015_F18E, 0x0015_F18D, 0x0010_24C4,
    0x0016_8CFE,
    0x0016_5077,
    0x0016_122A, 0x0016_4A2B, 0x0016_122F,
    0x0017_3F94, 0x0017_3F93,
    0x0015_E8F9, 0x0015_E8FA, 0x0015_E8FB,
    0x0015_E8F6, 0x0015_E8F8, 0x0015_E8F7,
    0x0015_E8F4, 0x0015_E8F5,
    0x0015_675C, 0x0015_675D, 0x0015_675E, 0x0015_675F,
    0x0016_8994, 0x0016_6DDD,
    0x0016_6DDF, 0x0016_6DDE,
    0x0016_72DE,
    0x0017_4364,
];

const SHOW_REPAIR_MENU: u16 = 0x117A;
const SHOW_RECIPE_MENU: u16 = 0x1250;
const RESET_HEALTH: u16 = 0x1150;
/// AddItem and RemoveItem (`crate::functions`).
const ADD_ITEM: u16 = 0x1002;
const REMOVE_ITEM: u16 = 0x1052;

/// Whether a script changes chips for something else: it both adds and removes items, and
/// one of those items is a casino chip (CHIP). That is a casino cashier's exchange, in
/// either direction [observed: FalloutNV.esm vDialogueCasinoCashier, the 17 lines that
/// buy chips for caps or NCR or Legion money and cash them in, at every casino by
/// faction; the lines that only hand out free chips, Benny's and Gomorrah's comps, add
/// without removing]. Mod casinos' chips are CHIP records too.
fn exchanges_chips(data: &GameData, unit: &crate::data::Compiled) -> bool {
    let (mut adds, mut removes, mut chip) = (false, false, false);
    unit.program.walk(&mut |s| {
        let fnv_script::ir::Stmt::Call { call } = s else { return };
        if call.opcode != ADD_ITEM && call.opcode != REMOVE_ITEM {
            return;
        }
        adds |= call.opcode == ADD_ITEM;
        removes |= call.opcode == REMOVE_ITEM;
        let item = match call.args.first() {
            Some(fnv_script::ir::Arg::Ref(r)) => unit.unit.slot(*r),
            _ => None,
        };
        if let Some(fnv_script::unit::RefSlot::Form(f)) = item {
            chip |= data.sig(FormId(f)) == Some(*b"CHIP");
        }
    });
    adds && removes && chip
}

/// Whether `script` can give `item`: one of its AddItem calls names it, or a leveled
/// list (which may roll it) [design: an online server's check of a client's gain from
/// an activator, docs/design/online-server.md §25 stage 1].
pub fn script_adds_item(data: &GameData, script: FormId, item: FormId) -> bool {
    let Some(unit) = data.script(script) else { return false };
    let mut found = false;
    unit.program.walk(&mut |s| {
        let fnv_script::ir::Stmt::Call { call } = s else { return };
        if call.opcode != ADD_ITEM {
            return;
        }
        if let Some(fnv_script::ir::Arg::Ref(r)) = call.args.first() {
            if let Some(fnv_script::unit::RefSlot::Form(f)) = unit.unit.slot(*r) {
                found |= f == item.0 || data.sig(FormId(f)) == Some(*b"LVLI");
            }
        }
    });
    found
}

/// Whether using `item` (an ingestible) can give `form` by one of its effects' scripts
/// (an empty bottle, say) [design: an online server's check of a client's gain after a
/// use, docs/design/online-server.md §25 stage 3].
pub fn use_gives_item(data: &GameData, item: FormId, form: FormId) -> bool {
    data.effect_items.get(&item).into_iter().flatten().filter_map(|e| data.magic_effects.get(&e.effect)?.script).any(|s| script_adds_item(data, s, form))
}

/// A line that does nothing but end the conversation: flagged Goodbye, offering no
/// topics, and with no script that calls anything (a quest's farewell that sets a stage
/// or gives an item stays the host's).
fn only_takes_leave(data: &GameData, d: &InfoDef) -> bool {
    let calls_nothing = |u: crate::data::UnitId| {
        let mut n = BTreeMap::new();
        crate::intro::calls(&data.unit(u).program, &mut n);
        n.is_empty()
    };
    d.has(crate::data::info_flag::GOODBYE) && d.choices.is_empty() && d.begin.into_iter().chain(d.end).all(calls_nothing)
}

/// Whether a line's result scripts open the barter, Caravan, repair or recipe menu: a line
/// whose work is on the player's screen (`crate::remote_talk`).
pub(crate) fn opens_service_menu(data: &GameData, d: &InfoDef) -> bool {
    d.begin.into_iter().chain(d.end).any(|u| {
        let mut n = BTreeMap::new();
        crate::intro::calls(&data.unit(u).program, &mut n);
        [SHOW_BARTER_MENU, SHOW_CARAVAN_MENU, SHOW_REPAIR_MENU, SHOW_RECIPE_MENU].iter().any(|o| n.contains_key(o))
    })
}

/// [`Game::guest_lines`]: the lines that trade, deal Caravan or exchange a casino's
/// chips, then, until nothing more is added, the lines whose choices (TCLT) offer a topic
/// with such a line.
fn guest_lines(data: &GameData, doctors: &BTreeSet<FormId>) -> BTreeSet<FormId> {
    let calls = |u: crate::data::UnitId| {
        let mut n = BTreeMap::new();
        crate::intro::calls(&data.unit(u).program, &mut n);
        [SHOW_BARTER_MENU, SHOW_CARAVAN_MENU, SHOW_REPAIR_MENU, SHOW_RECIPE_MENU, RESET_HEALTH].iter().any(|o| n.contains_key(o)) || exchanges_chips(data, data.unit(u))
    };
    let mut out: BTreeSet<FormId> = data.infos.iter().filter(|(_, d)| d.begin.into_iter().chain(d.end).any(calls)).map(|(i, _)| *i).collect();
    // A doctor's services (`crate::online::services`).
    out.extend(doctors.iter().copied());
    loop {
        let topics: BTreeSet<FormId> = out.iter().filter_map(|i| data.infos.get(i)?.topic).collect();
        let more: Vec<FormId> = data.infos.iter().filter(|(i, d)| !out.contains(i) && d.choices.iter().any(|t| topics.contains(t))).map(|(i, _)| *i).collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more);
    }
}

/// One of players 2–4 as saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OnlineCharacter {
    /// The player's number, [`FIRST_ONLINE_SLOT`]..=[`MAX_PLAYERS`].
    pub slot: u8,
    /// The character's actor as the simulation keeps the player's: base form, cell,
    /// position and rotation, inventory (equipped items and their condition), the
    /// S.P.E.C.I.A.L. the world holds, scale, equip locks.
    pub actor: RefState,
    /// Heading and view pitch, degrees (the player's are in the save header's place).
    #[serde(default)]
    pub heading_deg: f32,
    #[serde(default)]
    pub pitch_deg: f32,
    /// Health and every other actor value (base, permanent and temporary modifiers,
    /// damage), dead, unconscious, factions, level: what `Game::extra` holds for the
    /// player's reference.
    #[serde(default, skip_serializing_if = "is_default_extra")]
    pub extra: RefExtra,
    /// Name, look and progression ([`Character`]).
    pub character: Character,
    /// Magic effects active on the character (aid items, abilities, worn enchantments,
    /// radiation and need stages' effects). `target` is written as the game's own player
    /// was when the effect was taken; it names this character, not that player.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<ActiveEffect>,
}

fn is_default_extra(e: &RefExtra) -> bool {
    *e == RefExtra::default()
}

/// What [`PlayerState`] holds that belongs to one character and not to the shared game:
/// who the character is and how it has grown. The fields have [`PlayerState`]'s names
/// and meanings. Left shared (in [`PlayerState`] only): map markers and fast travel,
/// dialogue topics, reputation and crimes, factions the player is an enemy of,
/// challenges, achievements, casino winnings and bans, the controls scripts disabled,
/// hardcore, the character-generation flag, Pip-Boy display switches.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Character {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub female: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub look: Option<crate::chargen::Look>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub race: Option<FormId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub level: Option<i32>,
    #[serde(default)]
    pub xp: f64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub perks: BTreeMap<FormId, u8>,
    #[serde(skip_serializing_if = "BTreeSet::is_empty", default)]
    pub tag_skills: BTreeSet<u16>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub tag_slots: BTreeMap<u8, u16>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub skill_points: BTreeMap<u16, f64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub need_stages: BTreeMap<u16, FormId>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub misc_stats: BTreeMap<u16, f64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub dead_count: BTreeMap<FormId, u32>,
    /// Notes and holotapes the character carries in its Pip-Boy.
    #[serde(skip_serializing_if = "BTreeSet::is_empty", default)]
    pub notes: BTreeSet<FormId>,
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub power_armor: bool,
    #[serde(skip_serializing_if = "crate::caravan::CaravanState::is_empty", default)]
    pub caravan: crate::caravan::CaravanState,
    /// Net winnings and the levels reached at each casino: an online server's, which keeps
    /// them with the character (online-server.md §26.6).
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub casino_earnings: BTreeMap<FormId, i64>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty", default)]
    pub casino_levels: BTreeMap<FormId, i32>,
    /// The character's stable ID: it travels with the character into its own save.
    #[serde(skip_serializing_if = "crate::game::is_zero_u64", default)]
    pub character_id: u64,
}

impl Character {
    /// The character part of the game's own player.
    pub fn of(p: &PlayerState) -> Character {
        Character {
            name: p.name.clone(),
            female: p.female,
            look: p.look.clone(),
            race: p.race,
            level: p.level,
            xp: p.xp,
            perks: p.perks.clone(),
            tag_skills: p.tag_skills.clone(),
            tag_slots: p.tag_slots.clone(),
            skill_points: p.skill_points.clone(),
            need_stages: p.need_stages.clone(),
            misc_stats: p.misc_stats.clone(),
            dead_count: p.dead_count.clone(),
            notes: p.notes.clone(),
            power_armor: p.power_armor,
            caravan: p.caravan.clone(),
            casino_earnings: p.casino_earnings.clone(),
            casino_levels: p.casino_levels.clone(),
            character_id: p.character_id,
        }
    }
}

impl Character {
    /// Put this character on the game's own player (the inverse of [`Character::of`]):
    /// the fields that are the character's; the rest of `p` (reputation, notes read,
    /// achievements and the like) stays as it is.
    pub fn put_on(&self, p: &mut PlayerState) {
        p.name = self.name.clone();
        p.female = self.female;
        p.look = self.look.clone();
        p.race = self.race;
        p.level = self.level;
        p.xp = self.xp;
        p.perks = self.perks.clone();
        p.tag_skills = self.tag_skills.clone();
        p.tag_slots = self.tag_slots.clone();
        p.skill_points = self.skill_points.clone();
        p.need_stages = self.need_stages.clone();
        p.misc_stats = self.misc_stats.clone();
        p.dead_count = self.dead_count.clone();
        p.notes = self.notes.clone();
        p.power_armor = self.power_armor;
        p.caravan = self.caravan.clone();
        p.casino_earnings = self.casino_earnings.clone();
        p.casino_levels = self.casino_levels.clone();
        p.character_id = self.character_id;
    }
}

impl crate::game::GameSnapshot {
    /// An online guest's save (private fork): this snapshot is the guest's own game as it
    /// was when it joined another player's world, and `now` is the game as it is in that
    /// world. The result is this game with the player's character as `now` has it (the
    /// actor's inventory, equipped items and S.P.E.C.I.A.L., health and every other
    /// actor value, level, XP, perks, skills, needs, statistics, notes, Caravan cards,
    /// the effects on the player, play time), and everything else as this one has it:
    /// the player's cell, position and rotation, the world, quests, globals and time.
    /// So a guest comes back to its own game where it left it, with what it gained.
    pub fn with_character_of(mut self, now: &crate::game::GameSnapshot) -> crate::game::GameSnapshot {
        let p = FormId::PLAYER_REF;
        if let Some(mut actor) = now.sim.refs.get(&p).cloned() {
            if let Some(old) = self.sim.refs.get(&p) {
                actor.cell = old.cell;
                actor.pos = old.pos;
                actor.rot = old.rot;
            }
            self.sim.refs.insert(p, actor);
        }
        match now.extra.get(&p) {
            Some(e) => {
                self.extra.insert(p, e.clone());
            }
            None => {
                self.extra.remove(&p);
            }
        }
        Character::of(&now.player).put_on(&mut self.player);
        // The player's effects as they are now, numbered after this game's own.
        self.effects.retain(|e| e.target != p);
        let mut next = self.next_effect.max(now.next_effect);
        for e in now.effects.iter().filter(|e| e.target == p) {
            let mut e = e.clone();
            e.id = next;
            next += 1;
            self.effects.push(e);
        }
        self.next_effect = next;
        self.time = self.time.max(now.time);
        self.menu_time = self.menu_time.max(now.menu_time);
        self.sim.next_dynamic = self.sim.next_dynamic.max(now.sim.next_dynamic);
        self
    }
}

impl OnlineCharacter {
    /// Put this player on the game's own player (an online server's character coming
    /// back, docs/design/online-server.md §5.3, P7): its actor (inventory, equipped
    /// items, S.P.E.C.I.A.L., scale) but where the player stands now, its actor values and
    /// state, its character, and its effects (numbered after the game's own). The inverse
    /// of [`OnlineCharacter::copy_of_player`].
    pub fn put_on_game(&self, g: &mut Game) -> Result<(), String> {
        self.put_on_actor(g, FormId::PLAYER_REF)?;
        self.character.put_on(&mut g.player);
        Ok(())
    }

    /// Put this player's actor part on `reference`, any actor of the world (an online
    /// server's stand-in for the player, docs/design/online-server.md §25 "Server
    /// authority"): its inventory, equipped items, S.P.E.C.I.A.L. and scale, but where
    /// `reference` stands now, its base form and its enabled and deleted flags; its actor
    /// values and state (`Game::extra`); its effects, aimed at `reference` and numbered
    /// after the game's own. The [`Character`] (name, look, level, XP, perks, skills) has
    /// no place on an actor that is not the game's own player ([`PlayerState`] is that
    /// player's only): [`OnlineCharacter::put_on_game`] puts it on the player, a caller with
    /// another actor keeps it beside.
    pub fn put_on_actor(&self, g: &mut Game, reference: FormId) -> Result<(), String> {
        let here = g.world.get(reference).map_err(|e| e.to_string())?;
        let (enabled, deleted) = (here.enabled(), here.deleted());
        let mut actor = self.actor.clone();
        (actor.base, actor.cell, actor.pos, actor.rot) = (here.base, here.cell, here.pos, here.rot);
        // An actor other than the player (an online server's stand-in) wears its equipped
        // items, what its player put on, not an NPC's choice of what it carries
        // (online-server.md §26.39).
        actor.outfitted = actor.outfitted || reference != FormId::PLAYER_REF;
        *here = actor;
        g.world.set_enabled(reference, enabled).map_err(|e| e.to_string())?;
        g.world.set_deleted(reference, deleted).map_err(|e| e.to_string())?;
        g.extra.insert(reference, self.extra.clone());
        g.effects.retain(|e| e.target != reference);
        for e in &self.effects {
            let mut e = e.clone();
            e.id = g.next_effect;
            e.target = reference;
            g.next_effect += 1;
            g.effects.push(e);
        }
        Ok(())
    }

    /// Player `slot` as a copy of the game's own player now (its actor, values, effects
    /// and character); `None` before the player's actor exists in the world.
    pub fn copy_of_player(g: &Game, slot: u8) -> Option<OnlineCharacter> {
        let mut p = OnlineCharacter::copy_of_actor(g, FormId::PLAYER_REF, slot)?;
        p.character = Character::of(&g.player);
        Some(p)
    }

    /// Player `slot` as a copy of `reference` now, any actor of the world (the inverse of
    /// [`OnlineCharacter::put_on_actor`]): its actor, values and effects, the effects written
    /// aimed at the game's own player as the save format keeps them; the [`Character`] is
    /// left empty (an actor other than the player has none: the caller fills it). `None`
    /// when `reference` is not in the world.
    pub fn copy_of_actor(g: &Game, reference: FormId, slot: u8) -> Option<OnlineCharacter> {
        let actor = g.world.peek(reference)?.clone();
        Some(OnlineCharacter {
            slot,
            actor,
            heading_deg: 0.0,
            pitch_deg: 0.0,
            extra: g.extra.get(&reference).cloned().unwrap_or_default(),
            character: Character::default(),
            effects: g
                .effects
                .iter()
                .filter(|e| e.target == reference)
                .map(|e| ActiveEffect { target: FormId::PLAYER_REF, ..e.clone() })
                .collect(),
        })
    }
}

/// Why a list of online players cannot be kept.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RosterError {
    #[error("online player slot {0}: slots are {FIRST_ONLINE_SLOT} to {MAX_PLAYERS}")]
    BadSlot(u8),
    #[error("online player slot {0} given twice")]
    Twice(u8),
}

/// Check a list of online players and put it in slot order.
pub fn checked(mut players: Vec<OnlineCharacter>) -> Result<Vec<OnlineCharacter>, RosterError> {
    players.sort_by_key(|p| p.slot);
    for (i, p) in players.iter().enumerate() {
        if !(FIRST_ONLINE_SLOT..=MAX_PLAYERS).contains(&p.slot) {
            return Err(RosterError::BadSlot(p.slot));
        }
        if i > 0 && players[i - 1].slot == p.slot {
            return Err(RosterError::Twice(p.slot));
        }
    }
    Ok(players)
}

impl Game<'_> {

    /// Player `slot` (2–4), when the game has one.
    pub fn online_player(&self, slot: u8) -> Option<&OnlineCharacter> {
        self.online.iter().find(|p| p.slot == slot)
    }

    /// Put in (or replace) the player of `p.slot`.
    pub fn set_online_player(&mut self, p: OnlineCharacter) -> Result<(), RosterError> {
        let mut all: Vec<OnlineCharacter> = self.online.iter().filter(|q| q.slot != p.slot).cloned().collect();
        all.push(p);
        self.online = checked(all)?;
        Ok(())
    }

    /// Take player `slot` out of the game.
    pub fn remove_online_player(&mut self, slot: u8) -> Option<OnlineCharacter> {
        let i = self.online.iter().position(|p| p.slot == slot)?;
        Some(self.online.remove(i))
    }

    /// The lines an online guest may choose ([`Game::is_remote_client`]), found once: those whose
    /// result scripts open the barter menu, deal a game of Caravan or exchange a casino's
    /// chips (a cashier, `exchanges_chips`), and those whose choices lead to one [design:
    /// a guest trades, plays and buys or cashes in chips, and leaves the quests to the
    /// host; owner 2026-11-05: the cashiers, nothing more].
    pub fn guest_lines(&self) -> &BTreeSet<FormId> {
        self.guest_lines.get_or_init(|| guest_lines(self.data, &self.online_services().lines))
    }

    pub fn in_another_players_talk(&self, actor: FormId) -> bool {
        let actor = self.talker(actor).0;
        let own = self.dialogue.as_ref().map(|c| self.talker(c.actor).0);
        own != Some(actor) && self.online_talking.iter().any(|t| self.talker(*t).0 == actor)
    }

    /// A guest: `actor`, dead in this game and alive in the host's world, stands up again
    /// here (nvforever `online::place_like_host`), and its death is taken back while in the
    /// host's world ([`Game::online_deaths_taken_back`]), so GetDeadCount reads as it does
    /// in the world being played: guest B, whose own save had killed the Goodsprings
    /// Powder Gangers, marked none of VMS16 objective 70's targets, each conditioned on
    /// GetDeadCount of its ganger's base being 0 [observed: FalloutNV.esm QUST VMS16
    /// QSTA/CTDA; run 2026-11-14]. The count itself stays, for the guest's own game. A
    /// script's ResurrectActor keeps the count [hypothesis].
    pub fn online_revive(&mut self, actor: FormId) {
        if let Some(b) = crate::functions::base_of(self, actor) {
            let counted = self.player.dead_count.get(&b).copied().unwrap_or(0);
            let back = self.online_deaths_taken_back.entry(b).or_default();
            if *back < counted {
                *back += 1;
            }
        }
        self.resurrect(actor, false);
    }

    /// The deaths of `base` GetDeadCount reads: the player's count less those an online
    /// guest took back ([`Game::online_revive`]).
    pub fn dead_count(&self, base: FormId) -> u32 {
        let counted = self.player.dead_count.get(&base).copied().unwrap_or(0);
        counted.saturating_sub(self.online_deaths_taken_back.get(&base).copied().unwrap_or(0))
    }

    /// Whether a guest's conversation with `actor` would offer anything but Goodbye.
    pub fn guest_can_talk(&mut self, actor: FormId) -> bool {
        let Some(greeting) = self.data.greeting else { return false };
        let goodbye = self.data.goodbye;
        self.guest_opening(actor, greeting).iter().any(|c| Some(c.topic) != goodbye)
    }

    /// What a guest's conversation with `actor` opens on: the choices of the line of
    /// `topic` (the greeting) the actor would say, the first it can say (no random draw),
    /// whose words the guest does not hear; with no such line, or one without choices, the
    /// choices `topic` offers by itself (the top-level topics). That is what a player
    /// alone gets ([`Game::build_choices`]: a line's own choices replace the top-level
    /// list). Many vendors offer their trade only in the line's choices: Genaro's "Need
    /// some grub?" greeting (INFO 0012936A) lists the topic whose line opens his barter
    /// menu (0012936A's choices, VFreeformFreesideVFSGenaroTopic000) [observed:
    /// FalloutNV.esm], and no top-level topic does, so a guest was offered nothing (queue
    /// 2026-11-07 items 31, 39, 47).
    ///
    /// Never both. Long 15's Black Chip cashier is in the game's
    /// VCasinoCashierDialogueFaction, the one condition of the vanilla cashiers'
    /// top-level exchange topics, and its greeting (INFO 06004662) lists its own exchange.
    /// A guest got both: "exchange caps for chips" twice, and Legion money, which the
    /// Black Chip does not take [observed: Long15Reloaded.esm NPC_ 060045E7 SNAM 001584D7;
    /// FalloutNV.esm vDialogueCasinoCashiervCashierTheTopsTopic009, 022 and 030, each
    /// GetInFaction 001584D7; laptop online run 2026-11-15 14:00, six choices where the
    /// same cashier alone offers three].
    pub(crate) fn guest_opening(&mut self, actor: FormId, topic: FormId) -> Vec<crate::dialogue::Choice> {
        let data = self.data;
        self.note_addictions();
        let said = data.lines_tried(topic).iter().copied().find(|&i| self.can_say(actor, Some(FormId::PLAYER_REF), i));
        let Some(def) = said.and_then(|i| data.infos.get(&i)).filter(|d| !d.choices.is_empty()) else {
            return self.build_choices(actor, topic, &InfoDef::default());
        };
        let mut out = self.build_choices(actor, topic, def);
        // Goodbye last.
        let goodbye = data.goodbye;
        out.sort_by_key(|c| Some(c.topic) == goodbye);
        out
    }

    /// A guest's choices: only [`Game::guest_lines`], and Goodbye: the game's GOODBYE
    /// topic, or a line of the speaker's own that only takes leave ([`only_takes_leave`]),
    /// as a mod's cashier ends its talk: the Black Chip's "I need to get going." is
    /// ALBakerCashierGoodbye, a topic of Long 15's, its line flagged Goodbye with no script
    /// [observed: Long15Reloaded.esm INFO 06004667; overnight queue 2026-11-14 19:08, the
    /// owner: "guests cant buy chips or say goodbye to this guuy"]. The game's GOODBYE is
    /// added only where the speaker offers no way out of its own.
    pub(crate) fn guest_choices(&mut self, actor: FormId, mut out: Vec<crate::dialogue::Choice>) -> Vec<crate::dialogue::Choice> {
        let data = self.data;
        let goodbye = data.goodbye;
        let lines = self.guest_lines();
        let leaves = |c: &crate::dialogue::Choice| Some(c.topic) == goodbye || data.infos.get(&c.info).is_some_and(|d| only_takes_leave(data, d));
        out.retain(|c| lines.contains(&c.info) || leaves(c));
        // An online server's merchant always trades (`crate::online::traders`): its entry goes
        // before the way out.
        if let Some(trade) = self.merchant_trade_choice(actor, &out) {
            let at = out.iter().position(leaves).unwrap_or(out.len());
            out.insert(at, trade);
        }
        if let Some(bye) = goodbye.filter(|_| !out.iter().any(leaves)) {
            out.extend(self.offer_topic(actor, bye));
        }
        out
    }

    /// A replication guest's own script started (`started`) or stopped quest `q`: a story
    /// quest it started runs its script here until it stops ([`Game::guest_own_quests`]).
    /// True when the set changed; nothing off a replication guest.
    pub fn guest_own_quest(&mut self, q: FormId, started: bool) -> bool {
        if !self.world_logic_off {
            return false;
        }
        if started {
            self.guest_own_quests.insert(q)
        } else {
            self.guest_own_quests.remove(&q)
        }
    }

    /// Whether `r` is another player's actor in an online game being played
    /// ([`Game::online_actors`]).
    pub fn is_online_actor(&self, r: FormId) -> bool {
        self.online_actors.contains_key(&r)
    }

    /// Whether `event` on `r`'s own script is left to the host's world in an online
    /// guest's game: `r` is an NPC or creature placed in the world (ACHR, ACRE), not the
    /// player's teammate, and the block is not OnActivate (the guest's own use of it).
    /// The host's world runs its NPCs (a guest's actors' AI is off and they follow the
    /// host's, nvforever `online`); their scripts' GameMode, OnDeath, OnHit and the rest
    /// run there, on the host's story. Run here as well they act on the guest's own
    /// story: Jed's GameMode (Honest Hearts SCPT 0x01009F67) shows "Jed's Dead, Baby!"
    /// and fails Happy Trails (stage 255) when he is dead before its stage 100, and in a
    /// guest's game that has not taken the trip the host's ambush is exactly that
    /// (overnight item 68, 2026-11-07) [observed: `fnvtool script decompile`; design].
    pub fn host_runs_script_of(&self, r: FormId, event: u16) -> bool {
        self.is_remote_client
            && event != crate::game::event::ON_ACTIVATE
            && r != FormId::PLAYER_REF
            && self.world.placed.get(r).is_some_and(|p| &p.sig == b"ACHR" || &p.sig == b"ACRE")
            && !self.is_teammate(r)
    }

    /// `r`'s script is one of the random encounters every player sets off ([`ONLINE_ENCOUNTERS`]),
    /// with other players in the game.
    pub fn online_encounter(&self, r: FormId) -> bool {
        !self.online_actors.is_empty() && self.ref_script(r).is_some_and(|s| ONLINE_ENCOUNTERS.contains(&s.0))
    }

    /// Where `r` is: its cell's space (worldspace or interior) and position.
    pub(crate) fn space_pos(&self, r: FormId) -> Option<(FormId, [f32; 3])> {
        let s = self.world.peek(r)?;
        let c = s.cell?;
        Some((self.world.placed.world_of(c).unwrap_or(c), s.pos))
    }

    /// The player nearest `t`, the host's own or another player's actor, and its
    /// distance (`None`: `t` is nowhere, or no player is in its space).
    pub fn nearest_player(&self, t: FormId) -> Option<(FormId, f32)> {
        let (space, at) = self.space_pos(t)?;
        std::iter::once(FormId::PLAYER_REF)
            .chain(self.online_actors.keys().copied())
            .filter_map(|p| self.space_pos(p).filter(|(s, _)| *s == space).map(|(_, q)| (p, (0..3).map(|i| (q[i] - at[i]).powi(2)).sum::<f32>().sqrt())))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The distance from `t` to the nearest player ([`Game::nearest_player`]).
    pub fn nearest_player_distance(&self, t: FormId) -> Option<f32> {
        self.nearest_player(t).map(|(_, d)| d)
    }

    /// Whether `is_in` holds for any player, the host's own or another player's actor.
    pub fn any_player(&self, mut is_in: impl FnMut(&Self, FormId) -> bool) -> bool {
        std::iter::once(FormId::PLAYER_REF).chain(self.online_actors.keys().copied()).collect::<Vec<_>>().into_iter().any(|p| is_in(self, p))
    }

    /// `r`, or the player for another player's actor: whom the world's actors take it
    /// for in friendship and enmity [design: the players are one side].
    pub fn as_player(&self, r: FormId) -> FormId {
        if self.is_online_actor(r) {
            FormId::PLAYER_REF
        } else {
            r
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_online_encounter_script_is_listed_once() {
        let mut v = super::ONLINE_ENCOUNTERS.to_vec();
        v.sort_unstable();
        v.dedup();
        assert_eq!(v.len(), super::ONLINE_ENCOUNTERS.len());
    }
}
