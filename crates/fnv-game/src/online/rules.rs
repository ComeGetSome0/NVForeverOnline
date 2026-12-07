//! An online server's checks of a player's progression by the game's own rules
//! (docs/design/online-server.md §25, server authority, stage 3). The rules are written
//! for the game's own player (`0x14`, `PlayerState`), so the server puts the character
//! on that player for the check ([`OnlineCharacter::as_player`]) and puts its own back after:
//! the level-up menu's sheets (`crate::levelup`), the perks' requirements
//! (`crate::chargen::requirements_met`), the experience perks (`crate::experience::award`)
//! and karma (`Game::change_karma`) all run as they do in a player's game.

use crate::online::character::OnlineCharacter;
use crate::game::Game;
use crate::levelup::{self, PerkSheet, SkillSheet};
use crate::data::PerkEffect;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

/// What a player chose in its level-up menu (sent to the server).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LevelUpChoice {
    /// The level reached.
    pub level: i32,
    /// Each skill's gain (skill, points), as the menu's `SkillSheet::gains` gives them.
    pub skills: Vec<(u16, i32)>,
    /// The perks taken.
    pub perks: Vec<FormId>,
}

impl OnlineCharacter {
    /// Run `f` with this character as the game's own player, then put the game's own
    /// player back as it was: `f`'s result and the character as `f` left it (its actor,
    /// values, effects and [`crate::online::character::Character`]; where it stands is this
    /// character's).
    pub fn as_player<R>(&self, g: &mut Game, f: impl FnOnce(&mut Game) -> R) -> Result<(R, OnlineCharacter), String> {
        let own = OnlineCharacter::copy_of_player(g, self.slot).ok_or("the game has no player of its own")?;
        let own_state = g.player.clone();
        // The character is the player for the call: on a server with no player of its own a
        // condition run on `0x14` would name nobody (`Game::as_subject`), so every perk
        // with a requirement would be refused and every perk's effect with a condition
        // left out [observed: the owner's server log of 2026-12-02, Retention (INT 5)
        // refused].
        let none = std::mem::replace(&mut g.no_player, false);
        let subject = g.subject.take();
        let done = (|| {
            self.put_on_game(g)?;
            g.sync_player_level();
            let r = f(g);
            let mut after = OnlineCharacter::copy_of_player(g, self.slot).ok_or("the player is gone")?;
            (after.actor.cell, after.actor.pos, after.actor.rot, after.heading_deg, after.pitch_deg) = (self.actor.cell, self.actor.pos, self.actor.rot, self.heading_deg, self.pitch_deg);
            Ok((r, after))
        })();
        let back = own.put_on_game(g);
        g.player = own_state;
        g.sync_player_level();
        (g.no_player, g.subject) = (none, subject);
        back?;
        done
    }
}

/// Whether gaining `perk`'s next rank opens the attributes page (a Quest + Stage effect,
/// Intense Training's [observed: docs/spec-notes/levelup.md §8]): one attribute point the
/// player may then give.
fn gives_special_point(g: &Game, perk: FormId, rank_after: u8) -> bool {
    g.data.perks.get(&perk).is_some_and(|p| p.entries.iter().any(|e| u16::from(e.rank) + 1 == u16::from(rank_after) && matches!(e.effect, PerkEffect::QuestStage { .. })))
}

/// Take `up` on the game's own player (the character put on it, [`OnlineCharacter::as_player`])
/// by the level-up menu's rules: the next level, earned by experience and under the cap;
/// the skill points as the menu gives them (Intelligence, Educated...), each spent, no
/// skill over its most; the perks due, each one the menu offers. The quest stages a perk
/// sets are not run here (the player's game ran them); the abilities follow the ranks.
/// `Ok`: the attribute points the perks taken give (Intense Training's). A refusal may
/// leave the player part-way: the caller discards it ([`OnlineCharacter::as_player`]'s copy).
pub fn take_level_up(g: &mut Game, up: &LevelUpChoice) -> Result<u8, String> {
    let level = g.player_level() as i32;
    if up.level != level + 1 {
        return Err(format!("level {} after level {level}", up.level));
    }
    if up.level > crate::experience::max_level(g) {
        return Err(format!("level {} is over the cap", up.level));
    }
    let need = crate::experience::xp_for_level(g, up.level);
    if g.player.xp < need {
        return Err(format!("{} XP, level {} needs {need}", g.player.xp, up.level));
    }
    g.player.level = Some(up.level);
    g.sync_player_level();
    let mut sheet = SkillSheet::of_player(g, up.level);
    for &(skill, gain) in &up.skills {
        let i = sheet.skills.iter().position(|&s| s == skill).ok_or(format!("skill {skill} is not in the menu"))?;
        let start = sheet.value(i);
        while sheet.value(i) - start < gain {
            if !sheet.raise(i) {
                return Err(format!("skill {skill} cannot gain {gain}"));
            }
        }
        if sheet.value(i) - start != gain {
            return Err(format!("skill {skill} gains {} for its points, not {gain}", sheet.value(i) - start));
        }
    }
    if !sheet.complete() {
        return Err(format!("{} skill points left", sheet.remaining()));
    }
    sheet.apply(g);
    let due = levelup::perk_due(g, up.level);
    let mut perks = PerkSheet::of_player(g, up.level);
    if !due {
        perks.count = 0;
    }
    for &p in &up.perks {
        if !perks.toggle(p) {
            return Err(format!("perk {p} cannot be taken at level {}", up.level));
        }
    }
    if !perks.complete() {
        return Err("a perk is due and none was taken".into());
    }
    let mut points = 0u8;
    for &p in &up.perks {
        let rank = {
            let r = g.player.perks.entry(p).or_default();
            *r = r.saturating_add(1);
            *r
        };
        if gives_special_point(g, p, rank) {
            points = points.saturating_add(1);
        }
    }
    g.sync_actor_effects(FormId::PLAYER_REF);
    Ok(points)
}

/// One attribute point given (`code`, Strength to Luck), on the game's own player: it
/// must be below 10.
pub fn raise_special(g: &mut Game, code: u16) -> Result<(), String> {
    if !crate::actor_values::SPECIALS.contains(&code) {
        return Err(format!("{code} is no attribute"));
    }
    let mut s = crate::chargen::SpecialSheet::of_player(g);
    let i = usize::from(code - crate::actor_values::STRENGTH);
    s.total = s.values.iter().sum::<i32>() + 1;
    if !s.raise(i) {
        return Err(format!("attribute {code} is at its most"));
    }
    s.apply(g);
    Ok(())
}

/// What the game's own player's progression holds that its rules would not have given
/// (a character kept before the server checked progressions): the level against the
/// experience, the attributes, the skill points spent at level-ups, the perks against
/// the level. Each a line for the audit; none is changed.
pub fn suspect(g: &mut Game) -> Vec<String> {
    let mut out = Vec::new();
    let level = g.player_level() as i32;
    let need = crate::experience::xp_for_level(g, level);
    if g.player.xp < need {
        out.push(format!("level {level} with {} XP, which needs {need}", g.player.xp));
    }
    if level > crate::experience::max_level(g) {
        out.push(format!("level {level} over the cap"));
    }
    let special = crate::chargen::SpecialSheet::of_player(g).values;
    if let Some(v) = special.iter().find(|v| !(crate::chargen::SPECIAL_MIN..=crate::chargen::SPECIAL_MAX).contains(*v)) {
        out.push(format!("an attribute at {v}"));
    }
    // Intense Training's points, one a rank, on top of character creation's.
    let trained: i32 = g.player.perks.iter().filter(|(p, _)| g.data.perks.get(p).is_some_and(|d| d.entries.iter().any(|e| matches!(e.effect, PerkEffect::QuestStage { .. })))).map(|(_, r)| i32::from(*r)).sum();
    let sum: i32 = special.iter().sum();
    if sum > crate::chargen::SPECIAL_POINTS + trained {
        out.push(format!("attributes adding up to {sum}, more than {} and {trained} trained", crate::chargen::SPECIAL_POINTS));
    }
    // Skill points: at most what every level since 2 gave at today's Intelligence and perks
    // [hypothesis: a bound, not the sum the menus gave; Intelligence may have risen].
    let given: i32 = (2..=level).map(|l| levelup::points_for(g, l)).sum();
    let spent = g.player.skill_points.values().sum::<f64>().round() as i32;
    if spent > given {
        out.push(format!("{spent} skill points spent at level-ups, {given} given by level {level}"));
    }
    let every = crate::combat::setting(g, "iLevelsPerPerk", f64::from(levelup::DEFAULT_LEVELS_PER_PERK)).max(1.0) as i32;
    let mut ranks = 0;
    for (p, r) in &g.player.perks {
        let Some(d) = g.data.perks.get(p) else { continue };
        if d.is_trait || d.min_level == 0 {
            continue;
        }
        if i32::from(d.min_level) > level {
            out.push(format!("perk {} of level {} at level {level}", d.name, d.min_level));
        }
        ranks += i32::from(*r);
    }
    let allowed = level / every * g.tweaks.perks_per_level.max(1) as i32;
    if ranks > allowed {
        out.push(format!("{ranks} perk ranks, {allowed} by level {level}"));
    }
    out
}
