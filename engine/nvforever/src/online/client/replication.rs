//! The player's game's side of [`crate::online::replication`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::replication::*;
use crate::online::*;
use nvf_net::repl::{self, Effect, PoseBone};

/// A guest's: the host's lit grass patches, handed to the fires here
/// (`nvf_play::grass_fire::GrassFires::remote`), which light nothing of their own while
/// this game is a guest.
pub(super) fn grass_fire_in(mut online_state: ResMut<OnlineState>, gf: Option<ResMut<nvf_play::grass_fire::GrassFires>>) {
    let Some(mut gf) = gf else {
        online_state.repl.grass_lit.clear();
        return;
    };
    let guest = online_state.link.as_ref().is_some_and(|l| !l.is_host());
    if gf.guest != guest {
        info!("replication: grass fires {}", if guest { "follow the host's (this game lights none of its own)" } else { "are this game's own again" });
        gf.guest = guest;
    }
    if !guest {
        gf.remote.clear();
        gf.ask.clear();
        return;
    }
    let ask = std::mem::take(&mut gf.ask);
    if !ask.is_empty() {
        if let Some(link) = online_state.link.as_mut() {
            info!("replication: {} burning landing(s) of this player: the host lights the grass", ask.len());
            let effects: Vec<Effect> = ask.iter().map(|l| Effect::GrassLanded { pos: l.point, item: l.item.0 }).collect();
            for item in repl::pack_effects(&effects, ITEM) {
                link.send_reliable(None, item);
            }
        }
    }
    for e in std::mem::take(&mut online_state.repl.grass_lit) {
        let Effect::GrassFire { x, y, z, fire, item, by, secs } = e else { continue };
        gf.remote.push(nvf_play::grass_fire::LitPatch { key: (x, y), z, fire, item: FormId(item), by: (by != 0).then_some(FormId(by)), secs });
    }
}

/// A guest's: the host's gone body parts, taken off here (the game's record, read by
/// IsLimbGone) and drawn as the host's were (`crate::dismember`): those that go now with
/// their gore, then each actor's as they are (`Value::Limbs`: it lost them before this
/// player came by, or is whole again), with none.
pub(super) fn dismember_in(mut online_state: ResMut<OnlineState>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut out: MessageWriter<nvf_play::dismember::Dismembered>) {
    if (online_state.repl.dismembered.is_empty() && online_state.repl.limbs_in.is_empty()) || online_state.link.as_ref().is_none_or(|l| l.is_host()) {
        return;
    }
    let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) else { return };
    for e in std::mem::take(&mut online_state.repl.dismembered) {
        let Effect::Dismember { actor, data, part, location, exploded, point, dir } = e else { continue };
        // Once: a digest may send it again.
        if g.dismember(FormId(actor), &[(location, exploded)], None).is_empty() {
            continue;
        }
        info!("replication: the host's {actor:#010X} lost part {part} ({}): taken off here too", if exploded { "exploded" } else { "severed" });
        out.write(nvf_play::dismember::Dismembered { form_id: actor, data: FormId(data), part: usize::from(part), location, exploded, point, dir });
    }
    for (actor, gone) in std::mem::take(&mut online_state.repl.limbs_in) {
        if g.set_limbs_gone(FormId(actor), &gone) {
            info!("replication: the host's {actor:#010X} is without {} body part(s): so it is here", gone.len());
        }
    }
}

/// A guest's: the host's actors gone to ash or goo are so here (§26.311): the body is not
/// drawn and has no collision (`fnv_game::Game::culled`), and its pile is searched in its
/// stead (`Game::ash_pile_source`); one made whole again is drawn again.
pub(super) fn ash_in(mut online_state: ResMut<OnlineState>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    if online_state.repl.ash_in.is_empty() {
        return;
    }
    let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) else { return };
    for (actor, culled, pile) in std::mem::take(&mut online_state.repl.ash_in) {
        if g.set_ash(FormId(actor), culled, (pile != 0).then_some(FormId(pile))) {
            info!("replication: the host's {actor:#010X} is {}, its pile {}: so it is here", if culled { "gone to ash" } else { "not culled" }, if pile == 0 { "none".to_string() } else { format!("{pile:#010X}") });
        }
    }
}

/// A guest's: the destruction stages the host's things came to just now shown here, those in
/// this player's area (`nvf_play::combat::show_destruction`), and how far each is destroyed
/// put on this game's record, which its look and its collision follow (§26.284).
pub(super) fn broken_in(
    mut online_state: ResMut<OnlineState>,
    sim: Option<Res<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    combat: Option<ResMut<nvf_play::combat::Combat>>,
    (loc, player): (Option<Res<Location>>, Option<Res<Player>>),
) {
    let r = &mut online_state.repl;
    if r.broke_in.is_empty() && r.damage_in.is_empty() {
        return;
    }
    let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) else { return };
    let broke = std::mem::take(&mut r.broke_in);
    if let (Some(sim), Some(mut combat), Some(loc), Some(player)) = (sim.as_deref(), combat, loc, player) {
        for (thing, before, after) in broke {
            if in_area(&sim.world, FormId(thing), place_of(&loc), player.feet) {
                nvf_play::combat::show_destruction(&mut combat, g, sim, FormId(thing), before, after);
            }
        }
    }
    for (thing, d) in std::mem::take(&mut r.damage_in) {
        let to = d.map(|d| fnv_game::combat::Destruction { stages: d.stages, destroyed: d.destroyed, burning: d.burning });
        if g.set_destruction(FormId(thing), to) {
            info!("replication: the host's {thing:#010X} is {}: so it is here", to.map_or_else(|| "whole".to_string(), |d| format!("at destruction stage {}{}", d.stages, if d.destroyed { ", destroyed" } else { "" })));
        }
    }
}

/// A guest's: the host's bodies at rest, laid down here in the host's pose and at rest
/// (`crate::ragdoll::start` puts a body back asleep in its stored pose). A body that died
/// in sight here keeps its own fall (`Ragdolls::keeps_own_fall`), also when it is drawn
/// again; one drawn dead (the guest came by afterwards) is put in the host's pose at once
/// [playtest 119 items 145 and 161]. Until 2026-12-22 nothing said a body had fallen here,
/// so every one was put where the host's had come to rest, some seconds after it died
/// (online-server.md §26.243). Its own fall is kept only within [`OWN_FALL_FAR`] of the
/// host's body, looked at once it lies here (`Repl::poses_waiting`): farther off it could
/// not be looted, so it takes the host's pose after all (§26.274). That is for a body whose
/// fall was not heard: one that fell here as the host's did ([`super::falls`], §26.305) is
/// laid in the host's pose at the end of its fall.
pub(super) fn corpses_in(
    mut online_state: ResMut<OnlineState>,
    mut ragdolls: ResMut<crate::ragdoll::Ragdolls>,
    phys: Option<ResMut<nvf_play::phys::PhysState>>,
    mut corpses: Query<(&crate::limbs::ActorRig, &mut crate::ragdoll::Corpse)>,
    mut falls: ResMut<super::falls::Falls>,
) {
    let landed = std::mem::take(&mut falls.landed);
    if online_state.repl.poses_in.is_empty() && online_state.repl.poses_waiting.is_empty() && landed.is_empty() {
        return;
    }
    let repl = &mut online_state.repl;
    let mut phys = phys;
    // The newest word on a body wins; one that waited for a fall no longer there (the actor
    // is alive again, or its body is gone) is dropped.
    let mut poses = std::mem::take(&mut repl.poses_waiting);
    let yet_to_fall = |c: &crate::ragdoll::Corpse| c.far.is_some() && !c.laid_out;
    poses.retain(|id, _| ragdolls.keeps_own_fall(*id, phys.as_deref()) || corpses.iter().any(|(rig, c)| rig.reference == *id && yet_to_fall(c)));
    for (id, bones) in std::mem::take(&mut repl.poses_in) {
        // Its fall is played here as the server had it: it is laid down at the end of it.
        if falls.rests(id, &bones) {
            poses.remove(&id);
        } else {
            poses.insert(id, bones);
        }
    }
    // Those that fell here as the host's did lie as the host's lie: no fall of their own.
    for (id, bones) in landed {
        ragdolls.fell_here.remove(&id);
        poses.insert(id, bones);
    }
    let first = |p: &[Option<fnv_collide::Iso>]| p.iter().flatten().next().map(|i| i.translation);
    for (id, bones) in poses {
        let pose: Vec<Option<fnv_collide::Iso>> = bones.iter().map(|b| b.as_ref().map(iso_of_bone)).collect();
        if ragdolls.keeps_own_fall(id, phys.as_deref()) {
            let (Some((own, lies)), Some(host)) = (ragdolls.lies_at(id, phys.as_deref()), first(&pose)) else { continue };
            if !lies {
                repl.poses_waiting.insert(id, bones);
                continue;
            }
            let off = Vec3::from(own).distance(Vec3::from(host));
            if !own_fall_too_far(off) {
                info!("replication: the host's body {id:#010X} lies {off:.0} units from where it fell here: it stays where it fell");
                continue;
            }
            info!("replication: the host's body {id:#010X} lies {off:.0} units from where it fell here, too far to loot it: it is put in the host's place");
        }
        let drawn = corpses.iter_mut().find(|(rig, _)| rig.reference == id);
        if let Some((_, mut c)) = drawn {
            // Killed far off, waiting for the ground under it to fall here (`Corpse::far`).
            if yet_to_fall(&c) {
                repl.poses_waiting.insert(id, bones);
                continue;
            }
            if c.body_bones().len() != pose.len() {
                warn!("replication: the host's body {id:#010X} has {} ragdoll bodies, {} here: its pose is not used", pose.len(), c.body_bones().len());
                continue;
            }
            if c.live {
                if let Some(p) = phys.as_deref_mut() {
                    p.world.remove_ragdoll(id);
                }
                c.live = false;
            }
        }
        if ragdolls.rest.get(&id) == Some(&pose) {
            continue;
        }
        let at = first(&pose).unwrap_or_default();
        info!("replication: the host's body {id:#010X} lies at rest at ({:.0}, {:.0}, {:.0}): laid down here in its pose", at[0], at[1], at[2]);
        ragdolls.rest.insert(id, pose);
        ragdolls.falling.remove(&id);
        // The host's from now on, wherever it lies next.
        ragdolls.fell_here.remove(&id);
    }
}

/// How far from the host's body one that fell here may lie and stay there (units) [design:
/// the server lets a body be looted within [`fnv_game::remote_talk::REACH`] (600) of where
/// it has the actor; a player looting stands up to about 200 from the body it sees].
const OWN_FALL_FAR: f32 = fnv_game::remote_talk::REACH as f32 - 200.0;

/// Whether a body that fell here, `off` units from the host's, is put in the host's place.
fn own_fall_too_far(off: f32) -> bool {
    off > OWN_FALL_FAR
}

pub(crate) fn iso_of_bone(b: &PoseBone) -> fnv_collide::Iso {
    iso_at(b.at.into(), Quat::from_array(b.quat()))
}

/// The pose of a bone at `at` turned by `q`.
pub(super) fn iso_at(at: Vec3, q: Quat) -> fnv_collide::Iso {
    let m = Mat3::from_quat(q);
    let (c0, c1, c2) = (m.x_axis, m.y_axis, m.z_axis);
    fnv_collide::Iso { translation: at.to_array(), rotation: [c0.x, c1.x, c2.x, c0.y, c1.y, c2.y, c0.z, c1.z, c2.z] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_own_fall_stays_only_where_the_body_can_be_looted() {
        // The jumps of 2026-12-22 in play (19 to 398 units) stay; the scorpion's (1390) does not.
        assert!([19.0, 94.0, 398.0].iter().all(|&off| !own_fall_too_far(off)));
        assert!(own_fall_too_far(1390.0));
    }
}
