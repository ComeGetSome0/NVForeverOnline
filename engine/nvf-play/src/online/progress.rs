//! The multiplayer mailbox (private fork): what nvforever's `online` hears from the other
//! players and sends them, beside the link's own replication. Story online's shared
//! progression (the host's quest rewards and hand-outs, joint progression, shared saves,
//! everyone down loading the last one, a returning player's catch-up) was removed on
//! 2026-11-28 (docs/design/online-server.md §19); what is left serves an online server
//! and its clients:
//!
//! - **Kill and hit credit** (`fnv_game::online::kills`): a kill's XP and a hit's
//!   challenges for each player, in its own game.
//! - **An online server's**: its players' conversations (`fnv_game::remote_talk`), the
//!   rewards of its events (`OnlineReward`) and what its scripts give or take from a
//!   player (`PlayerChange`, `fnv_game::online_fns`).
//!
//! nvforever's `online` moves the messages: it sets [`OnlineProgress::role`], puts what it
//! heard in `inbox` and sends `outbox`.

use crate::script::ScriptState;
use bevy::prelude::*;
use fnv_sim::FormId;


#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    #[default]
    Solo,
    Host,
    Guest,
}

/// What one player sends another (nvf-net `net::Progress`, mapped by nvforever `online`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shared {
    /// Kill credit for player `to` (`fnv_game::online::kills`).
    KillCredit { to: u8, target: u32, target_base: u32, npc: bool, xp: u32, karma: i32, killer: bool, infamy: Vec<(u32, i32)> },
    /// `player`: the public id of the player it hit (0: an NPC; `net::Progress::HitCredit`).
    HitCredit { to: u8, target: u32, weapon: u32, part: u32, dealt: u32, critical: bool, crippled: bool, player: u32 },
    /// An online server's event reward for player `to` (`fnv_game::online_fns`;
    /// nvf-net `net::Progress::OnlineReward`).
    OnlineReward { to: u8, quest: u32, xp: u32, caps: u32, item: u32, count: u32 },
    /// An online server's conversations (`fnv_game::remote_talk`; nvf-net
    /// `net::Progress::TalkStart` … `TalkView`).
    TalkStart { npc: u32 },
    TalkChoose { index: u8 },
    TalkLeave,
    TalkSkip { lines: u32, response: u8 },
    TalkView { to: u8, view: Vec<u8> },
    /// What the server's script gave player `to` or took (`fnv_game::online_fns::PlayerChange`).
    PlayerChange { to: u8, xp: i32, karma: i32, item: u32, count: i32 },
}

/// The mailbox between this module and nvforever's `online`.
#[derive(Resource, Debug, Default)]
pub struct OnlineProgress {
    pub role: Role,
    /// Heard from player `id`.
    pub inbox: Vec<(u8, Shared)>,
    /// To send.
    pub outbox: Vec<Shared>,
    /// This player's id in the session (nvforever `online` sets it).
    pub my_id: Option<u8>,
    /// The host: each other player's actor in this world, by id (nvforever `online`).
    pub peer_actors: std::collections::BTreeMap<u8, FormId>,
    /// The other players in the session now, connected or not, and those heard from
    /// now (not lost), by id (nvforever `online`).
    pub present: std::collections::BTreeSet<u8>,
    pub connected: std::collections::BTreeSet<u8>,
    /// The other players' names, by id (nvforever `online`).
    pub peer_names: std::collections::BTreeMap<u8, String>,
    /// The host of an online server: the conversation view last sent to each player, and
    /// when (`fnv_game::remote_talk`).
    pub talk_sent: std::collections::BTreeMap<u8, (Vec<u8>, std::time::Instant)>,
    /// An online server's bankers (nvforever `online::terminals`, §26.105): a talk a
    /// player starts with one is not run, it is queued in [`OnlineProgress::banker_talks`]
    /// (the player, the banker) for the bank to open its screen.
    pub bankers: std::collections::BTreeSet<u32>,
    pub banker_talks: Vec<(u8, u32)>,
    /// A client of an online server: the NPCs whose lines the server alone has, as it told
    /// (nvforever `online::client::terminals`; `Game::online_talkers`).
    pub talkers: std::collections::BTreeSet<FormId>,
}

/// How often an online server sends an open conversation's view again, for a copy lost
/// on the way [design].
pub const TALK_RESEND: std::time::Duration = std::time::Duration::from_secs(1);

pub struct OnlineProgressPlugin;

impl Plugin for OnlineProgressPlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(OnlineProgress::default()).add_systems(Update, (take_inbox, send_out).chain().in_set(crate::PlaySet::Ui));
    }
}

/// What the other players sent.
fn take_inbox(
    mut p: ResMut<OnlineProgress>,
    mut script: Option<ResMut<ScriptState>>,
    mut sim: Option<ResMut<crate::sim::SimState>>,
    mut combat_text: Option<ResMut<crate::combat_text::CombatText>>,
) {
    let p = &mut *p;
    let inbox = std::mem::take(&mut p.inbox);
    for (id, what) in inbox {
        match what {
            // An online server runs its players' talks (`fnv_game::remote_talk`).
            Shared::TalkStart { npc } if p.role == Role::Host && p.bankers.contains(&npc) => {
                info!("remote talk: player {id} talks to the banker {npc:08X}: the bank's screen");
                p.banker_talks.push((id, npc));
            }
            Shared::TalkStart { .. } | Shared::TalkChoose { .. } | Shared::TalkLeave | Shared::TalkSkip { .. } if p.role == Role::Host => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let Some(&actor) = p.peer_actors.get(&id) else { continue };
                use fnv_game::remote_talk::TalkOut;
                let what = match what {
                    Shared::TalkStart { npc } => TalkOut::Start(FormId(npc)),
                    Shared::TalkChoose { index } => TalkOut::Choose(index as usize),
                    Shared::TalkSkip { lines, response } => TalkOut::Skip { lines, response },
                    _ => TalkOut::Leave,
                };
                let asked = what;
                let done = match sim.as_deref_mut() {
                    Some(sim) => crate::script::with_world(rt, sim, |rt| rt.game.run_remote_talk(actor, what)),
                    None => Err("no simulation world".to_string()),
                };
                match done {
                    Ok(()) => info!("remote talk: player {id} ({actor}): {asked:?}"),
                    Err(e) => warn!("remote talk: player {id} ({actor}): {asked:?} refused: {e}"),
                }
            }
            Shared::PlayerChange { to, xp, karma, item, count } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let c = fnv_game::online_fns::PlayerChange { player: FormId::PLAYER_REF, xp: f64::from(xp), karma: f64::from(karma), item: (item != 0 && count != 0).then_some((FormId(item), count)) };
                let taken = match sim.as_deref_mut() {
                    Some(sim) => crate::script::with_world(rt, sim, |rt| rt.game.take_player_change(&c)),
                    None => Err("no simulation world".to_string()),
                };
                match taken {
                    // No "+n XP" in the corner online (the owner, 2026-12-14, §26.138): the XP
                    // meter shows it.
                    Ok(got) => info!("online: the server's script: {c:?} (+{got} XP)"),
                    Err(e) => warn!("online: the server's script's change {c:?}: {e}"),
                }
            }
            Shared::TalkView { to, view } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let conv = if view.is_empty() {
                    None
                } else {
                    match serde_json::from_slice::<fnv_game::remote_talk::TalkView>(&view) {
                        Ok(v) => Some(v),
                        Err(e) => {
                            warn!("remote talk: the server's view could not be read: {e}");
                            continue;
                        }
                    }
                };
                // A view after this player left: nothing to show.
                if conv.is_some() || rt.game.remote_talk {
                    // With the world: the actor's own trading lines are looked up for the list.
                    match sim.as_deref_mut() {
                        Some(sim) => crate::script::with_world(rt, sim, |rt| rt.game.apply_remote_talk(conv)),
                        None => rt.game.apply_remote_talk(conv),
                    }
                }
            }
            Shared::OnlineReward { to, quest, xp, caps, item, count } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let r = fnv_game::online_fns::OnlineReward { player: FormId::PLAYER_REF, quest: FormId(quest), xp: f64::from(xp), caps: caps as i32, item: (item != 0 && count > 0).then_some((FormId(item), count as i32)) };
                // In the played world, as a script's change: outside it the caps and the item
                // went into the empty world the game holds between its turns and were lost
                // until the server's whole inventory came (§26.232).
                let taken = match sim.as_deref_mut() {
                    Some(sim) => crate::script::with_world(rt, sim, |rt| rt.game.take_online_reward(&r)),
                    None => Err("no simulation world".to_string()),
                };
                match taken {
                    Ok(got) => info!("online: the server's reward for {}: +{got} XP, {caps} caps{}", FormId(quest), if item != 0 { format!(", {count} x {}", FormId(item)) } else { String::new() }),
                    Err(e) => warn!("online: the server's reward for {}: {e}", FormId(quest)),
                }
            }
            Shared::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let c = fnv_game::online::kills::KillCredit {
                    player: FormId::PLAYER_REF,
                    target: FormId(target),
                    target_base: (target_base != 0).then_some(FormId(target_base)),
                    npc,
                    xp: f64::from(xp),
                    karma: f64::from(karma),
                    killer,
                    infamy: infamy.iter().map(|(r, d)| (FormId(*r), f64::from(*d))).collect(),
                };
                let got = rt.game.take_online_kill_credit(&c);
                info!("online: kill credit for {}: +{got} XP, karma {karma:+}{}", FormId(target), if killer { " (the kill)" } else { "" });
            }
            Shared::HitCredit { to, target, weapon, part, dealt, critical, crippled, player } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                // It struck and took health: in combat (`crate::online::combat_lock`,
                // §26.239); not a god, as the server holds none for it.
                if dealt > 0 && !crate::combat::god_mode() {
                    crate::online::combat_lock::engaged("struck");
                }
                // Its number over what it struck: the damage the host's game dealt
                // (`crate::combat_text`, online-server.md §26.67, §26.70).
                if let Some(t) = combat_text.as_deref_mut() {
                    t.heard.push(crate::combat_text::Heard { target, player, dealt, critical });
                }
                // A hit on another player counts to no challenge (it never did).
                if player != 0 {
                    continue;
                }
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let h = fnv_game::online::kills::HitCredit {
                    player: FormId::PLAYER_REF,
                    target: FormId(target),
                    weapon: (weapon != 0).then_some(FormId(weapon)),
                    part: (part != u32::MAX).then_some(part),
                    dealt: f64::from(dealt),
                    critical,
                    crippled,
                };
                rt.game.take_online_hit_credit(&h);
            }
            other => debug!("online: dropped {other:?} from player {}", id + 1),
        }
    }
}

/// What this game sends the others: kill and hit credit, and an online server's
/// messages (a client's talk requests; the server's rewards, players' changes and
/// conversation views).
fn send_out(mut p: ResMut<OnlineProgress>, script: Option<ResMut<ScriptState>>) {
    let Some(mut st) = script else { return };
    let Some(rt) = st.rt.as_mut() else { return };
    let host = p.role == Role::Host;
    if rt.game.online_talkers != p.talkers {
        rt.game.online_talkers.clone_from(&p.talkers);
    }
    // A client of an online server: its talk requests (`fnv_game::remote_talk`).
    for t in rt.game.take_remote_talk() {
        use fnv_game::remote_talk::TalkOut;
        p.outbox.push(match t {
            TalkOut::Start(npc) => Shared::TalkStart { npc: npc.0 },
            TalkOut::Choose(i) => Shared::TalkChoose { index: i.min(255) as u8 },
            TalkOut::Leave => Shared::TalkLeave,
            TalkOut::Skip { lines, response } => Shared::TalkSkip { lines, response },
        });
    }
    if !host {
        return;
    }
    // Kill and hit credit for the guests (`fnv_game::online::kills`, plan §4.2).
    let id_of = |a: FormId| p.peer_actors.iter().find(|(_, x)| **x == a).map(|(id, _)| *id);
    let mut credits = Vec::new();
    for c in rt.game.take_online_kill_credits() {
        let Some(to) = id_of(c.player) else { continue };
        credits.push(Shared::KillCredit { to, target: c.target.0, target_base: c.target_base.map_or(0, |b| b.0), npc: c.npc, xp: c.xp.max(0.0).round() as u32, karma: c.karma.round() as i32, killer: c.killer, infamy: c.infamy.iter().map(|(r, d)| (r.0, d.round() as i32)).collect() });
    }
    for h in rt.game.take_online_hit_credits() {
        let Some(to) = id_of(h.player) else { continue };
        credits.push(Shared::HitCredit { to, target: h.target.0, weapon: h.weapon.map_or(0, |w| w.0), part: h.part.unwrap_or(u32::MAX), dealt: h.dealt.max(0.0).round() as u32, critical: h.critical, crippled: h.crippled, player: 0 });
    }
    // What the server's scripts gave its players or took, each to its own player.
    for c in rt.game.take_player_changes() {
        let Some(to) = id_of(c.player) else { continue };
        let (item, count) = c.item.map_or((0, 0), |(i, n)| (i.0, n));
        credits.push(Shared::PlayerChange { to, xp: c.xp.round() as i32, karma: c.karma.round() as i32, item, count });
    }
    // An online server's event rewards, each to its own player (`fnv_game::online_fns`).
    for r in rt.game.take_online_rewards() {
        let Some(to) = id_of(r.player) else { continue };
        let (item, count) = r.item.map_or((0, 0), |(i, n)| (i.0, n.max(0) as u32));
        credits.push(Shared::OnlineReward { to, quest: r.quest.0, xp: r.xp.max(0.0).round() as u32, caps: r.caps.max(0) as u32, item, count });
    }
    p.outbox.extend(credits);
    // An online server: each player's conversation view, when it changed (and again every
    // TALK_RESEND while open).
    if host && rt.game.online_server {
        let now = std::time::Instant::now();
        let players: Vec<(u8, FormId)> = p.peer_actors.iter().map(|(i, a)| (*i, *a)).collect();
        // A player that left: its last view is forgotten.
        let here: std::collections::BTreeSet<u8> = players.iter().map(|(i, _)| *i).collect();
        p.talk_sent.retain(|id, _| here.contains(id));
        for (to, actor) in players {
            let conv = rt.game.talk_view(actor);
            let view = conv.as_ref().and_then(|c| serde_json::to_vec(c).ok()).unwrap_or_default();
            // Compared without the time left of the response, which changes every frame
            // (the review of 2026-11-27): sent when what is said or offered changes.
            let key = conv
                .map(|mut c| {
                    if let Some(l) = c.talk.line.as_mut() {
                        l.remaining = 0.0;
                    }
                    serde_json::to_vec(&c).unwrap_or_default()
                })
                .unwrap_or_default();
            let due = match p.talk_sent.get(&to) {
                Some((last, at)) => *last != key || (!key.is_empty() && now.duration_since(*at) >= TALK_RESEND),
                None => !key.is_empty(),
            };
            if due {
                p.talk_sent.insert(to, (key, now));
                p.outbox.push(Shared::TalkView { to, view });
            }
        }
    }
}
