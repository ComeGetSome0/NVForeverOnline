//! Mines, charges, rigged traps and gas clouds of an online server
//! (docs/design/online-server.md §26.306): one of each for everybody, the server's.
//!
//! - **Asked** ([`traps_server`], the commands phase): a player's game tells where a mine or
//!   a charge its player threw came to rest, that its detonator was pressed, a hand on a mine
//!   or a rigged trap and the button of its box, and a gas cloud its own attack reached. Each
//!   is checked against the server's own world (the player's stand-in near and alive, the
//!   thing there, the weapon held or spent) and then done in that world as the stand-in's.
//!   What comes of it reaches every player as the server's world does: the references by the
//!   stream, blasts by the hits.
//! - **Told** ([`traps_out`], before the stream is written): fuses that start
//!   (`Effect::MineLit`), and what the scripts of the server's world took off a player's
//!   health or limbs (a bear trap's teeth), which its stand-in has lost already.
//! - **Paid.** A mine laid costs the one thrown: what the player's game said it spent and no
//!   earlier mine used up, else one off the stand-in at once, as for a shot's hit
//!   ([`super::hits::Hits::pay`]) [design].

use super::checks;
use super::hits::THROWN_WINDOW;
use crate::online::replication::ITEM;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::actor_values::{HEALTH, LIMB_CONDITIONS};
use fnv_game::online::rigs::RigSaid;
use fnv_sim::forms::BaseData;
use fnv_sim::FormId;
use nvf_net::repl::{self, Effect};
use nvf_net::sessions::SessionId;
use nvf_play::combat::RelayedHit;
use nvf_play::mines::{self, Laid, Mines};
use std::collections::{HashMap, HashSet};

/// The mines or charges a player spent and has not laid yet that count for later ones, at
/// most [design: more than anyone has in the air].
const PAID_AHEAD: f32 = 16.0;

/// The traps' boxes open on the players' screens: the trap, and whether its box is the one
/// its OnActivate shows (`Game::answer_rig`).
type Boxes = HashMap<SessionId, (FormId, bool)>;

/// A trap's words as the effect its player takes.
fn says(rig: FormId, s: &RigSaid) -> Effect {
    Effect::RigSays { reference: rig.0, message: s.message.0, numbers: s.numbers.iter().map(|n| *n as f32).collect() }
}

/// What the server's world took off a player, as its game is told.
#[derive(Debug, PartialEq)]
enum Told {
    /// The health: a hit's effect, taken as it is (`EFFECT_LOCATION`).
    Health(f32),
    /// A limb's condition.
    Limb(u8, f32),
}

/// How a harm of `amount` on actor value `av` is told (`None`: nothing to tell).
fn told(av: u16, amount: f64) -> Option<Told> {
    let amount = amount as f32;
    if !amount.is_finite() || amount <= 0.0 {
        None
    } else if av == HEALTH {
        Some(Told::Health(amount))
    } else {
        LIMB_CONDITIONS.contains(&av).then_some(Told::Limb(av as u8, amount))
    }
}

/// The server: what its players did with mines, traps and gas clouds since the last frame,
/// each checked and done in its world (module notes).
#[allow(clippy::too_many_arguments)]
pub(super) fn traps_server(
    time: Res<Time>,
    online_state: Res<OnlineState>,
    (mut vet, mut srepl, mut chars): (ResMut<crate::online::ServerChecks>, ResMut<crate::online::ServerReplication>, ResMut<crate::online::ServerCharacters>),
    sessions: Res<crate::online::Sessions>,
    sim: Option<ResMut<nvf_play::sim::SimState>>,
    script: Option<ResMut<nvf_play::script::ScriptState>>,
    combat: Option<Res<nvf_play::combat::Combat>>,
    mut mines: ResMut<Mines>,
    mut changed: MessageWriter<nvf_play::RefChanged>,
    (mut boxes, mut rng): (Local<Boxes>, Local<Option<super::loot::Rng>>),
) {
    mines.guest = false;
    mines.players_spared = !online_state.friendly_fire;
    // A world loading: what the players did waits in its queue.
    let (Some(mut sim), Some(mut script), Some(c)) = (sim, script, combat) else { return };
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else {
        srepl.stream.traps_asked.clear();
        boxes.clear();
        return;
    };
    boxes.retain(|s, _| sessions.if_live(*s).is_some());
    if srepl.stream.traps_asked.is_empty() || script.rt.is_none() {
        return;
    }
    let now = time.elapsed_secs();
    let (vet, chars, sim) = (&mut *vet, &mut *chars, &mut *sim);
    let rng = rng.get_or_insert_with(super::loot::Rng::new);
    for (id, e) in std::mem::take(&mut srepl.stream.traps_asked) {
        let (Some(s), Some(actor)) = (sessions.if_live(id), online_state.peers.stand_in(id)) else { continue };
        // Between its death and its return its hands do nothing.
        if script.rt.as_ref().is_some_and(|rt| rt.game.is_dead(actor)) {
            boxes.remove(&s);
            continue;
        }
        let at = checks::spot_of(&sim.world, actor);
        let in_hand = online_state.peers.of(id).and_then(|p| p.samples.back()).map_or(0, |(_, s)| s.weapon);
        let done: Result<(), (&'static str, String)> = match e {
            Effect::MineLaid { proj, pos, heading } => lay(&c, sim, vet, chars, id, actor, at, Laid { proj: FormId(proj), at: pos, heading }, now).map_err(|why| ("mine", why)).map(|made| {
                info!("traps: player {} put {} down: made here as {made}, every player sees it", id.slot() + 1, sim.ref_name(None, made.0).unwrap_or("?"));
                changed.write(nvf_play::RefChanged::new(made.0));
            }),
            Effect::Detonate => {
                if let Some(rt) = script.rt.as_mut() {
                    info!("traps: player {} pressed its detonator", id.slot() + 1);
                    rt.game.combat_requests.push(fnv_game::combat::CombatRequest::Detonate(actor));
                }
                Ok(())
            }
            Effect::RigTouched { reference, button } => {
                let r = FormId(reference);
                let near = checks::within(at, checks::spot_of(&sim.world, r), checks::PICK_REACH).and_then(|_| if sim.world.present(r) { Ok(()) } else { Err("not there".into()) });
                let mine = sim.base_of(reference).and_then(|b| sim.forms.get(b)).and_then(|b| match b.data {
                    BaseData::Projectile { item, .. } => Some(item),
                    _ => None,
                });
                let Some(rt) = script.rt.as_mut() else { continue };
                match (near, mine) {
                    (Err(why), _) => {
                        boxes.remove(&s);
                        Err(("trap", format!("{r}: {why}")))
                    }
                    (Ok(()), Some(item)) if button < 0 => disarm(rt, sim, &mut mines, rng, actor, r, item).map_err(|why| ("trap", format!("{r}: {why}"))).map(|d| {
                        match d {
                            Disarm::Failed => link.send_to(id, repl::pack_notice(nvf_play::tweaks::DISARM_FAILED_LINE)),
                            Disarm::Blew => false,
                            Disarm::Done(item) => {
                                info!("traps: player {} disarmed mine {r}", id.slot() + 1);
                                changed.write(nvf_play::RefChanged::new(r.0));
                                if let Some(i) = item {
                                    changed.write(nvf_play::RefChanged::new(i.0));
                                }
                                false
                            }
                        };
                    }),
                    (Ok(()), Some(_)) => Err(("trap", format!("{r}: a mine has no box"))),
                    (Ok(()), None) => touch(rt, sim, &mut boxes, s, actor, r, button).map_err(|why| ("trap", format!("{r}: {why}"))).map(|said| {
                        info!("traps: player {} {} trap {r}: it says {said:?}", id.slot() + 1, if button < 0 { "touched".into() } else { format!("pressed button {button} of") });
                        let out: Vec<Effect> = said.iter().map(|x| says(r, x)).collect();
                        for item in repl::pack_effects(&out, ITEM) {
                            link.send_to(id, item);
                        }
                    }),
                }
            }
            Effect::GasHit { reference, weapon, spark } => {
                let r = FormId(reference);
                let near = checks::within(at, checks::spot_of(&sim.world, r), checks::GRASS_REACH);
                let had = weapon != 0 && (weapon == in_hand || crate::online::server::characters::held_by(&chars.characters, Some(actor), &sim.world, id, weapon).is_some_and(|n| n > 0) || vet.hits.has_spent(s, &[(weapon, 0)], now, THROWN_WINDOW));
                let cloud = script.rt.as_mut().is_some_and(|rt| nvf_play::script::with_world(rt, sim, |rt| nvf_play::gas_traps::volumes(rt).iter().any(|(v, _)| *v == r)));
                match near {
                    Err(why) => Err(("gas", format!("{r}: {why}"))),
                    Ok(_) if !had => Err(("gas", format!("{r}: with {weapon:#010X}, not held or spent lately"))),
                    // Gone off already, by another player's shot a moment ago.
                    Ok(_) if !cloud => Ok(()),
                    Ok(_) => {
                        nvf_play::combat::remote_gas_hit(&c, sim, &mut script, r, actor, FormId(weapon), spark);
                        Ok(())
                    }
                }
            }
            _ => Ok(()),
        };
        if let Err((kind, why)) = done {
            let who = chars.characters.name_of(s);
            vet.checks.refuse(chars.characters.store(), &who, s, kind, &why, now);
        }
    }
}

/// Put `actor`'s mine or charge `l` in the world, checked and paid for (module notes).
#[allow(clippy::too_many_arguments)]
fn lay(c: &nvf_play::combat::Combat, sim: &mut nvf_play::sim::SimState, vet: &mut crate::online::ServerChecks, chars: &mut crate::online::ServerCharacters, id: SessionId, actor: FormId, at: Option<checks::Spot>, l: Laid, now: f32) -> Result<FormId, String> {
    if !l.at.iter().chain([&l.heading]).all(|x| x.is_finite()) {
        return Err("not a place".into());
    }
    if !c.forms.projectiles.get(&l.proj).is_some_and(nvf_play::combat::waits_in_world) {
        return Err(format!("{} is no mine and no charge", l.proj));
    }
    checks::within(at, Some((at.and_then(|a| a.0), l.at)), checks::DROP_REACH)?;
    if !chars.characters.god_lately(id) {
        // The weapons that put it down: thrown ones, or guns' rounds.
        let mut kinds: Vec<u32> = Vec::new();
        for (w, ws) in c.forms.weapons.iter().filter(|(_, w)| w.projectile == Some(l.proj)) {
            let rounds = c.forms.ammo_choices(ws);
            kinds.extend(if rounds.is_empty() { vec![w.0] } else { rounds.into_iter().map(|a| a.0).collect() });
        }
        kinds.sort_unstable();
        kinds.dedup();
        let choices: Vec<(u32, i32)> = kinds.into_iter().map(|f| (f, crate::online::server::characters::held_by(&chars.characters, Some(actor), &sim.world, id, f).unwrap_or(0))).collect();
        if let Some((form, n)) = vet.hits.pay(id, &choices, None, 1.0, PAID_AHEAD).map_err(|why| format!("{}: {why}", l.proj))? {
            // Laid before its game's word of the throw, which then counts against this
            // (`Kept::advanced`).
            if let Some(inv) = chars.characters.inventory_mut(&mut sim.world, id, Some(actor)) {
                inv.remove(FormId(form), n);
            }
            *chars.characters.advanced.entry((id, form)).or_default() += n;
            debug!("traps: player {}'s mine laid ahead of its game's word of the throw at {now:.1}: {n} of {form:#010X} off its stand-in", id.slot() + 1);
        }
    }
    let cell = sim.world.peek(actor).and_then(|a| a.cell);
    mines::put_down(sim, actor, cell, l)
}

/// What came of a hand on a mine.
#[derive(Debug, PartialEq)]
enum Disarm {
    /// Disarmed: the item that lies there now.
    Done(Option<FormId>),
    /// The roll failed and it is still armed (the Disarm Requires Skill tweak).
    Failed,
    /// The roll failed and set it off.
    Blew,
}

/// `actor`'s hand on mine `r`, whose item is `item`: disarmed, the item left where it lay
/// for whoever picks it up, by the same rules as offline (`nvf_play::activate`).
fn disarm(rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, mines: &mut Mines, rng: &mut super::loot::Rng, actor: FormId, r: FormId, item: Option<FormId>) -> Result<Disarm, String> {
    let chances = item.and_then(|i| nvf_play::script::with_world(rt, sim, |rt| rt.game.with_subject(actor, |g| g.disarm_chances(i))));
    if let Some((disarm, explode)) = chances {
        if f64::from(rng.percent()) >= disarm {
            if f64::from(rng.percent()) >= explode {
                return Ok(Disarm::Failed);
            }
            mines.set_off.push((r, actor));
            return Ok(Disarm::Blew);
        }
    }
    let before: HashSet<FormId> = sim.world.changed().map(|(k, _)| k).filter(|k| k.is_dynamic()).collect();
    nvf_play::script::with_world(rt, sim, |rt| {
        rt.game.with_subject(actor, |g| {
            // Picking it up by itself is the player's game's (its pickup is asked as any).
            let pick = std::mem::replace(&mut g.tweaks.pick_up_disarmed, false);
            let done = g.default_activation(FormId::PLAYER_REF, r, true);
            g.tweaks.pick_up_disarmed = pick;
            done
        })
    })?;
    if sim.world.present(r) {
        return Err("it stays as it was".into());
    }
    let left = sim.world.changed().map(|(k, _)| k).find(|k| k.is_dynamic() && !before.contains(k));
    // A player's mine is whoever's disarms it: no theft to take it.
    if let Some(s) = left.and_then(|l| sim.world.get(l).ok()) {
        if s.extra.owner.is_some_and(|o| rt.game.is_online_actor(o)) {
            s.extra.owner = None;
        }
    }
    Ok(Disarm::Done(left))
}

/// `actor`'s hand on trap `r` (`button` below 0) or the button it pressed in its box: what
/// the trap says to it.
fn touch(rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, boxes: &mut Boxes, s: SessionId, actor: FormId, r: FormId, button: i8) -> Result<Vec<RigSaid>, String> {
    if !nvf_play::script::with_world(rt, sim, |rt| rt.game.is_rigged(r)) {
        return Err("no rigged trap".into());
    }
    let first = boxes.remove(&s).filter(|(rig, _)| *rig == r);
    let said = if button < 0 {
        nvf_play::script::with_world(rt, sim, |rt| rt.game.touch_rig(actor, r))
    } else {
        // Only the box this player was shown.
        let (_, again) = first.ok_or("a button of no box it was shown")?;
        nvf_play::script::with_world(rt, sim, |rt| rt.game.answer_rig(actor, r, i32::from(button), again)).unwrap_or_else(|now| now)
    };
    if said.iter().any(|x| x.asks) {
        boxes.insert(s, (r, button < 0));
    }
    Ok(said)
}

/// The server: fuses that started and the harm its world's scripts did its players, told
/// to their games (module notes).
pub(super) fn traps_out(online_state: Res<OnlineState>, sessions: Res<crate::online::Sessions>, mut mines: ResMut<Mines>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let lit = if mines.fuses.is_empty() { Vec::new() } else { std::mem::take(&mut mines.fuses) };
    let harms = script.as_deref_mut().and_then(|s| s.rt.as_mut()).filter(|rt| !rt.game.rigs.harms.is_empty()).map(|rt| std::mem::take(&mut rt.game.rigs.harms)).unwrap_or_default();
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let lit: Vec<Effect> = lit.iter().map(|l| Effect::MineLit { reference: l.mine.0, secs: l.secs }).collect();
    for item in repl::pack_effects(&lit, ITEM) {
        link.send_reliable(None, item);
    }
    for h in harms {
        let Some(id) = online_state.peers.slots().find(|(_, p)| p.actor == Some(h.player)).map(|(id, _)| id) else { continue };
        info!("traps: {} took {:.1} of actor value {} off player {}: its game is told", h.by, h.amount, h.av, id + 1);
        match told(h.av, h.amount) {
            Some(Told::Health(dealt)) => {
                let hit = RelayedHit { target: h.player, dealt, weapon: None, location: nvf_play::combat::EFFECT_LOCATION, critical: false, limb: None, armour: None, taken: true, blast_at: None };
                link.send_hit_to(id, crate::online::wire::encode_hurt(None, &hit));
                if let Some(s) = sessions.session(id) {
                    super::combat_lock::engaged(s, "hurt");
                }
            }
            Some(Told::Limb(av, amount)) => {
                for item in repl::pack_effects(&[Effect::Harmed { by: h.by.0, av, amount }], ITEM) {
                    link.send_reliable(Some(id), item);
                }
            }
            None => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_harm_is_told_by_what_it_took() {
        assert_eq!(told(HEALTH, 12.5), Some(Told::Health(12.5)));
        let leg = *LIMB_CONDITIONS.end();
        assert_eq!(told(leg, 40.0), Some(Told::Limb(leg as u8, 40.0)));
        assert_eq!(told(HEALTH, 0.0), None);
        assert_eq!(told(HEALTH, f64::NAN), None);
        // No limb and no health: the character's sheet is kept elsewhere.
        assert_eq!(told(5, 1.0), None);
    }

    #[test]
    fn what_a_trap_says_goes_as_its_message_and_numbers() {
        let e = says(FormId(0x0010_4C16), &RigSaid { message: FormId(0x0001_2346), numbers: vec![35.0], asks: true });
        assert_eq!(e, Effect::RigSays { reference: 0x0010_4C16, message: 0x0001_2346, numbers: vec![35.0] });
    }
}
