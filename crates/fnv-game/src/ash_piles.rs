//! Ash and goo piles (docs/spec-notes/ash-piles.md): what an energy weapon's critical
//! kill leaves of the body.
//!
//! - A weapon's critical effect (WEAP CRDT: an actor effect and the On Death flag) is
//!   applied to the one hit by a critical hit; with On Death only when that hit kills
//!   ([`Game::apply_crit_effect`]; §1).
//! - The shipped critical effects that disintegrate (the laser's and the alien
//!   weapons' Disintegration, the plasma weapons' Gooification) are Script effects whose
//!   scripts do the rest: SetCriticalStage …Start, the effect shaders, then
//!   `AttachAshPile` and SetCriticalStage …End, which culls the body
//!   (`functions::objects::set_critical_stage`; §2).
//! - `AttachAshPile [type]` places the pile activator at the actor ([`Game::attach_ash_pile`]);
//!   activating the pile opens the dead actor's inventory (the engine's activation,
//!   [`Game::ash_pile_source`]; §3).
//! - An online server takes the piles away again ([`Game::ash_piles_lying`],
//!   [`Game::clear_ash_pile`]; online-server.md §26.311). In the original's rules here a pile
//!   lies until its actor is alive again.

use crate::game::Game;
use fnv_sim::FormId;

/// `DefaultAshPile1` "Ash Pile" (ACTI, `Effects\AshPile01.NIF`) [observed: FalloutNV.esm
/// 0000001B]; found by Editor ID first.
pub const ASH_PILE: FormId = FormId(0x0000_001B);
/// `DefaultAshPile2` "Goo Pile" (ACTI, `Effects\GooPile01.NIF`) [observed: FalloutNV.esm
/// 00000022].
pub const GOO_PILE: FormId = FormId(0x0000_0022);

/// What a critical effect did ([`Game::apply_crit_effect`]).
#[derive(Debug, Clone, PartialEq)]
pub enum CritEffect {
    /// Its effects started (their ids).
    Applied(Vec<u32>),
    /// An On Death effect on a hit that did not kill.
    NotKilled,
    /// The target was already dead, cannot be harmed, or is the player.
    NotApplied,
}

/// What a lying pile is of ([`Game::ash_piles_lying`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PileOf {
    /// A dead actor that is still in the world, with nothing left on it (`empty`) or not, or
    /// with a quest item (`quest`).
    Body { actor: FormId, empty: bool, quest: bool },
    /// An actor that is alive again, taken away, or has another pile.
    Gone(FormId),
    /// Nobody known: a script placed it, or its actor was made anew without it.
    Unknown,
}

impl Game<'_> {
    /// The ash and goo piles made at run time that lie in the world, and what each is of:
    /// those AttachAshPile left, by their link, and any other of the two pile activators.
    /// One a plugin places is not among them.
    pub fn ash_piles_lying(&self) -> Vec<(FormId, PileOf)> {
        let bases = [self.ash_pile_base(1), self.ash_pile_base(2)];
        self.world
            .non_actor_created()
            .filter(|(_, s)| !s.deleted())
            .filter_map(|(pile, s)| {
                let Some(actor) = self.ash_pile_source(pile) else {
                    return bases.contains(&s.base).then_some((pile, PileOf::Unknown));
                };
                let body = self.world.peek(actor).filter(|b| !b.deleted());
                let its = self.extra.get(&actor).and_then(|e| e.ash_pile) == Some(pile);
                Some((pile, match body {
                    Some(b) if its && self.is_dead(actor) => PileOf::Body { actor, empty: b.inventory.as_ref().is_some_and(|i| i.is_empty()), quest: self.holds_quest_item(actor) },
                    _ => PileOf::Gone(actor),
                }))
            })
            .collect()
    }

    /// A player's game on a server: `actor` is gone to ash or goo as in the server's world
    /// (`culled`) or not, and `pile` lies for it (online-server.md §26.311). Which of the two
    /// it was is the pile's look alone; the stage kept is DisintegrateEnd. Whether it changed
    /// anything.
    pub fn set_ash(&mut self, actor: FormId, culled: bool, pile: Option<FormId>) -> bool {
        let was = self.culled(actor);
        let old = self.extra.get(&actor).and_then(|e| e.ash_pile);
        if (was, old) == (culled, pile) {
            return false;
        }
        let e = self.extra.entry(actor).or_default();
        e.ash_pile = pile;
        if was != culled {
            e.critical_stage = if culled { crate::functions::CRITICAL_DISINTEGRATE_END } else { 0 };
            self.script_looks.critical_changed.push(actor);
        }
        if old != pile {
            // Its old pile's reference may be another's pile by now.
            if let Some(e) = old.and_then(|o| self.extra.get_mut(&o)).filter(|e| e.ash_pile_source == Some(actor)) {
                e.ash_pile_source = None;
            }
            if let Some(p) = pile {
                self.extra.entry(p).or_default().ash_pile_source = Some(actor);
            }
        }
        true
    }

    /// Take `pile` away, on the screen too. Its actor stays as it is, with no pile.
    pub fn clear_ash_pile(&mut self, pile: FormId) -> bool {
        if self.world.set_deleted(pile, true).is_err() {
            return false;
        }
        if let Some(e) = self.ash_pile_source(pile).and_then(|a| self.extra.get_mut(&a)).filter(|e| e.ash_pile == Some(pile)) {
            e.ash_pile = None;
        }
        self.script_looks.critical_changed.push(pile);
        true
    }

    /// The pile base `AttachAshPile type` places: 2 the goo pile, anything else the ash
    /// pile [documented: GECK wiki AttachAshPile, 1 normal ash pile, 2 plasma goo pile;
    /// hypothesis: other numbers give the ash pile].
    pub fn ash_pile_base(&self, kind: i64) -> FormId {
        let (edid, id) = if kind == 2 { ("defaultashpile2", GOO_PILE) } else { ("defaultashpile1", ASH_PILE) };
        self.data.edids.get(edid).copied().unwrap_or(id)
    }

    /// `actor.AttachAshPile [type]`: the pile is placed where the actor is, turned as it
    /// is (upright, its heading), and linked to it both ways (`RefExtra::ash_pile`,
    /// `ash_pile_source`) [documented: GECK wiki AttachAshPile "attaches an ash pile to
    /// the calling reference"; JIP's GetAshPileSource returns the actor a pile came from;
    /// hypothesis: the place and the angles]. An actor that has a pile gets no second one
    /// [hypothesis]. When the player killed the actor, Disintegrations counts one
    /// [hypothesis: the statistic's name; misc-stats.md]. Returns the pile.
    pub fn attach_ash_pile(&mut self, actor: FormId, kind: i64) -> Result<FormId, String> {
        let base = self.ash_pile_base(kind);
        self.attach_ash_pile_of(actor, base)
    }

    /// [`Game::attach_ash_pile`] with the pile activator `base` (JIP's AttachAshPileEx,
    /// `crate::nvse_ttw`).
    pub fn attach_ash_pile_of(&mut self, actor: FormId, base: FormId) -> Result<FormId, String> {
        if let Some(p) = self.extra.get(&actor).and_then(|e| e.ash_pile) {
            return Ok(p);
        }
        let s = self.world.get(actor).map_err(|e| e.to_string())?;
        let (cell, pos, rot) = (s.cell, s.pos, [0.0, 0.0, s.rot[2]]);
        let pile = self.create_at(base, cell, pos, rot)?;
        // The player's tweak sizes the pile to the actor [design: docs/design/tweaks.md].
        if self.tweaks.scale_ash_piles {
            let scale = crate::functions::objects::scale_of(self, actor).clamp(0.5, 2.0) as f32;
            if (scale - 1.0).abs() > 1e-3 {
                if let Ok(s) = self.world.get(pile) {
                    s.scale = Some(scale);
                }
            }
        }
        self.extra.entry(actor).or_default().ash_pile = Some(pile);
        self.extra.entry(pile).or_default().ash_pile_source = Some(actor);
        let by_player = self.extra.get(&actor).is_some_and(|e| e.killer == Some(FormId::PLAYER_REF));
        if by_player {
            self.count_stat(crate::misc_stats::DISINTEGRATIONS, 1.0);
        }
        tracing::info!("ash pile: {pile} ({}) replaces the body of {actor} at [{:.0}, {:.0}, {:.0}]", self.data.name(base), pos[0], pos[1], pos[2]);
        Ok(pile)
    }

    /// The actor a pile came from (JIP's GetAshPileSource): activating the pile searches
    /// that actor's inventory.
    pub fn ash_pile_source(&self, pile: FormId) -> Option<FormId> {
        self.extra.get(&pile).and_then(|e| e.ash_pile_source)
    }

    /// A weapon's critical effect `spell` on the one a critical hit struck, after the
    /// hit's damage: with On Death (`on_death`) only when the hit killed (`died`), else on
    /// every critical hit [documented: GECK wiki Weapons, "Crit Effect: The Actor Effect
    /// that is applied to the target on a critical hit … On Death: If checked, the
    /// Critical Effect is only applied when the target is killed"]. An effect for a
    /// living target is not given to a corpse, and the player takes none
    /// [hypothesis: the player's death camera has no culled body; ash-piles.md §1].
    pub fn apply_crit_effect(&mut self, target: FormId, spell: FormId, on_death: bool, died: bool, caster: Option<FormId>) -> CritEffect {
        if target == FormId::PLAYER_REF || self.is_immune(target) {
            return CritEffect::NotApplied;
        }
        if on_death && !died {
            return CritEffect::NotKilled;
        }
        if !on_death && self.is_dead(target) && !died {
            return CritEffect::NotApplied;
        }
        CritEffect::Applied(self.apply_magic_item(target, spell, caster, false))
    }

    /// An actor that left a pile is alive again (ResurrectActor, a respawn): the pile is
    /// removed [hypothesis], on the screen too (`ScriptLooks::critical_changed`).
    pub(crate) fn remove_ash_pile(&mut self, actor: FormId) {
        let Some(pile) = self.extra.get_mut(&actor).and_then(|e| e.ash_pile.take()) else { return };
        let _ = self.world.set_deleted(pile, true);
        self.script_looks.critical_changed.push(pile);
        tracing::info!("ash pile: {pile} removed, {actor} is alive again");
    }
}
