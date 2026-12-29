//! The server's side of [`crate::online::replication`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::replication::*;
use crate::online::*;
use crate::online::server::ops::{Command, Holder, How, Key, Live, Loose as KeptLoose, Outcome};
use nvf_net::repl::{self, Effect, Loose, PoseBone, Value};

/// The server's players' drops and pickups (the commands phase, stage 5): [`host_loose`].
#[allow(clippy::too_many_arguments)]
pub(crate) fn loose_server(time: Res<Time>, mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut srepl: ResMut<crate::online::ServerReplication>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<super::PersistenceQueue>, sessions: Res<super::Sessions>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let vet = &mut *vet;
    let srepl = &mut *srepl;
    let chars = &mut *chars;
    // A world loading: the drops and pickups wait in their queue.
    let Some(sim) = sim.as_deref_mut() else { return };
    host_loose(&mut online_state, vet, srepl, chars, &sessions, &mut persist, sim, time.elapsed_secs());
}

/// The server: its players' dropped items and pickups (queue item 135, module notes),
/// each checked first (`online::server::checks`, §26.20): a drop only of what the
/// player's stand-in holds and near it, a pickup only within its reach.
#[allow(clippy::too_many_arguments)]
pub(super) fn host_loose(online_state: &mut OnlineState, vet: &mut crate::online::ServerChecks, srepl: &mut crate::online::ServerReplication, chars: &mut crate::online::ServerCharacters, sessions: &super::Sessions, persist: &mut super::PersistenceQueue, sim: &mut nvf_play::sim::SimState, now: f32) {
    use super::server::checks::{self, Spot};
    let Some(link) = online_state.link.as_ref() else { return };
    let heard = std::mem::take(&mut srepl.stream.loose_in);
    let r = &mut online_state.repl;
    let h = &mut srepl.stream;
    for (id, l) in heard {
        let actor = online_state.peers.stand_in(id);
        let who = online_state.peers.of(id).map_or_else(|| format!("player {}", id.slot() + 1), |p| p.name.clone());
        let at: Option<Spot> = actor.and_then(|a| checks::spot_of(&sim.world, a));
        match l {
            Loose::Dropped { serial, local, base, count, cell, pos, rot, mods, condition } => {
                // The command's own number (§26.46): heard again, answered as the first
                // (its reference's number, or its refusal) and not made again.
                let key = sessions.if_live(id).map(|session| Key { session, kind: "drop", serial });
                if let Some(again) = persist.ops.replay(key) {
                    if let Some(r) = again {
                        link.send_to(id, r);
                    }
                    continue;
                }
                let cell = (cell != 0).then_some(FormId(cell));
                let held = super::characters::held_by(&chars.characters, actor, &sim.world, id, base);
                let judged = checks::drop_count(held, count).and_then(|n| {
                    if !pos.iter().chain(rot.iter()).all(|x| x.is_finite()) {
                        return Err("not a place".into());
                    }
                    checks::within(at, Some((checks::space(&sim.world, cell), pos)), checks::DROP_REACH).map(|_| n)
                });
                let n = match judged {
                    Ok(n) => n,
                    Err(why) => {
                        let what = format!("{} x{count} ({base:#010X}): {why}", sim.name(FormId(base)).unwrap_or("?"));
                        if let Some(s) = sessions.if_live(id) {
                            vet.checks.refuse(chars.characters.store(), &who, s, "drop", &what, now);
                        }
                        // Its game takes its own copy away, and is told what it holds.
                        answer(link, &mut persist.ops, id, key, &why, Loose::Refused { reference: local, base, count: 0 });
                        chars.characters.recount(id, base);
                        continue;
                    }
                };
                match sim.world.place(FormId(base), cell, pos, rot, n) {
                    Ok(made) => {
                        // Off the player's character, one operation (`server::ops`): checked
                        // against what it holds now, the units those the player's game says
                        // it dropped when it has them (§26.41), kept in the database at once.
                        // Refused: the reference made for it goes again.
                        let mut plan = fnv_game::online::ops::Plan::new();
                        plan.take(Holder::Player(id), base, i64::from(n));
                        // The reference's row goes with it (§26.45): the drop is kept whole or
                        // not at all, whenever the world's next snapshot comes.
                        let row = nvf_store::LooseRow { reference: made.0, lies: true, form: base, count: n, condition: None, mods: 0, cell: cell.map_or(0, |c| c.0), pos, rot };
                        let cmd = Command::new("drop", &who, format!("{n} of {base:#010X} as {made}"), plan).how(Holder::Player(id), base, How::Like { mods, condition }).loose(KeptLoose::Lies(row)).keyed(key);
                        let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
                        let taken = match persist.ops.execute(&mut live, cmd) {
                            Outcome::Done(t) => t.into_values().flatten().collect::<Vec<_>>(),
                            other => {
                                let _ = sim.world.set_deleted(made, true);
                                let what = format!("{} x{count} ({base:#010X}): {other:?}", sim.name(FormId(base)).unwrap_or("?"));
                                if let Some(s) = sessions.if_live(id) {
                                    vet.checks.refuse(chars.characters.store(), &who, s, "drop", &what, now);
                                }
                                answer(link, &mut persist.ops, id, key, &what, Loose::Refused { reference: local, base, count: 0 });
                                chars.characters.recount(id, base);
                                continue;
                            }
                        };
                        // The reference keeps the units' condition and mods (§26.39), as the
                        // game's own drop does (`World::drop_item`).
                        let extra = taken.first().map(|(e, _)| fnv_sim::inventory::Extra { equipped: false, ..*e }).unwrap_or_default();
                        if let Ok(s) = sim.world.get(made) {
                            s.player_drop = true;
                            if !extra.is_plain() {
                                info!("replication: player {}'s dropped {base:#010X} {made} keeps its condition {:?} and mods {}", id.slot() + 1, extra.condition, extra.mods);
                            }
                            s.extra = extra;
                        }
                        r.loose += 1;
                        if n < count {
                            if let Some(s) = sessions.if_live(id) {
                                vet.checks.refuse(chars.characters.store(), &who, s, "drop", &format!("{} x{count} ({base:#010X}): its stand-in held {n}, which alone is placed", sim.name(FormId(base)).unwrap_or("?")), now);
                            }
                            chars.characters.recount(id, base);
                        }
                        info!("replication: player {} dropped {} x{n}: made here as {made}, every player sees it", id.slot() + 1, sim.name(FormId(base)).unwrap_or("?"));
                        answer(link, &mut persist.ops, id, key, "", Loose::Made { local, host: made.0 });
                    }
                    Err(e) => {
                        warn!("replication: player {}'s dropped {base:#010X} cannot be made here: {e:?}", id.slot() + 1);
                        answer(link, &mut persist.ops, id, key, "cannot be made", Loose::Refused { reference: local, base, count: 0 });
                        chars.characters.recount(id, base);
                    }
                }
            }
            Loose::Took { serial, reference } => {
                // Its own number, as a drop's.
                let key = sessions.if_live(id).map(|session| Key { session, kind: "pickup", serial });
                if let Some(again) = persist.ops.replay(key) {
                    if let Some(r) = again {
                        link.send_to(id, r);
                    }
                    continue;
                }
                let rf = FormId(reference);
                // Online, any loose item of the world (one the plugins placed too): it is read in
                // (`get`: not yet changed, it has no state of its own).
                let online = online_loot() && sim.world.forms.item(sim.world.peek(rf).map(|s| s.base).or_else(|| sim.world.placed.get(rf).map(|p| p.base)).unwrap_or(FormId(0))).is_some();
                if online {
                    let _ = sim.world.get(rf);
                }
                let lying = sim.world.peek(rf).filter(|s| s.player_drop || online).map(|s| (s.base.0, s.count, !s.deleted() && s.enabled(), s.player_drop));
                r.loose += 1;
                match lying {
                    Some((base, count, true, dropped)) => {
                        if let Err(why) = checks::within(at, checks::spot_of(&sim.world, rf), checks::PICK_REACH) {
                            let what = format!("{} x{count} {rf}: {why}", sim.ref_name(None, reference).unwrap_or("?"));
                            if let Some(s) = sessions.if_live(id) {
                                vet.checks.refuse(chars.characters.store(), &who, s, "pickup", &what, now);
                            }
                            answer(link, &mut persist.ops, id, key, &what, Loose::Refused { reference, base, count });
                            h.resend(id, reference);
                            continue;
                        }
                        // Its condition and mods come back with it (a dropped armour's
                        // wear, §26.39); its owner stays the theft's business below.
                        let kept = sim.world.peek(rf).map(|s| fnv_sim::inventory::Extra { condition: s.extra.condition, mods: s.extra.mods, ..Default::default() }).filter(|e| !e.is_plain());
                        // On the player's character, one operation (`server::ops`), kept in
                        // the database at once; refused (no character known for it, no such
                        // item), the reference stays where it lies.
                        let mut plan = fnv_game::online::ops::Plan::new();
                        plan.give(Holder::Player(id), base, i64::from(count.max(1)));
                        // Its row goes with it (a drop's), or it is kept as taken (one the
                        // plugins placed), in the same operation (§26.45).
                        let gone = match sim.world.peek(rf) {
                            Some(s) if !dropped => KeptLoose::Taken(super::server::loose::row_of(reference, s)),
                            _ => KeptLoose::Gone(reference),
                        };
                        let mut cmd = Command::new("pickup", &who, format!("{} of {base:#010X} from {rf}", count.max(1)), plan).loose(gone).keyed(key);
                        if let Some(e) = kept {
                            cmd = cmd.how(Holder::Player(id), base, How::As(e));
                        }
                        let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Live::actors_of(&online_state.peers, sessions) };
                        if let Outcome::Refused(why) = persist.ops.execute(&mut live, cmd) {
                            let what = format!("{} x{count} {rf}: {why}", sim.ref_name(None, reference).unwrap_or("?"));
                            if let Some(s) = sessions.if_live(id) {
                                vet.checks.refuse(chars.characters.store(), &who, s, "pickup", &what, now);
                            }
                            answer(link, &mut persist.ops, id, key, &what, Loose::Refused { reference, base, count });
                            h.resend(id, reference);
                            continue;
                        }
                        let _ = sim.world.set_deleted(rf, true);
                        // A world item another owns is a theft by the game's rules.
                        if !dropped {
                            chars.characters.crime(id, super::characters::Crime::Took { reference: rf, item: FormId(base), count: count.max(1) });
                        }
                        info!("replication: player {} took {} x{count} {rf}: gone for every player", id.slot() + 1, sim.ref_name(None, reference).unwrap_or("?"));
                    }
                    Some((base, count, false, _)) => {
                        info!("replication: player {} took {} {rf}, but it was already taken: it gives it back", id.slot() + 1, sim.ref_name(None, reference).unwrap_or("?"));
                        answer(link, &mut persist.ops, id, key, "taken already", Loose::Refused { reference, base, count });
                    }
                    None => {
                        warn!("replication: player {} took {rf}, which is no player's dropped item here", id.slot() + 1);
                        persist.ops.answered(key, "no such item", None);
                    }
                }
            }
            Loose::Made { .. } | Loose::Refused { .. } => {}
        }
    }
}

/// The host's: every body part gone here goes to the guests (`Effect::Dismember`).
pub(super) fn dismember_out(mut online_state: ResMut<OnlineState>, mut gone: MessageReader<nvf_play::dismember::Dismembered>) {
    let host = online_state.link.as_ref().is_some_and(|l| l.is_host()) && online_state.peers.values().any(|p| !p.lost);
    for d in gone.read() {
        if host {
            info!("replication: {:#010X} lost part {} ({}): the guests see it too", d.form_id, d.part, if d.exploded { "exploded" } else { "severed" });
            online_state.repl.dismembered.push(Effect::Dismember { actor: d.form_id, data: d.data.0, part: d.part as u16, location: d.location, exploded: d.exploded, point: d.point, dir: d.dir });
        }
    }
}

/// The server's: each destruction stage a thing came to here goes to the players
/// (`Effect::Broke`), who show its explosion and debris if they are near it; what it is then
/// is the stream's (`Value::Damage`, §26.284). A game hosted by a player tells its explosions
/// itself (`nvf_play::online::social`).
pub(super) fn broken_out(mut online_state: ResMut<OnlineState>, combat: Option<ResMut<nvf_play::combat::Combat>>) {
    let Some(mut combat) = combat.filter(|c| !c.broke.is_empty()) else { return };
    let broke = std::mem::take(&mut combat.broke);
    if !super::server() || !online_state.peers.values().any(|p| !p.lost) {
        return;
    }
    let index = |i: i32| i.clamp(-1, i32::from(i8::MAX)) as i8;
    online_state.repl.dismembered.extend(broke.into_iter().map(|(r, before, after)| Effect::Broke { reference: r.0, before: index(before), after: index(after) }));
}

/// The host's: the grass patches its fires light go to the guests (`Effect::GrassFire`):
/// the host decides where a fire starts and how it spreads, each guest burns the same
/// patches [design: owner 2026-11-14, online grass fires].
pub(super) fn grass_fire_out(mut online_state: ResMut<OnlineState>, mut srepl: ResMut<crate::online::ServerReplication>, gf: Option<ResMut<nvf_play::grass_fire::GrassFires>>, mut sent: Local<u64>) {
    let srepl = &mut *srepl;
    let Some(mut gf) = gf else { return };
    let host = online_state.link.as_ref().is_some_and(|l| l.is_host()) && online_state.peers.values().any(|p| !p.lost);
    gf.fires.record = host;
    if !host {
        gf.fires.lit.clear();
        srepl.stream.grass_asked.clear();
        srepl.stream.grass_for.clear();
        return;
    }
    // A guest that joined, or stands in its place after the syncing screen: the fires as
    // they are now, burning patches and burnt-out ones.
    let joined = std::mem::take(&mut srepl.stream.grass_for);
    if !joined.is_empty() {
        let snap: Vec<Effect> = gf.fires.snapshot().into_iter().map(grass_effect).collect();
        if let Some(link) = online_state.link.as_mut() {
            for id in joined {
                if snap.is_empty() {
                    continue;
                }
                let burning = snap.iter().filter(|e| matches!(e, Effect::GrassFire { fire, .. } if *fire != nvf_play::grass_fire::BURNT_OUT)).count();
                info!("replication: player {} is told the grass fires here: {burning} patches burning, {} burnt out", id.slot() + 1, snap.len() - burning);
                for item in repl::pack_effects(&snap, ITEM) {
                    link.send_to(id, item);
                }
            }
        }
    }
    if !srepl.stream.grass_asked.is_empty() {
        info!("replication: {} burning landing(s) of the guests: the grass there is lit here as for the host's own", srepl.stream.grass_asked.len());
        let asked = std::mem::take(&mut srepl.stream.grass_asked);
        gf.asked.extend(asked);
    }
    let lit = std::mem::take(&mut gf.fires.lit);
    if lit.is_empty() {
        return;
    }
    if *sent == 0 || lit.iter().any(|p| gf.fires.fires().iter().find(|f| f.id == p.fire).is_some_and(|f| f.patches == 1)) {
        info!("replication: a grass fire burns here ({} patches lit this frame): the guests burn the same patches", lit.len());
    }
    *sent += lit.len() as u64;
    online_state.repl.grass_lit.extend(lit.into_iter().map(grass_effect));
}

/// A lit (or burnt-out) patch as the effect the guests take.
pub(super) fn grass_effect(p: nvf_play::grass_fire::LitPatch) -> Effect {
    // A player's (the host's own reference is another player on a guest): none.
    let by = p.by.filter(|b| *b != FormId::PLAYER_REF).map_or(0, |b| b.0);
    Effect::GrassFire { x: p.key.0, y: p.key.1, z: p.z, fire: p.fire, item: p.item.0, by, secs: p.secs }
}

/// The host's: each body at rest here (`crate::ragdoll::Ragdolls::rest`, not one still
/// falling) as a [`Value::Pose`], for the guests ([`corpses_in`]). Sent with the actors the
/// host draws or simulates (`host_side`), so a guest that comes by later gets it too.
pub(super) fn corpses_out(mut online_state: ResMut<OnlineState>, ragdolls: Res<crate::ragdoll::Ragdolls>, time: Res<Time>, mut last: Local<f32>) {
    let online_state = &mut *online_state;
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) || online_state.peers.is_empty() {
        online_state.repl.host_rest.clear();
        return;
    }
    // As often as the change log goes out (`TICK`).
    let now = time.elapsed_secs();
    if now - *last < TICK {
        return;
    }
    *last = now;
    let r = &mut online_state.repl;
    r.host_rest.retain(|id, _| ragdolls.rest.contains_key(id) && !ragdolls.falling.contains(id));
    for (&id, rest) in ragdolls.rest.iter().filter(|(id, _)| !ragdolls.falling.contains(id) && **id != FormId::PLAYER_REF.0) {
        let pose = Value::Pose { bones: rest.iter().map(|b| b.as_ref().map(pose_bone)).collect() };
        if r.host_rest.get(&id) != Some(&pose) {
            r.host_rest.insert(id, pose);
        }
    }
}

/// How often the falling bodies are told (seconds), and how many of them each player at
/// most, the nearest first [design: a body of 18 bones is about 200 bytes, so ten are 30 KB
/// a second for the few seconds they fall].
const FALLS_EVERY: f32 = 1.0 / 15.0;
const FALLS_NEAR: usize = 10;

/// The server's: its actors' bodies falling now, for the players near them, whose games
/// have their own fall after these (`client::falls`, online-server.md §26.303). Where each
/// comes to rest goes by [`corpses_out`].
pub(super) fn falls_out(time: Res<Time>, online_state: Res<OnlineState>, srepl: Res<crate::online::ServerReplication>, sessions: Res<super::Sessions>, phys: Option<Res<nvf_play::phys::PhysState>>, mut last: Local<f32>) {
    let (Some(link), Some(phys)) = (online_state.link.as_ref().filter(|l| l.is_host()), phys) else { return };
    let now = time.elapsed_secs();
    if now - *last < FALLS_EVERY {
        return;
    }
    *last = now;
    let world = &phys.world;
    let falling: HashMap<u32, repl::Fall> = world
        .ragdolls()
        .filter(|&id| id != FormId::PLAYER_REF.0 && !world.is_object_ragdoll(id) && !world.ragdoll_asleep(id))
        .filter_map(|id| {
            let bones = world.ragdoll_nodes(id)?.iter().map(|n| n.as_ref().map(|n| pose_bone(&fnv_collide::Iso { translation: n.translation, rotation: n.rotation }))).collect();
            Some((id, repl::Fall { reference: id, rest: false, bones }))
        })
        .collect();
    if falling.is_empty() {
        return;
    }
    for (id, place, feet, _) in online_state.peers.guests(&sessions) {
        let off = |f: &repl::Fall| f.bones.iter().flatten().next().map_or(f32::MAX, |b| Vec3::from(b.at).distance_squared(Vec3::from(feet)));
        let mut near: Vec<(f32, &repl::Fall)> = srepl.stream.host_npcs.iter().filter(|n| n.space != 0 && npc_near(n, place, feet)).filter_map(|n| falling.get(&n.reference)).map(|f| (off(f), f)).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let near: Vec<repl::Fall> = near.into_iter().take(FALLS_NEAR).map(|(_, f)| f.clone()).collect();
        link.send_falls(id.slot(), &near);
    }
}

pub(crate) fn pose_bone(i: &fnv_collide::Iso) -> PoseBone {
    let r = &i.rotation;
    let m = Mat3::from_cols(Vec3::new(r[0], r[3], r[6]), Vec3::new(r[1], r[4], r[7]), Vec3::new(r[2], r[5], r[8]));
    let q = Quat::from_mat3(&m).normalize();
    PoseBone::new(i.translation, [q.x, q.y, q.z, q.w])
}
