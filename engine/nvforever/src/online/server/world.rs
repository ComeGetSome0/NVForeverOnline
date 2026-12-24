//! The server's world round its players (`online::server`): who hears whom, the NPCs
//! sent to each player, and the server's own setup (no player of its own).

use crate::online::*;

/// An online server: which of its players hear which (P4): those in the same place within
/// [`HEARING`] of each other, from their newest states, every [`HEARING_EVERY`]. The link
/// passes a player's state, look and animations on only to those
/// (`nvf_net::net::Session::set_interest`).
/// An invisible admin (`roles`, §26.154) is heard by nobody: the others' games draw no
/// body for it (out of hearing); it hears them as anyone does.
pub(in crate::online) fn share_interest(time: Res<Time>, online_state: Res<OnlineState>, sessions: Res<crate::online::Sessions>, mut at: Local<f32>) {
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let now = time.elapsed_secs();
    if now - *at < HEARING_EVERY {
        return;
    }
    *at = now;
    let players: Vec<(u8, Place, [f32; 3])> = online_state.peers.slots().filter_map(|(id, p)| p.samples.back().map(|(_, s)| (id, s.place, s.feet))).collect();
    let mut heard = hearing(&players);
    let hidden: Vec<u8> = online_state.peers.slots().map(|(id, _)| id).filter(|id| sessions.session(*id).is_some_and(|s| roles::is_hidden(&sessions, s))).collect();
    if !hidden.is_empty() {
        for near in heard.values_mut() {
            near.retain(|o| !hidden.contains(o));
        }
        // A player with no state yet hears everyone the link has (no list): it gets one
        // without the invisible.
        let all: Vec<u8> = online_state.peers.slots().map(|(id, _)| id).collect();
        for &id in &all {
            heard.entry(id).or_insert_with(|| all.iter().copied().filter(|o| *o != id && !hidden.contains(o)).collect());
        }
    }
    link.set_interest(heard);
}

/// Who hears whom among `players` (id, place, feet): those in the same place within
/// [`HEARING`] (pure, [`share_interest`]).
pub(crate) fn hearing(players: &[(u8, Place, [f32; 3])]) -> HashMap<u8, Vec<u8>> {
    let mut by_place: HashMap<Place, Vec<(u8, [f32; 3])>> = HashMap::new();
    for &(id, place, feet) in players {
        by_place.entry(place).or_default().push((id, feet));
    }
    let mut out = HashMap::new();
    for &(id, place, feet) in players {
        let near = by_place[&place].iter().filter(|(o, f)| *o != id && (f[0] - feet[0]).hypot(f[1] - feet[1]) <= HEARING).map(|(o, _)| *o).collect();
        out.insert(id, near);
    }
    out
}

/// An online server's game (online-server.md §20, phase G): it has no player. The game
/// engine still keeps a player reference (0x14) and a place for it: on a server that is
/// only the start place (`StartPlace`: where its world was started, `--cell`, `--load`),
/// for starting the world. 0x14 is out of the world (disabled: no actor sees, fights or
/// meets it; `tdetect`'s switch leaves the players' stand-ins seen), a shared script's
/// `player` with no subject names nobody (`fnv_game::Game::no_player`), and no cells are
/// loaded for it (`Game::set_no_player`, `world::stream`, `nvf_play::no_own_player`): the
/// world runs round the players only. Its clock runs at `--timescale` (§11, D4).
pub(in crate::online) fn server_setup(
    time: Res<Time>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut told: Local<bool>,
    mut nobody: Local<(f32, u64)>,
) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    // The server's clock runs at its `--timescale` (online-server.md §11, D4).
    if let Some(sim) = sim.as_deref_mut() {
        let want = *SERVER_TIMESCALE.get().unwrap_or(&1.0);
        if sim.world.time_scale().is_some_and(|s| (s as f32 - want).abs() > 1e-3) {
            match sim.world.set_time_scale(want) {
                Ok(()) => info!("online server: TimeScale {want} (game seconds a real second)"),
                Err(e) => warn_once!("online server: TimeScale cannot be set: {e}"),
            }
        }
    }
    // `IsOnlineServer`, and the players are the stand-ins only (`fnv_game::online_fns`).
    rt.game.online_server = true;
    // Scripted references outside the players' own cells run one tick in three (§26.97;
    // `NVF_SERVER_CALM_SCRIPTS` sets another, 1: every tick, for measuring).
    static CALM_SCRIPTS: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    rt.game.calm_script_ticks = *CALM_SCRIPTS.get_or_init(|| nvf_play::online_aid("NVF_SERVER_CALM_SCRIPTS").and_then(|v| v.parse().ok()).unwrap_or(3));
    // Zones take their minimum level, or the first player's (`respawn`, §26.28).
    rt.game.zone_level_min = super::respawn::zone_level_min();
    // Containers of loot come back without the Respawns flag too (`respawn`, §26.229).
    rt.game.refill_containers = super::respawn::containers_all();
    // The dead come back in zones that never reset too (`respawn`, §26.257).
    rt.game.respawn_in_every_zone = super::respawn::zones_all();
    // Nobody sits at the server to close a menu: a box that asks nothing is answered with
    // OK as it is shown, and any menu a script opens anyway (a box with buttons, the
    // tutorial, a level-up) is closed as CloseAllMenus closes it (a box's button 0). An
    // open menu holds the whole world: no NPC fought anywhere and the world was not
    // saved until the server was restarted [observed: the owner's server logs of
    // 2026-12-03, "Meyers has died!" and "Major Knight has died!", online-server.md 26.11].
    // (`nvf_play::script` logs the boxes answered so.) This system runs before the scripts:
    // a menu opened by this frame's scripts is closed on the next.
    rt.game.cfg.answer_ok_boxes = true;
    // Every box waiting behind the first too; bounded, in case a menu will not close.
    for _ in 0..64 {
        let Some(code) = rt.game.menu else { break };
        let front = (code == fnv_game::game::menus::MESSAGE).then(|| rt.game.boxes.first().copied()).flatten();
        rt.game.close_all_menus();
        info!(
            "online server: menu {code}{} closed (nobody sits at the server; a box gets its first button)",
            front.map_or_else(String::new, |f| format!(" (message {})", rt.game.data.name(f)))
        );
    }
    // No player: 0x14 out of the world, a shared script's `player` with no subject names
    // nobody, and no cells loaded for it.
    {
        if !rt.game.no_player {
            rt.game.set_no_player();
            info!("online server: no player of its own: 0x14 is out of the world, a shared script's player names nobody, and only its players' cells are loaded and drawn");
        }
        if let Some(sim) = sim.as_deref_mut() {
            if sim.world.is_enabled(FormId::PLAYER_REF).unwrap_or(false) {
                let _ = sim.world.set_enabled(FormId::PLAYER_REF, false);
            }
        }
        let now = time.elapsed_secs();
        let n = rt.game.player_named_nobody.load(std::sync::atomic::Ordering::Relaxed);
        if n != nobody.1 && now - nobody.0 >= NOBODY_EVERY {
            info!("online server: scripts named player with no subject {} times so far: nobody, the calls skipped", n);
            *nobody = (now, n);
        }
    }
    if !rt.game.toggles.detection_off {
        rt.game.toggles.detection_off = true;
        if !std::mem::replace(&mut *told, true) {
            info!("online server: 0x14 is seen by no actor (tdetect): it is the start place, not a player");
        }
    }
}

/// How often a host reads its NPCs' health again for the guests' bars ([`share_npcs`]).
pub(in crate::online) const HEALTH_EVERY: f32 = 0.25;

/// A host's NPCs as it draws them, for the guests (module notes).
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(in crate::online) fn share_npcs(
    mut online_state: ResMut<OnlineState>, mut vet: ResMut<crate::online::ServerChecks>, mut srepl: ResMut<crate::online::ServerReplication>,
    actors: Query<(&RefVisual, &Transform, Option<&Locomotion>, Option<&WeaponHold>, Has<Dying>, &InheritedVisibility, Option<&crate::furniture::OnFurniture>, Option<&crate::outfits::Dressed>), (With<crate::limbs::ActorRig>, Without<Puppet>)>,
    fighters: Res<Fighters>,
    mut attacks: MessageReader<PlayAttack>,
    (mut told, mut sent_at, mut health_at, mut would): (Local<usize>, Local<HashMap<u32, [f32; 3]>>, Local<(f32, HashMap<u32, u8>)>, Local<(f32, HashSet<u32>)>),
    (mut sim, actor_world, time): (Option<ResMut<nvf_play::sim::SimState>>, Option<Res<ActorWorld>>, Res<Time>),
    (residents, streamer, world, mut script): (Option<Res<Residents>>, Res<Streamer>, Option<Res<WorldData>>, Option<ResMut<nvf_play::script::ScriptState>>),
) {
    let vet = &mut *vet;
    let srepl = &mut *srepl;
    let online_state = &mut *online_state;
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else {
        attacks.clear();
        return;
    };
    for a in attacks.read().filter(|a| matches!(a.kind, Move::Attack)) {
        let c = srepl.npc_attacks.entry(a.actor).or_default();
        *c = c.wrapping_add(1);
    }
    if online_state.peers.is_empty() {
        srepl.stream.clear_npcs();
        return;
    }
    // The other players' actors are drawn as puppets here (the puppet only says so once
    // it is first posed, `act`): a guest's own stand-in, sent as an NPC, stood frozen where
    // it was first drawn.
    let players: HashSet<u32> = online_state.peers.values().filter_map(|p| p.actor).map(|r| r.0).collect();
    // The residents simulated round a guest away from the host and not drawn (`areas`).
    let undrawn = {
        let _span = info_span!("share_npcs::undrawn").entered();
        match (residents.as_deref(), world.as_deref()) {
            (Some(res), Some(world)) => res.simulated_undrawn(world, &streamer),
            _ => Vec::new(),
        }
    };
    // Hostile to the players in this game: fighting one or ready to attack one, as this
    // game's compass judges it for its own player. A guest's game runs none of the
    // host's scripts (StartCombat, SetEnemy, a faction's turn) and has no fights of its
    // own, so its compass shows what the host's world says (Boulder City: the Khans
    // turned on the host and showed 0 hostile on the guest's compass, laptop 2026-11-09).
    let mut hostile: HashSet<u32> = HashSet::new();
    // The weapon a weapon use (a Use Weapon package, the UseWeapon function) has it fire:
    // the combat AI's pose has none for it, so a guest drew its shots as punches with no
    // gun in its hands (Boone's sniper shot at Novac, Novac runs on 9e66, 2026-11-09).
    let mut using: HashMap<u32, FormId> = HashMap::new();
    if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
        let _span = info_span!("share_npcs::hostile").entered();
        let refs: Vec<u32> = actors.iter().map(|(v, ..)| v.0).filter(|r| !is_puppet(*r) && !players.contains(r)).chain(undrawn.iter().map(|u| u.0)).collect();
        let others: Vec<FormId> = players.iter().map(|&p| FormId(p)).collect();
        // Who would attack a player is asked again [`HEALTH_EVERY`] seconds apart and kept
        // between, as the health is: asked of every actor every frame it was most of
        // this system's time (4.4 of 6.3 ms with 1200 actors, online-server.md §26.98).
        // Who fights one is read every frame.
        let ask = time.elapsed_secs() >= would.0;
        if ask {
            would.0 = time.elapsed_secs() + HEALTH_EVERY;
            would.1.clear();
        }
        let would = &mut would.1;
        nvf_play::script::with_world(rt, sim, |rt| {
            let g = &mut rt.game;
            for r in refs {
                let id = FormId(r);
                if g.is_dead(id) {
                    continue;
                }
                let fighting = g.awareness.get(id).and_then(|a| a.combat_target()).is_some_and(|(t, _)| t == FormId::PLAYER_REF || others.contains(&t));
                if ask && g.would_attack(id, FormId::PLAYER_REF) {
                    would.insert(r);
                }
                if fighting || would.contains(&r) {
                    hostile.insert(r);
                }
                if let Some(w) = g.active_weapon_use(id).and_then(|u| u.weapon) {
                    using.insert(r, w);
                }
            }
        });
    }
    // What decides each one's look: its base, and the level and rolls its leveled picks
    // were drawn with ([`follow_looks`]).
    let rolls = actor_world.as_deref().and_then(|w| w.rolls.lock().ok().map(|r| r.clone())).unwrap_or_default();
    let mut npcs = Vec::new();
    // Knocked down and lying here: the guests' copies lie too (queue item 104).
    let knocked = |r: u32| script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.knockout(FormId(r)).is_some_and(|k| k.lying()));
    // A knocked-down body lies and gets up as a `Dying` too (`knockouts.rs`): only the
    // dead are sent as dead, or a guest's copy died with it and was raised again when it
    // stood up, without its get-up.
    let out_cold = |r: u32| script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.knockout(FormId(r)).is_some() && !rt.game.is_dead(FormId(r)));
    let drawn_span = info_span!("share_npcs::drawn").entered();
    for (v, t, lo, hold, dying, seen, on, dressed) in &actors {
        // The dead too, out of sight or not: a guest lays its own body down.
        if (!seen.get() && !dying) || is_puppet(v.0) || players.contains(&v.0) || !feet_placed(t.translation.to_array()) {
            continue;
        }
        let r = v.0;
        let pitch = fighters.pitch(r);
        let mut flags = 0;
        flags |= if lo.is_some_and(|l| l.velocity[0].hypot(l.velocity[1]) > 1.0) { npc_flag::MOVING } else { 0 };
        flags |= if hold.is_some_and(|h| h.drawn) { npc_flag::DRAWN } else { 0 };
        flags |= if lo.is_some_and(|l| l.sneaking) { npc_flag::SNEAKING } else { 0 };
        flags |= if dying && !out_cold(r) { npc_flag::DEAD } else { 0 };
        flags |= if knocked(r) { npc_flag::KNOCKED } else { 0 };
        flags |= if pitch.is_some() { npc_flag::AIMING } else { 0 };
        flags |= if fighters.sights(r) { npc_flag::SIGHTS } else { 0 };
        // Getting off, or asked to while still getting on, is sent as off: a guest starts
        // its own getting-off clip with the host's, not once the host's has ended (then it
        // stood up 3.4 s late and was put 187 units on where the host had walked it
        // meanwhile, armwrestle-c's desktop run 2026-11-12; the Dead Horses off their
        // push-up spots got off 8 s late and were put 82-165 units on, laptop
        // deadhorse-spears b015).
        // Drawn but not seated yet while it is put on at once: sent as on (item 204d).
        let (furniture, seated) = sent_furniture(on.map(|f| (f.furniture(), f.seated(), f.leaving())), residents.as_deref().and_then(|res| res.being_put_on(r)));
        flags |= if seated { npc_flag::SEATED } else { 0 };
        // Drawn here further on than last frame than any run goes (item 187 (a): a guest
        // put the Dead Horses 153-160 units on with no pause in these states).
        if let Some(was) = sent_at.insert(r, t.translation.to_array()) {
            let far = (t.translation.x - was[0]).hypot(t.translation.y - was[1]);
            if far > NPC_JUMP {
                info!("online: {r:08X} drawn here {far:.0} units on from last frame (sent so){}", if furniture != 0 { ", on furniture" } else { "" });
            }
        }
        let level = actor_world.as_deref().map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(r));
        npcs.push(NpcState {
            reference: r,
            feet: t.translation.to_array(),
            heading: crate::nav::tr_heading(t),
            pitch: pitch.unwrap_or(0.0),
            flags,
            // Its fighting pose's weapon, else its weapon use's, else the one drawn on it.
            weapon: fighters.weapon(r).or_else(|| using.get(&r).copied()).or_else(|| dressed.and_then(|d| d.weapon).filter(|_| hold.is_some_and(|h| h.drawn))).map_or(0, |w| w.0),
            attacks: srepl.npc_attacks.get(&r).copied().unwrap_or(0),
            furniture,
            base: sim.as_deref().and_then(|s| s.base_of(r)).map_or(0, |b| b.0),
            level: level.level,
            all_levels: level.all_levels,
            rolls: rolls.get(&r).copied().unwrap_or(0).min(127) as u8,
            hostile: hostile.contains(&r),
            // Where its AI has it first: a script's MoveTo of a resident moves the walker,
            // and the reference's cell can still name where it was (Jeannie May, moved
            // out of her house at Novac, was sent as inside it and hidden on the guest).
            space: residents
                .as_deref()
                .and_then(|res| res.walker_of(r))
                .map(|(space, ..)| match space {
                    fnv_nav::Space::Interior(c) | fnv_nav::Space::World(c) => c,
                })
                .or_else(|| sim.as_deref().map(|s| space_of_ref(&s.world, FormId(r))))
                .unwrap_or(0),
            // Filled in below, as the host's world has it.
            health: nvf_net::net::HEALTH_UNKNOWN,
        });
    }
    drop(drawn_span);
    let _rest_span = info_span!("share_npcs::rest").entered();
    // The residents the host simulates in a guest's surroundings away from it and does
    // not draw (`areas`): where its AI has them (item 109).
    {
        let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
        for (r, base, space, feet, mut heading, walking) in undrawn {
            let dead = game.is_some_and(|g| g.is_dead(FormId(r)));
            let level = actor_world.as_deref().map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(r));
            let mut flags = if walking { npc_flag::MOVING } else { 0 };
            flags |= if dead { npc_flag::DEAD } else { 0 };
            flags |= if knocked(r) { npc_flag::KNOCKED } else { 0 };
            flags |= if fighters.weapon(r).is_some() && fighters.pitch(r).is_some() { npc_flag::AIMING | npc_flag::DRAWN } else { 0 };
            // One fighting a guest away from the host (`far_combat`): its weapon out and
            // drawn, turned to the player it fights and aiming at its chest, so a guest
            // draws it fighting and plays each of its attacks (the owner's online test of
            // 2026-11-28: NPCs near the players never drew their weapons).
            let far = srepl.far.fighters.get(&r).filter(|_| !dead);
            let mut pitch = 0.0;
            if let Some(f) = far {
                flags |= npc_flag::DRAWN | if f.weapon.is_some() { npc_flag::AIMING } else { 0 };
                if let Some(t) = online_state.peers.slot(f.target_player).and_then(|p| p.samples.back()).map(|&(_, s)| s.feet) {
                    let (dx, dy, dz) = (t[0] - feet[0], t[1] - feet[1], t[2] - feet[2]);
                    let flat = dx.hypot(dy);
                    if flat > 1.0 {
                        heading = dx.atan2(dy);
                        pitch = dz.atan2(flat);
                    }
                }
            }
            // On the furniture its AI has it on: the crucified at Nipton stay on their
            // crosses on a guest while the host is in the general store (item 204: sent
            // as none, they were taken off and put back on at once when it came out).
            let furniture = residents.as_deref().and_then(|res| res.furniture_of(r)).filter(|_| !dead);
            flags |= if furniture.is_some() { npc_flag::SEATED } else { 0 };
            npcs.push(NpcState {
                reference: r,
                feet,
                heading,
                pitch,
                flags,
                weapon: fighters.weapon(r).or(far.and_then(|f| f.weapon)).map_or(0, |w| w.0),
                attacks: srepl.npc_attacks.get(&r).copied().unwrap_or(0),
                furniture: furniture.unwrap_or(0),
                base: sim.as_deref().and_then(|s| s.base_of(r)).map_or(base, |b| b.0),
                level: level.level,
                all_levels: level.all_levels,
                rolls: rolls.get(&r).copied().unwrap_or(0).min(127) as u8,
                hostile: hostile.contains(&r),
                space: match space {
                    fnv_nav::Space::Interior(c) | fnv_nav::Space::World(c) => c,
                },
                health: nvf_net::net::HEALTH_UNKNOWN,
            });
        }
    }
    // One the host stopped drawing (gone through a load door, out of the loaded cells)
    // goes on being sent for a while from where its AI has it, so a guest stops drawing
    // it where it was last seen (item 179: Benny went through the Tops' elevator door on
    // the host and stood at the elevator on the guest for good).
    let now_secs = time.elapsed_secs();
    let sending: HashSet<u32> = npcs.iter().map(|n| n.reference).collect();
    srepl.sent_npcs.retain(|r, since| {
        if sending.contains(r) {
            if since.take().is_some() {
                info!("online: {r:08X} drawn here again: its own state goes to the guests");
            }
            return true;
        }
        if since.is_none() {
            info!("online: {r:08X} not drawn here: sent from where its AI has it for {NPC_LINGER} s");
        }
        now_secs - *since.get_or_insert(now_secs) < NPC_LINGER
    });
    if let Some(res) = residents.as_deref() {
        for (&r, _) in srepl.sent_npcs.iter().filter(|(r, _)| !sending.contains(r)) {
            let Some((space, feet, heading)) = res.walker_of(r) else { continue };
            let dead = script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_dead(FormId(r)));
            let level = actor_world.as_deref().map_or(fnv_sim::zones::LevelAt::plain(0), |w| w.level(r));
            // Its furniture as its AI has it, as for the undrawn above (item 204).
            let furniture = res.furniture_of(r).filter(|_| !dead);
            npcs.push(NpcState {
                reference: r,
                feet,
                heading,
                pitch: 0.0,
                flags: if dead { npc_flag::DEAD } else if furniture.is_some() { npc_flag::SEATED } else { 0 },
                weapon: 0,
                attacks: srepl.npc_attacks.get(&r).copied().unwrap_or(0),
                furniture: furniture.unwrap_or(0),
                base: sim.as_deref().and_then(|s| s.base_of(r)).map_or(0, |b| b.0),
                level: level.level,
                all_levels: level.all_levels,
                rolls: rolls.get(&r).copied().unwrap_or(0).min(127) as u8,
                hostile: false,
                space: match space {
                    fnv_nav::Space::Interior(c) | fnv_nav::Space::World(c) => c,
                },
                health: nvf_net::net::HEALTH_UNKNOWN,
            });
        }
    }
    for r in sending {
        srepl.sent_npcs.insert(r, None);
    }
    // The replication build dresses the guests' NPCs by the change log's Look (the
    // host's worn list, `replication`); two senders could disagree and the NPC would
    // flip between them, so this one stays quiet here (and no list is made for it: one
    // a drawn actor a frame was made and thrown away).
    link.set_wear(Vec::new());
    if npcs.len().abs_diff(*told) >= 5 || (*told == 0) != npcs.is_empty() {
        *told = npcs.len();
        info!("online: sending the guests {} NPCs", npcs.len());
    }
    // Each one's health as this world has it, for the bars over their heads on the guests'
    // screens: a guest's copy takes no damage (the owner's test of 2026-11-29: the bars
    // stayed full).
    // Read again [`HEALTH_EVERY`] seconds apart, kept between (P8's profile: read every
    // frame for every NPC it cost the server's frame a few milliseconds).
    let now_secs = time.elapsed_secs();
    if now_secs >= health_at.0 {
        health_at.0 = now_secs + HEALTH_EVERY;
        health_at.1.clear();
        if let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) {
            nvf_play::script::with_world(rt, sim, |rt| {
                for n in npcs.iter() {
                    let id = FormId(n.reference);
                    let max = rt.game.max_health(id);
                    if let (true, Ok(h)) = (max > 0.0, fnv_game::functions::actor_health(&mut rt.game, id)) {
                        health_at.1.insert(n.reference, ((h / max).clamp(0.0, 1.0) * 100.0).round() as u8);
                    }
                }
            });
        }
    }
    for n in npcs.iter_mut() {
        if let Some(&h) = health_at.1.get(&n.reference) {
            n.health = h;
        }
    }
    // Their places, for lag compensation (`authority`).
    if server() {
        vet.authority.note_npcs(&npcs, now_secs);
    }
    // The replication build sends them on its compact stream (`replication`).
    srepl.stream.take_npcs(npcs, now_secs);
}
