//! A player's game following the server's world (`online::client`): the looks and
//! places of the server's NPCs, the hold of its own world while it joins, the services
//! it is offered and the NPCs' health bars.

use crate::online::*;

/// A guest's copies of the host's NPCs, made and drawn as the host's game made and draws
/// them (module notes): an actor the host's game created (a dynamic reference: Freeside's
/// thugs, PlaceAtMe'd by a script) is made here under the host's number, of the host's
/// base; and each NPC's leveled picks are read at the host's level with the host's rolls
/// (the picks are seeded by the reference, so the same number, level and rolls pick the
/// same: `fnv_actor::resolve`), and drawn again when that changes what is drawn. Before,
/// a guest rolled its own picks at its own player's level (queue 2026-11-07 item 28,
/// NPCs that looked different) and never drew the host's created actors (item 38).
/// Each is also dressed in what the host's game draws it wearing and holding
/// (`net::Msg::Wear`, `fnv_sim::World::dress_as`): carried items, outfits among them, are
/// rolled from each game's own random numbers, not seeded by the reference, so the same
/// NPC came out in another suit even at the same level (item 71).
#[allow(clippy::type_complexity)]
pub(in crate::online) fn follow_looks(
    mut commands: Commands,
    mut online_state: ResMut<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>,
    (mut script, mut sim, actor_world, mut residents): (Option<ResMut<nvf_play::script::ScriptState>>, Option<ResMut<nvf_play::sim::SimState>>, Option<Res<ActorWorld>>, Option<ResMut<Residents>>),
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    solo: Option<Res<nvf_play::save::JoinedServer>>,
) {
    let crepl = &mut *crepl;
    let online_state = &mut *online_state;
    let guest = online_state.link.as_ref().is_some_and(|l| !l.is_host() && l.id().is_some()) && !at_main_menu(main_menu.as_deref()) && solo.is_some();
    if !guest {
        crepl.looks_taken.clear();
        crepl.numbered = false;
        crepl.wear_heard.clear();
        crepl.wear_taken.clear();
        return;
    }
    let (Some(script), Some(sim), Some(aw)) = (script.as_deref_mut(), sim.as_deref_mut(), actor_world.as_deref()) else { return };
    let Some(rt) = script.rt.as_mut() else { return };
    if !crepl.numbered {
        sim.world.number_created_from(GUEST_CREATED);
        crepl.numbered = true;
        info!("online: this game's own created references are numbered from {GUEST_CREATED:#010X}, the host's keep theirs");
    }
    let newest: Vec<NpcState> = crepl.npcs.values().filter_map(|t| t.samples.back().map(|&(_, s)| s)).collect();
    let cell = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.cell);
    for s in newest {
        let r = FormId(s.reference);
        let key = (s.level, s.all_levels, s.rolls);
        if s.base == 0 || crepl.looks_taken.get(&r.0) == Some(&key) {
            continue;
        }
        let name = rt.game.data.name(FormId(s.base));
        if r.is_dynamic() {
            match sim.world.peek(r).map(|st| st.base) {
                None => {
                    let made = nvf_play::script::with_world(rt, sim, |rt| rt.game.create_as(r, FormId(s.base), cell, s.feet, [0.0, 0.0, s.heading], None));
                    match made {
                        Ok(_) => info!("online: {name} {r} made here as the host's game made it"),
                        Err(e) => warn!("online: the host's {name} {r} cannot be made here: {e}"),
                    }
                }
                Some(b) if b.0 != s.base => {
                    warn!("online: the host's {r} is {name}, this game's own {r} is {}: it is not drawn here", rt.game.data.name(b));
                    continue;
                }
                Some(_) => {}
            }
        }
        // Taken only once it is known here, so one heard before is taken again.
        let Some(base) = sim.base_of(r.0) else { continue };
        crepl.looks_taken.insert(r.0, key);
        let drawn = |aw: &ActorWorld| aw.resolve(base.0, r.0).ok().map(|a| (a.npc, a.female, a.race, a.worn));
        let before = drawn(aw);
        let mut changed = false;
        let level = fnv_sim::zones::LevelAt { level: s.level, all_levels: s.all_levels };
        if s.level != 0 && aw.level(r.0) != level {
            // A placed actor's level is the world's (`zones::sync_levels` copies it); a
            // created one is drawn at the display level in both games.
            if !r.is_dynamic() {
                sim.world.set_level(r, level);
            }
            if let Ok(mut l) = aw.levels.lock() {
                l.insert(r.0, level);
            }
            changed = true;
        }
        let rolls = u32::from(s.rolls);
        if aw.rolls.lock().map_or(0, |m| m.get(&r.0).copied().unwrap_or(0)) != rolls {
            if let Ok(mut m) = aw.rolls.lock() {
                m.insert(r.0, rolls);
            }
            rt.game.extra.entry(r).or_default().rolls = rolls;
            changed = true;
        }
        let after = drawn(aw);
        if changed && after != before {
            let again = residents.as_deref_mut().is_some_and(|res| res.redraw(&mut commands, r.0));
            let what = after.as_ref().map_or_else(|| "nothing".to_string(), |a| rt.game.data.name(a.0));
            info!("online: {name} {r} takes the host's leveled pick ({what}, level {}, rolls {rolls}){}", s.level, if again { ": drawn again" } else { "" });
        }
    }
    // Dressed as the host's game draws it (item 71): the outfits follow the inventory,
    // so it is drawn again in it (`outfits::follow_inventory`).
    let heard: Vec<(u32, Vec<u32>)> = crepl.wear_heard.iter().filter(|(r, w)| crepl.wear_taken.get(*r) != Some(*w)).map(|(r, w)| (*r, w.clone())).collect();
    for (r, items) in heard {
        let id = FormId(r);
        // An actor the host's game made, not made here yet: later.
        if sim.world.peek(id).is_none() && sim.world.placed.get(id).is_none() {
            continue;
        }
        let ids: Vec<FormId> = items.iter().map(|&i| FormId(i)).collect();
        match sim.world.dress_as(id, &ids) {
            Ok(true) => {
                let worn: Vec<String> = ids.iter().map(|&i| rt.game.data.name(i)).collect();
                info!("online: {} {id} dressed as the host's game has it: {}", rt.game.data.name(id), worn.join(", "));
            }
            Ok(false) => {}
            Err(e) => warn!("online: {id} cannot be dressed as the host's game has it: {e}"),
        }
        crepl.wear_taken.insert(r, items);
    }
}

/// Whether a joining guest's own world logic is held: from the host's welcome
/// (`joining`, `nvf_play::save::JoinAsked`) until the game is first flagged a guest
/// (`seen_guest`; [`follow_npcs`] then turns it off itself), while the link is a guest's.
pub(in crate::online) fn holds_joining_world(joining: bool, seen_guest: bool, link_guest: bool) -> bool {
    joining && !seen_guest && link_guest
}

/// A joining guest runs none of its own world logic from the host's welcome: it is
/// flagged a guest ([`follow_npcs`]) only once its own game was kept
/// (`nvf_play::save::JoinedServer`), after the first frame past the loading screen, and that
/// frame ran its own quests. s182 (desktop two-window run, 2026-11-13): Dead Money's
/// NVDLC01MQ00 moved the joining guest out of the Sierra Madre bunker to the Mojave there
/// (its own bTeleportOut was still 0), so the host's later move to the bunker's trigger
/// left it "too far". Its triggers are held the same way (`script_trigger::held_for_guest`).
pub(in crate::online) fn hold_joining_world(online_state: ResMut<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>, joining: Option<Res<nvf_play::save::JoinAsked>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut seen_guest: Local<bool>) {
    let crepl = &mut *crepl;
    let Some(g) = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game) else { return };
    *seen_guest |= g.is_remote_client;
    let hold = holds_joining_world(joining.is_some(), *seen_guest, online_state.is_guest());
    if hold {
        if !crepl.joining_held {
            info!("replication: joining: this game's own world logic is held until the host's world reaches it");
        }
        crepl.joining_held = true;
        g.world_logic_off = true;
        g.story_plugins = STORY_PLUGINS.get().cloned().unwrap_or_else(|| vec![0]);
    } else if crepl.joining_held && !g.is_remote_client {
        info!("replication: joining ended before the host's world reached this game: its own world logic runs again");
        crepl.joining_held = false;
        g.world_logic_off = false;
    }
}

/// How long after the server's answer (seconds) actors it did not list are hidden at once.
const HIDE_AT_ONCE: f32 = 1.0;

/// A guest's game following the host's world (module notes): its actors' AI off, its
/// hits on them sent to the host, and its NPCs drawn as the host draws them.
#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub(in crate::online) fn follow_npcs(
    mut commands: Commands,
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, (mut pres, mut crepl): (ResMut<crate::online::ClientPresentation>, ResMut<crate::online::ClientReplication>),
    (mut residents, mut stats, mut script): (Option<ResMut<Residents>>, ResMut<CombatStats>, Option<ResMut<nvf_play::script::ScriptState>>),
    mut actors: Query<(Entity, &RefVisual, Option<&mut WeaponHold>, Option<&mut Locomotion>, Has<Remote>, Has<Dying>, &Transform), (With<crate::limbs::ActorRig>, Without<Puppet>)>,
    mut fighters: ResMut<Fighters>,
    actor_world: Option<Res<ActorWorld>>,
    (mut attacks, mut hits, mut fired, combat, mut changed): (MessageWriter<PlayAttack>, MessageWriter<ActorHit>, MessageWriter<nvf_play::combat::ShotFired>, Option<Res<nvf_play::combat::Combat>>, MessageWriter<nvf_play::RefChanged>),
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    mut told: Local<usize>,
    (sfx, listener, mut sounds, mut sim, loc): (Option<Res<Sfx>>, Option<Res<Player>>, MessageWriter<PlaySound>, Option<ResMut<nvf_play::sim::SimState>>, Option<Res<Location>>),
    solo: Option<Res<nvf_play::save::JoinedServer>>,
    mut knocked: Local<HashSet<u32>>,
    mut streamed_since: Local<Option<f32>>,
    arm: Option<Res<nvf_play::online::minigames::armwrestle::ArmBodies>>,
) {
    let pres = &mut *pres;
    let crepl = &mut *crepl;
    let now = time.elapsed_secs();
    let online_state = &mut *online_state;
    // The host's NPCs reach this game once it is kept as the guest's own (module notes).
    let guest = online_state.link.as_ref().is_some_and(|l| !l.is_host() && l.id().is_some()) && !at_main_menu(main_menu.as_deref()) && solo.is_some();
    // A guest on its way out (the host ended the lobby, or it chose the main menu) still
    // stands in the host's world while it autosaves and until the main menu is up: it
    // stays a guest's world, running none of its own world logic, scripts or triggers.
    // Before, the link's end made it its own world at once, and its player and the host's
    // ambushers standing in a trigger volume ran the trigger's quest script there (Tops
    // ambush: VMQTops objective 20 set on the guest's game, two-window check 2026-11-09).
    let parting = (online_state.ended || online_state.parting) && !at_main_menu(main_menu.as_deref());
    if !guest && parting && crepl.ai_was_off.is_some() {
        return;
    }
    let game = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game);
    if !guest {
        // Left the lobby: this game's world is its own again.
        if let Some(was) = crepl.ai_was_off.take() {
            online_state.parting = false;
            stats.relay = None;
            if let Some(r) = residents.as_deref_mut() {
                r.remote = None;
            }
            if let Some(g) = game {
                g.toggles.actors_ai_off = was;
                g.is_remote_client = false;
                g.world_logic_off = false;
                g.online_host_name = None;
                g.set_remote_speech(Vec::new(), |_| false);
            }
            // What the host's world hid of this one's is back.
            if let Some(sim) = sim.as_deref_mut() {
                for r in crepl.hidden.drain() {
                    let _ = sim.world.set_enabled(r, true);
                }
                for (r, was) in crepl.presence_was.drain() {
                    let _ = sim.world.set_enabled(r, was);
                }
            }
            crepl.presence_was.clear();
            crepl.presence = HostPresence::default();
            crepl.unheard.clear();
            pres.host_lines = None;
            for (e, v, _, _, marked, _, _) in &mut actors {
                if marked {
                    commands.entity(e).remove::<Remote>();
                    fighters.set_puppet(v.0, None);
                }
            }
            crepl.npcs.clear();
            info!("online: this game runs its own NPCs again");
        }
        return;
    }
    let Some(g) = game else { return };
    // Where the server's scripts put the NPCs it draws here, they are here too.
    let here = loc.as_deref().map(place_of);
    // A server has no place of its own (its state's is only the start's): a place it has
    // answered about is settled at once, its NPCs there heard afresh.
    let synced = crepl.arrival.synced_in(here).map(|(at, _)| at);
    let settled = synced.map(|at| at - HOST_SETTLE);
    // The host's disables come before its NPC samples (item 186: the Strip crowd the
    // host's scene disabled was enabled here again from the samples sent just before, and
    // 6 of 7 stayed standing): an NPC the host disabled is forgotten here, so the disable
    // below reaches it, and no older sample shows it again until the host enables it.
    for &(r, on) in &crepl.presence.fresh {
        if on {
            crepl.host_disabled.remove(&r);
        } else {
            crepl.host_disabled.insert(r);
            if crepl.npcs.remove(&r).is_some() {
                info!("online: the host disabled {}: not followed here any more", g.data.name(FormId(r)));
            }
        }
    }
    if let (Some(sim), Some(since)) = (sim.as_deref_mut(), settled) {
        for r in place_like_host(&mut sim.world, g, &crepl.npcs, &crepl.host_disabled, since + HOST_SETTLE, now) {
            crepl.hidden.remove(&r);
            crepl.unheard.remove(&r.0);
        }
    }
    // What the host's scripts enabled or disabled, all over its world (module notes); the
    // NPCs the host draws and the actors hidden here are left to the rest.
    if let Some(sim) = sim.as_deref_mut() {
        let (npcs, hidden) = (&crepl.npcs, &crepl.hidden);
        online_state.repl.enabled_heard.retain(|_, at| now - *at < STREAM_WINS);
        let streamed = &online_state.repl.enabled_heard;
        let skip = |r: FormId| npcs.contains_key(&r.0) || hidden.contains(&r) || streamed.contains_key(&r.0);
        let fresh = std::mem::take(&mut crepl.presence.fresh);
        let mut flipped = follow_presence(&mut sim.world, Flag::Enabled, &fresh, &skip, &mut crepl.presence_was);
        if !flipped.is_empty() {
            info!("online: {} references enabled or disabled as in the host's world", flipped.len());
        }
        if let Some(host) = crepl.presence.whole.take() {
            let own = undo_own_presence(&mut sim.world, Flag::Enabled, &host, &skip, &mut crepl.presence_was);
            if !own.is_empty() {
                info!("online: {} references this game alone enabled or disabled take the plugins' flags again", own.len());
            }
            flipped.extend(own);
        }
        // Their collision and their enable children's follow, as a script's Enable and
        // Disable here would have them (`nvf_play::RefChanged`): Sunny's bottles, enabled
        // with their marker on the host, were drawn here with no collision body, so a
        // guest's shots went through them to the fence (owner playtest 2026-11-22).
        if !flipped.is_empty() {
            for r in with_enable_children(sim.refs, flipped) {
                changed.write(nvf_play::RefChanged::new(r.0));
            }
        }
    }
    // This game's own actors near the host that the host's world does not have: hidden
    // (module notes). Only once the host's NPCs come, and the host has been here a while.
    // Away from the host too (item 157: a guest's own save kept the Honest Hearts caravan
    // alive at Northern Passage, dead in Zion in the host's world): round this player,
    // once the host has streamed its actors of this place near here for a while (the
    // undrawn residents round away guests, `share_npcs`), so the host simulates this area.
    let mine = listener.as_deref().map(|p| p.feet);
    let my_space = here.map_or(0, |p| match p {
        Place::Interior(c) | Place::Exterior(c) => c,
    });
    let streamed_here = mine.is_some_and(|me| {
        my_space != 0 && crepl.npcs.values().filter_map(|t| t.samples.back()).any(|(_, n)| n.space == my_space && (n.feet[0] - me[0]).hypot(n.feet[1] - me[1]) <= HIDE_REACH)
    });
    let away = settled.is_none() && streamed_here;
    if away {
        streamed_since.get_or_insert(now);
    } else {
        *streamed_since = None;
    }
    // Round this player: a server has no place of its own (the host's feet of the peer
    // model, its start place on a server, are no centre, §26.60).
    let centre = match (settled.filter(|s| now - s >= HIDE_AFTER), *streamed_since, mine) {
        (Some(_), _, Some(me)) => Some(me),
        (None, Some(since), Some(me)) if now - since >= HIDE_AFTER => Some(me),
        _ => None,
    };
    // Behind an interior's loading screen and just after: this game's own actors there the
    // server did not list are hidden at once, not after [`HIDE_AFTER`].
    if let (Some(sim), Some(Place::Interior(c)), Some((at, listed))) = (sim.as_deref_mut(), here, crepl.arrival.synced_in(here)) {
        if now - at <= HIDE_AT_ONCE {
            for (_, v, ..) in &actors {
                let id = FormId(v.0);
                if is_puppet(v.0) || listed.contains(&v.0) || crepl.npcs.contains_key(&v.0) || space_of_ref(&sim.world, id) != c || !crepl.hidden.insert(id) {
                    continue;
                }
                info!("online: {} is not in the server's world here: hidden before it is seen", g.data.name(id));
                let _ = sim.world.set_enabled(id, false);
            }
        }
    }
    match (sim.as_deref_mut(), centre) {
        (Some(sim), Some(centre)) if synced.is_some() || !crepl.npcs.is_empty() => {
            // In this player's own space only: an interior's coordinates say nothing of
            // the worldspace's, and the other way round.
            let drawn: Vec<(u32, [f32; 3])> = actors.iter().filter(|(_, v, ..)| my_space == 0 || space_of_ref(&sim.world, FormId(v.0)) == my_space).map(|(_, v, _, _, _, _, t)| (v.0, t.translation.to_array())).collect();
            let heard: HashSet<u32> = crepl.npcs.keys().copied().collect();
            // The whole square of cells the server sends this player the NPCs of, or the
            // whole interior (§26.144): within [`HIDE_REACH`] alone, an actor of this game
            // farther off that the server's world does not have there was drawn where
            // this game had it, and went only once the player came near.
            let near = match here {
                Some(Place::Interior(_)) => Near::Whole,
                _ => Near::Cells(AREA_CELLS),
            };
            let missing = not_in_hosts_world(&drawn, &heard, centre, near);
            crepl.unheard.retain(|r, _| missing.contains(r));
            for r in missing {
                let since = *crepl.unheard.entry(r).or_insert(now);
                if now - since < HIDE_AFTER || !crepl.hidden.insert(FormId(r)) {
                    continue;
                }
                info!("online: {} is not in the host's world here: hidden{}", g.data.name(FormId(r)), if away { " (away from the host)" } else { "" });
                let _ = sim.world.set_enabled(FormId(r), false);
            }
        }
        _ => crepl.unheard.clear(),
    }
    // The lines the host's NPCs are saying, as long as each lasts.
    let me = online_state.link.as_ref().and_then(|l| l.id());
    let lines = pres.host_lines.as_ref().map_or_else(Vec::new, |(at, lines)| lines_in(lines, now - at, me));
    let npcs = &crepl.npcs;
    g.set_remote_speech(lines, |r| npcs.contains_key(&r.0));
    if crepl.ai_was_off.is_none() {
        crepl.ai_was_off = Some(g.toggles.actors_ai_off);
        stats.relay = Some(Vec::new());
        info!("online: the host runs the world: this game's NPCs follow the host's");
    }
    // Kept off (a console `tai` would turn it back on).
    g.toggles.actors_ai_off = true;
    g.is_remote_client = true;
    // Replication (phase 4): the host runs the world's logic, this game draws it (held
    // already while joining, [`hold_joining_world`]).
    if !g.world_logic_off || std::mem::take(&mut crepl.joining_held) {
        g.world_logic_off = true;
        g.story_plugins = STORY_PLUGINS.get().cloned().unwrap_or_else(|| vec![0]);
        info!("replication: this guest runs no world logic (story plugins {:?}); the host's world is drawn", g.story_plugins);
    }
    let host_name = Some(online_state.server_name.clone()).filter(|n| !n.is_empty());
    if g.online_host_name != host_name {
        g.online_host_name = host_name;
    }
    if let (Some(out), Some(link)) = (stats.relay.as_mut(), online_state.link.as_ref()) {
        let (forge, _) = authority::forged();
        for mut h in out.drain(..) {
            // Test aid: a forged hit, for the server's checks (`authority`).
            if let Some(m) = forge {
                h.dealt *= m;
            }
            // Another player's puppet goes by that player's public id (§26.57).
            let player = online_state.peers.iter().find(|(_, p)| p.puppet_ref() == h.target.0 && super::super::is_puppet(h.target.0)).map(|(id, _)| *id);
            info!("online: the host gets this game's hit on {}{} for {:.1}", h.target, player.map_or(String::new(), |p| format!(" (player #{p})")), h.dealt);
            link.send_hit(super::super::wire::encode_hit_on(&h, player));
            // Struck, it knows of this player: the server's word says so a moment later
            // (`server::noticed`, §26.252), after a next shot already on its way.
            if let Some(w) = g.detection.server_word.as_mut().filter(|_| player.is_none() && sim.as_deref().is_some_and(|s| s.is_actor(h.target.0))) {
                w.insert(h.target);
            }
        }
    }
    crepl.npcs.retain(|_, t| t.samples.back().is_some_and(|(at, _)| now - at < NPC_FORGET));
    let dt = time.delta_secs();
    let poses: HashMap<u32, RemotePose> = crepl
        .npcs
        .iter_mut()
        .filter_map(|(&r, t)| {
            // Its furniture as the host has it now (a chair, a bed, a cross: module notes).
            // Not a dead one's: Chet, killed on the host, sat down on his chair again on a
            // guest (desktop run for item 195).
            let heard = t.samples.back().map(|(_, s)| s).filter(|s| s.furniture != 0 && !s.has(npc_flag::DEAD)).map(|s| (arm.as_deref().map_or(s.furniture, |a| a.npc_furniture(r, s.furniture)), s.has(npc_flag::SEATED)));
            // A new host's first states (after a load) keep it on the furniture it is on
            // here until it says so too (item 204d).
            let dead = t.samples.back().is_some_and(|(_, s)| s.has(npc_flag::DEAD));
            let young = !dead && t.first_heard.is_some_and(|f| now - f < NPC_FIRST_HOLD);
            let furniture = furniture_here(heard, young, residents.as_deref().and_then(|res| res.furniture_of(r)));
            let space = t.samples.back().map_or(0, |(_, s)| s.space);
            // Faster than it runs (with room for a run's speed-ups) is a jump; Kimball's
            // and the Legion sniper's enables and first states at the Hoover Dam were
            // blended from where they were placed at 1165-1399 units/s (laptop 1110d).
            let top = residents.as_deref().and_then(|res| res.top_speed(r)).map_or(NPC_JUMP_SPEED, |run| (run * NPC_RUN_ROOM).min(NPC_JUMP_SPEED));
            t.delay = eased_delay(t.delay, t.spacing(), dt);
            let pose = t.pose(now - t.delay, top);
            if let (true, Some((feet, _, moving))) = (traced(r), pose) {
                info!("online trace: {r:08X} drawn at {now:.3} for {:.3} (top {top:.0}): ({:.0}, {:.0}, {:.0}) moving {moving}", now - t.delay, feet[0], feet[1], feet[2]);
            }
            pose.map(|(feet, heading, moving)| (r, RemotePose { feet, heading, moving, furniture, space }))
        })
        .collect();
    if poses.len().abs_diff(*told) >= 5 || (*told == 0) != poses.is_empty() {
        *told = poses.len();
        let mut some: Vec<String> = poses.keys().take(8).map(|r| format!("{r:08X}")).collect();
        some.sort();
        info!("online: following {} of the host's NPCs ({}...)", poses.len(), some.join(", "));
    }
    if let Some(r) = residents.as_deref_mut() {
        r.remote = Some(poses);
    }
    let mut bodies = HashSet::new();
    for (e, v, hold, lo, marked, dying, _) in &mut actors {
        let r = v.0;
        let Some(t) = crepl.npcs.get_mut(&r) else {
            if marked {
                commands.entity(e).remove::<Remote>();
                fighters.set_puppet(r, None);
            }
            continue;
        };
        let Some(&(_, s)) = t.samples.back() else { continue };
        if !marked {
            commands.entity(e).insert(Remote);
        }
        if !dying {
            bodies.insert(r);
        }
        let drawn = s.has(npc_flag::DRAWN);
        if let Some(mut h) = hold {
            if h.drawn != drawn {
                h.drawn = drawn;
            }
        }
        if let Some(mut lo) = lo {
            lo.set_sneaking(s.has(npc_flag::SNEAKING));
            // The host's NPC sets off when its samples say so, with no warning here: its
            // walk starts at once, fading from a standing fade, as a creature's does
            // (item 187: Vulpes at Nipton slid at 69 units/s on Idle as his walk-up
            // began on the guest) [design].
            if !lo.blend.set_off_at_once {
                lo.blend.set_off_at_once = true;
            }
        }
        if s.has(npc_flag::DEAD) {
            fighters.set_puppet(r, None);
            continue;
        }
        let attacked = t.played.is_some_and(|a| a != s.attacks);
        t.played = Some(s.attacks);
        if attacked {
            t.attacked_at = Some(now);
        }
        let weapon = (s.weapon != 0).then_some(FormId(s.weapon));
        let sights = s.has(npc_flag::SIGHTS);
        // A creature's own attack and bare fists have no weapon drawn (`npc_flag::DRAWN` is a
        // held weapon's): their blows were never played (§26.3).
        let fists = is_melee(actor_world.as_deref(), weapon);
        let fighting = (drawn || fists) && (s.has(npc_flag::AIMING) || attacked || t.attacked_at.is_some_and(|at| now - at < AIM_AFTER_ATTACK));
        fighters.set_puppet(r, fighting.then_some(PuppetPose { pitch: s.pitch, weapon, sights, crouched: s.has(npc_flag::SNEAKING) }));
        if fighting && attacked {
            let melee = fists;
            attacks.write(PlayAttack { actor: r, weapon, melee, sights: sights && !melee, kind: Move::Attack, power: None, swing: melee.then(SwingPick::default) });
            // Its shot, heard as the host's NPC's is there (no shot is fired here).
            if let Some(snd) = weapon.filter(|_| !melee).and_then(|w| shot_sound(sfx.as_deref(), listener.as_deref(), w, s.feet)) {
                sounds.write(snd);
            }
            // And its muzzle flash at its gun's muzzle (`shot_fx`; item 176: Boone's shot
            // at Jeannie May showed nothing on the guest). Only the flash: no shot is
            // fired here, the host's hit comes as the host deals it.
            let projectile = weapon.filter(|_| !melee).and_then(|w| combat.as_deref()?.forms.chain(w, None)?.projectile);
            if let (Some(w), Some(projectile)) = (weapon, projectile) {
                let eye = [s.feet[0], s.feet[1], s.feet[2] + 100.0];
                let (sy, cy) = s.heading.sin_cos();
                let (sp, cp) = s.pitch.sin_cos();
                fired.write(nvf_play::combat::ShotFired { projectile, weapon: w, shooter: FormId(r), at: Some(eye), dir: Some([sy * cp, cy * cp, -sp]), mods: 0 });
            }
        }
    }
    // Deaths: dead here too; a body drawn now falls as the host's did (`deaths`). Not one
    // that was dead before this player came (back) to it: this game still had it alive, and
    // it fell a second time, from where it was then; it is shown lying, in the host's pose
    // once that is heard (`corpses_in`, online-server.md §26.274).
    for (&r, t) in &crepl.npcs {
        let Some(&(_, s)) = t.samples.back() else { continue };
        if !s.has(npc_flag::DEAD) || g.is_dead(FormId(r)) {
            continue;
        }
        g.extra.entry(FormId(r)).or_default().dead = true;
        if !t.seen_alive {
            info!("online: {} was dead before this player came: it does not fall again here", g.data.name(FormId(r)));
        } else if bodies.contains(&r) {
            hits.write(ActorHit { form_id: r, died: true, knocked_out: false, location: -1, crippled: false, part_crippled: false, torso_crippled: false, by: None, share: 1.0, guard_broken: false, weapon: None });
        }
    }
    // Knockdowns (queue item 104): lying here while the host's lies, held down (this
    // game's own clock would get it up after its time), and getting up when the host's
    // does; `knockouts.rs` draws the fall and the get-up from the game's knockout.
    knocked.retain(|r| crepl.npcs.contains_key(r));
    for (&r, t) in &crepl.npcs {
        let Some(&(_, s)) = t.samples.back() else { continue };
        let id = FormId(r);
        if g.is_dead(id) {
            knocked.remove(&r);
            continue;
        }
        let lying = g.knockout(id).is_some_and(|k| k.lying());
        if s.has(npc_flag::KNOCKED) {
            if !lying {
                let at = g.time;
                let e = g.extra.entry(id).or_default();
                e.knocked_out = Some(fnv_game::unconscious::KnockOut { cause: fnv_game::unconscious::Cause::KnockedDown, at, facing_up: None, held: false, rising: None, pushed: false, shove: None });
                e.unconscious = true;
                knocked.insert(r);
                info!("online: {} is knocked down in the host's world: down here too", g.data.name(id));
            }
        } else if knocked.remove(&r) {
            let at = g.time;
            let e = g.extra.entry(id).or_default();
            e.unconscious = false;
            if let Some(k) = e.knocked_out.as_mut().filter(|k| k.lying()) {
                k.rising = Some(at);
                info!("online: {} gets up in the host's world: up here too", g.data.name(id));
            }
        }
    }
}

/// A player's game: a server's player (once it heard the server's state) is offered the
/// masters' service lines though their quests are barred there
/// (`fnv_game::Game::online_services`, online-server.md §4, D2).
pub(in crate::online) fn player_setup(online_state: Res<OnlineState>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    let online = online_state.server_heard();
    // Test aid: every talk goes to the server (`fnv_game::remote_talk`).
    rt.game.remote_talk_all = online && nvf_play::online_aid("NVF_PLAY_TEST_REMOTE_TALK").is_some();
    if rt.game.online_services != online {
        rt.game.online_services = online;
        info!("online: {}", if online { "a server's player: vendors' and doctors' lines are offered though their quests are barred there" } else { "no server: service lines need their quest running" });
    }
}

/// A guest: the host's actors that came back (the server's world respawn,
/// online-server.md §26.28) are made anew here as the host made them: alive at their
/// authored place, their corpse taken away (`cell_resets.rs`); the actor stream then
/// draws them where the host has them.
///
/// Dressed as the host has it (§26.220, the owner's report of 2026-12-21: NPCs came back
/// naked, their clothes listed when looted): the server's view of its looted body
/// (`stash::Stashes::server_view`, §26.65) is dropped, so this game no longer holds the
/// living actor's inventory to the body's every half second (the server tells only bodies,
/// so that view never changed again); and it wears the host's last Look heard while it
/// was alive, not this game's own roll (a Look that came before it was made anew here
/// was overwritten by that roll, and the host does not send an unchanged Look again).
pub(in crate::online) fn respawned_npcs(mut online_state: ResMut<OnlineState>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    if online_state.repl.revived.is_empty() {
        return;
    }
    let revived = std::mem::take(&mut online_state.repl.revived);
    let st = &mut online_state.stash;
    for r in &revived {
        let had = st.server_view.remove(r).is_some();
        st.glance_pages.remove(r);
        st.to_mirror.remove(r);
        if had {
            st.view_dirty = true;
            info!("online: {r:#010X} came back: the server's view of its body is dropped here");
        }
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let repl = &online_state.repl;
    nvf_play::script::with_world(rt, sim, |rt| {
        for r in revived {
            if rt.game.came_back_on_host(FormId(r)) {
                info!("online: {} {:#010X} came back in the host's world: alive here too", rt.game.data.name(rt.game.world.placed.get(FormId(r)).map_or(FormId(r), |p| p.base)), r);
                if let Some(worn) = repl.alive_worn(r) {
                    if rt.game.world.wear_as(FormId(r), &worn).unwrap_or(false) {
                        info!("online: {r:#010X} dressed as in the host's game ({} items)", worn.len());
                    }
                }
            }
        }
    });
}

/// A guest: the host's NPCs' health it heard, for `nvf_play::world_marks`'s bars.
pub(in crate::online) fn npc_health_heard(online_state: Res<OnlineState>, heard: Option<ResMut<nvf_play::world_marks::NpcHealthHeard>>) {
    let Some(mut heard) = heard else { return };
    if online_state.link.as_ref().is_some_and(|l| !l.is_host()) {
        if heard.0 != online_state.repl.npc_health {
            heard.0.clone_from(&online_state.repl.npc_health);
        }
    } else if !heard.0.is_empty() {
        heard.0.clear();
    }
}
