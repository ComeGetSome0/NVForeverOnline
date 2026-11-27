//! Shared co-op progression (private fork, not upstream; owner's asks of 2026-11-04):
//!
//! - **Quest rewards.** When the host completes a quest, each guest gets that quest's XP
//!   and caps (`fnv_game::coop_rewards`: the host's game measures what its scripts gave
//!   for it; a guest takes it with `Game::take_coop_reward`). Item rewards stay the
//!   host's: they belong to a later "synced progression" option, not built.
//! - **Quests ended** (item 205). Each quest the host completes or fails (a Fail Quest
//!   stage, FailQuest) reaches each guest at once and in order ([`Shared::QuestEnded`]),
//!   apart from the completion's reward: its "Quest completed" or "Quest failed" line
//!   ("Quest failed" is NVForever's own words with no sound: the data has neither,
//!   docs/spec-notes/quest-messages.md §5) and a done row in the guest's quest list,
//!   beside the host's active quest (`Game::coop_host_ended`).
//!   Objectives have no failed state in this game (no SetObjectiveFailed among the
//!   functions [observed: schemas/script/functions.json]), so none is sent.
//! - **A save by anyone saves everyone** (anti-exploit: nobody keeps a save the others
//!   lack). A save this game makes is announced ([`Shared::Save`] out), and a save
//!   another player made is followed: this game saves the same kind as soon as saving is
//!   allowed (`save::not_now`). A followed save is not announced again, and an autosave
//!   (or system save) within [`AUTO_QUIET`] seconds of the last shared save is not
//!   announced either, so a trip that autosaves in every game does not set off rounds of
//!   saves. A guest's save is still its own game where it left it, with the character as
//!   it is now (`save::SoloBase`, commit f83a276a).
//! - **Everyone down: back to the last shared save.** When every player is down at once
//!   (the others lost or down: nobody left to revive) for [`DOWN_HOLD`] seconds, the
//!   host tells every game to load its last shared save ([`Shared::Reload`]) and loads
//!   its own [`RELOAD_DELAY`] seconds later, so the message is out before its game starts
//!   again. A load restarts the game with its lobby (nvforever `coop`), so the guests
//!   come back into the host's world as it was at that save. The last shared save's path
//!   is kept in [`SHARED_ENV`] across those restarts. A guest's save is its own game where
//!   it left it, so its new run is taken beside the host ([`REJOIN_ENV`]; item 152).
//!
//! - **A guest down far from everyone: its own last save.** A guest whose health runs out
//!   with no other player up near it (nobody to revive it; nvforever `coop` decides,
//!   [`CoopProgress::alone_down`]) loads its last save after [`ALONE_HOLD`] seconds, as a
//!   player alone does (owner, item 129 Q5). The load restarts its game, which rejoins the
//!   host's session as the same player. Without a save it respawns by another player.
//!
//! nvforever's `coop` moves the messages: it sets [`CoopProgress::role`] and
//! [`CoopProgress::everyone_down`], puts what it heard in `inbox` and sends `outbox`.

use crate::save::LoadRequest;
use crate::script::ScriptState;
use bevy::prelude::*;
use fnv_save::SaveKind;
use fnv_sim::FormId;
use std::path::PathBuf;

// Story co-op (docs/design/online-server.md §19): shared rewards' lines, shared saves,
// everyone down, the returning player's catch-up, the joint question, in
// `crate::coop_story`; named here too.
pub use crate::coop_story::*;

/// The last shared save's path, kept across the restart a load makes.
pub const SHARED_ENV: &str = "NVF_COOP_SHARED_SAVE";
/// Set on a guest that loads for everyone being down: its new run goes beside the host
/// (a guest's save is its own game where it left it; nvforever `coop::rejoin`).
pub const REJOIN_ENV: &str = "NVF_COOP_REJOIN_HOST";
/// Set for the run a load starts when that run must hold the syncing screen until it has
/// the host's world (queue item 186: a first join, or a save loaded after going down;
/// nvforever `coop::syncing`). Not set for ordinary loads.
pub const SYNC_ENV: &str = "NVF_COOP_SYNC_SCREEN";

/// This game's part in a co-op session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    #[default]
    Solo,
    Host,
    Guest,
}

/// Shared progression between the games (nvf-coop `net::Progress`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shared {
    Reward { quest: u32, xp: u32, caps: u32 },
    Save { stamp: u32, kind: SaveKind },
    Reload { stamp: u32 },
    /// A hand-out of the host's scripts (`fnv_game::coop_rewards`, items 112 and 114):
    /// `quest` 0 and `stage` `u32::MAX` for none (`nvf_coop::net::Progress::Gift`).
    Gift { batch: u32, item: u32, count: u32, quest: u32, stage: u32 },
    /// The host's quest completed or failed (`nvf_coop::net::Progress::QuestEnded`, item 205).
    QuestEnded { quest: u32, failed: bool },
    /// Joint progression (`fnv_game::coop_joint`): a guest's join choice and character.
    JointChoice { character: u64, on: bool },
    /// The host set a claimable stage, for the players whose bit is set in `to`.
    Stage { quest: u32, stage: i32, line: u32, line_end: bool, prior: Vec<i32>, to: u8 },
    StageResult { quest: u32, stage: i32, taken: bool },
    /// Kill credit for player `to` (shared-progression plan §4.2).
    KillCredit { to: u8, target: u32, target_base: u32, npc: bool, xp: u32, karma: i32, killer: bool, infamy: Vec<(u32, i32)> },
    HitCredit { to: u8, target: u32, weapon: u32, part: u32, dealt: u32, critical: bool, crippled: bool },
    /// `what` for player `to` alone: the host's catch-up for a player that came back
    /// ([`Returns`]; nvf-coop `net::Progress::For`).
    For { to: u8, what: Box<Shared> },
    /// An online server's event reward for player `to` (`fnv_game::online_fns`;
    /// nvf-coop `net::Progress::OnlineReward`).
    OnlineReward { to: u8, quest: u32, xp: u32, caps: u32, item: u32, count: u32 },
    /// An online server's conversations (`fnv_game::remote_talk`; nvf-coop
    /// `net::Progress::TalkStart` … `TalkView`).
    TalkStart { npc: u32 },
    TalkChoose { index: u8 },
    TalkLeave,
    TalkView { to: u8, view: Vec<u8> },
    /// What the server's script gave player `to` or took (`fnv_game::online_fns::PlayerChange`).
    PlayerChange { to: u8, xp: i32, karma: i32, item: u32, count: i32 },
}

impl Shared {
    /// Whether this is story co-op's (§19): the host's quest rewards and hand-outs, its
    /// quests ending, joint progression's offers and choices, shared saves and loads, a
    /// returning player's catch-up.
    pub fn story(&self) -> bool {
        matches!(
            self,
            Shared::Reward { .. } | Shared::Gift { .. } | Shared::QuestEnded { .. } | Shared::JointChoice { .. } | Shared::Stage { .. } | Shared::StageResult { .. } | Shared::Save { .. } | Shared::Reload { .. } | Shared::For { .. }
        )
    }
}

/// The mailbox between this module and nvforever's `coop`.
#[derive(Resource, Debug, Default)]
pub struct CoopProgress {
    pub role: Role,
    /// Every player is down now (the host's view; module notes).
    pub everyone_down: bool,
    /// A guest: this player is down with no other player up near it (module notes).
    pub alone_down: bool,
    /// Heard from player `id`.
    pub inbox: Vec<(u8, Shared)>,
    /// To send.
    pub outbox: Vec<Shared>,
    pub saves: SharedSaves,
    /// A guest: the hand-out batch being taken, and whether it had Caravan cards before it.
    pub gift_batch: Option<(u32, bool)>,
    /// A guest: hand-outs taken, waiting for their corner lines ([`HandOuts`]).
    pub hand_outs: HandOuts,
    /// This player's id in the session (nvforever `coop` sets it).
    pub my_id: Option<u8>,
    /// A guest: its join choice for joint progression (the join popup, plan §3.7);
    /// `None` until chosen. Sent to the host once with the character's ID.
    pub joint_on: Option<bool>,
    pub joint_sent: bool,
    /// The host: each guest's character and choice ([`Shared::JointChoice`]), by id.
    pub joint_peers: std::collections::BTreeMap<u8, (u64, bool)>,
    /// The host: each other player's actor in this world, by id (nvforever `coop`).
    pub peer_actors: std::collections::BTreeMap<u8, FormId>,
    /// The other players in the session now, connected or not, and those heard from
    /// now (not lost), by id (nvforever `coop`).
    pub present: std::collections::BTreeSet<u8>,
    pub connected: std::collections::BTreeSet<u8>,
    /// The other players' names, by id (nvforever `coop`).
    pub peer_names: std::collections::BTreeMap<u8, String>,
    /// The host: the players that dropped, and what they would have got ([`Returns`]).
    pub returns: Returns,
    /// A guest: the quests it was told the host went on without it in.
    pub unshared_told: std::collections::BTreeSet<u32>,
    /// A guest: the host's stage offers heard before this game was kept as its own
    /// (`save::SoloBase`, right after joining, when a catch-up comes), and since when.
    /// Taken in order once it is kept, at most [`HOLD_FOR`] later (duo 134, 2026-11-21:
    /// a returning guest's catch-up stages were lost this way).
    pub held: Vec<Shared>,
    pub held_since: Option<std::time::Instant>,
    /// The host of an online server: the conversation view last sent to each player, and
    /// when (`fnv_game::remote_talk`).
    pub talk_sent: std::collections::BTreeMap<u8, (Vec<u8>, std::time::Instant)>,
    /// Story co-op is off (docs/design/online-server.md §19: shared quest rewards and
    /// hand-outs, joint progression, shared saves, everyone down loading the last one, the
    /// catch-up of a player that comes back). nvforever `coop` sets it each frame: off on
    /// an online server and its clients; on (false) by default.
    pub story_off: bool,
}

/// How often an online server sends an open conversation's view again, for a copy lost
/// on the way [design].
pub const TALK_RESEND: std::time::Duration = std::time::Duration::from_secs(1);

pub struct CoopProgressPlugin;

impl Plugin for CoopProgressPlugin {
    fn build(&self, app: &mut App) {
        let mut p = CoopProgress::default();
        p.saves.last = std::env::var_os(SHARED_ENV).map(PathBuf::from).filter(|p| p.exists());
        let story = |p: Res<CoopProgress>| !p.story_off;
        app.insert_resource(p)
            .add_systems(Update, (take_inbox, joint_question.run_if(story), rewards, announce_saves.run_if(story), all_down.run_if(story), alone_down.run_if(story)).chain().in_set(crate::PlaySet::Ui))
            .add_systems(Update, follow_saves.run_if(story).after(crate::PlaySet::Ui));
    }
}

pub(crate) fn say(corner: &mut Option<ResMut<crate::corner_messages::CornerMessages>>, n: String) {
    info!("co-op: {n}");
    if let Some(c) = corner.as_mut() {
        c.push(n.into());
    }
}

/// What the other players sent: rewards taken, saves to follow, the reload.
fn take_inbox(
    mut p: ResMut<CoopProgress>,
    script: Option<ResMut<ScriptState>>,
    mut corner: Option<ResMut<crate::corner_messages::CornerMessages>>,
    mut load: MessageWriter<LoadRequest>,
    (mates, player_two): (Option<Res<crate::coop_social::SocialMates>>, Option<Res<crate::split_screen::PlayerTwo>>),
    mut quest_lines: Option<ResMut<crate::quest_messages::QuestMessages>>,
    (mut sim, solo): (Option<ResMut<crate::sim::SimState>>, Option<Res<crate::save::SoloBase>>),
) {
    let p = &mut *p;
    let mut script = script;
    let now = std::time::Instant::now();
    if p.role != Role::Guest {
        p.unshared_told.clear();
    }
    // The host's catch-up for this player ([`Returns`]): taken as if heard now, in order.
    let mut caught_up = 0;
    let (role, me) = (p.role, p.my_id);
    // Without story co-op (§19) its messages are not taken.
    if p.story_off {
        let before = p.inbox.len();
        p.inbox.retain(|(_, w)| !w.story());
        if p.inbox.len() < before {
            info!("co-op: {} story co-op messages heard and left: story co-op is off here", before - p.inbox.len());
        }
    }
    let inbox: Vec<(u8, Shared)> = std::mem::take(&mut p.inbox)
        .into_iter()
        .filter_map(|(id, w)| match w {
            Shared::For { to, what } if id == 0 && role == Role::Guest && me == Some(to) => {
                caught_up += 1;
                Some((0, *what))
            }
            Shared::For { .. } => None,
            w => Some((id, w)),
        })
        .collect();
    // Stage offers held until this game is kept as the guest's own: first, in order.
    let kept = solo.is_some();
    let mut inbox = inbox;
    if role != Role::Guest {
        p.held.clear();
        p.held_since = None;
    } else if kept && !p.held.is_empty() {
        info!("co-op: {} held stage offers taken now this game is kept as its own", p.held.len());
        let mut all: Vec<(u8, Shared)> = std::mem::take(&mut p.held).into_iter().map(|w| (0, w)).collect();
        all.append(&mut inbox);
        inbox = all;
        p.held_since = None;
    }
    if caught_up > 0 {
        let host = mates.as_deref().and_then(|m| m.get(0)).map_or("The host", |m| m.name.as_str());
        say(&mut corner, format!("Back with {host}: caught up on what you missed"));
        info!("co-op: {caught_up} catch-up messages from the host");
    }
    for (id, what) in inbox {
        match what {
            Shared::Reward { quest, xp, caps } if p.role == Role::Guest && id == 0 => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
                    warn!("co-op: a quest reward came before the scripts run: {xp} XP, {caps} caps lost");
                    continue;
                };
                let name = rt.game.data.name(FormId(quest));
                let host = mates.as_deref().and_then(|m| m.get(0)).map_or("The host", |m| m.name.as_str()).to_string();
                // Completed in this player's own game: its reward was this player's then
                // (`fnv_game::coop_rewards::REPEAT_DONE_REWARDS`).
                if rt.game.coop_reward_done_here(FormId(quest)) {
                    info!("co-op: the host completed {name} ({xp} XP, {caps} caps): this player completed it in its own game");
                    continue;
                }
                // Into the played world (`crate::script::with_world`): outside it the
                // runtime holds a stand-in, whose caps no menu shows (a guest's +50 caps
                // never reached its Pip-Boy, 2026-11-14).
                let taken = match sim.as_deref_mut() {
                    Some(sim) => crate::script::with_world(rt, sim, |rt| rt.game.take_coop_reward(xp as f64, caps as i32)),
                    None => Err("no simulation world".to_string()),
                };
                match taken {
                    // Script XP no completion claimed (`fnv_game::coop_rewards::SCRIPT_XP`).
                    Ok(gained) if FormId(quest) == fnv_game::coop_rewards::SCRIPT_XP => say(&mut corner, format!("+{gained} XP, earned with {host}")),
                    // The host by its character's name (`coop_social::SocialMates`).
                    // The quest's COMPLETED line came with its own message ([`Shared::QuestEnded`]).
                    // By the quest's shown name (its FULL), never its editor ID ("VMS19" on
                    // screen, found in the 2026-11-21 night run); a quest with none: "a quest".
                    Ok(gained) => {
                        let shown = rt.game.data.quests.get(&FormId(quest)).and_then(|d| d.name.clone()).filter(|n| !n.trim().is_empty());
                        say(&mut corner, reward_line(&host, shown.as_deref(), gained, caps))
                    }
                    Err(e) => warn!("co-op: the reward for {name} could not be given: {e}"),
                }
            }
            Shared::Gift { batch, item, count, quest, stage } if p.role == Role::Guest && id == 0 => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
                    warn!("co-op: a hand-out came before the scripts run: {count} of {} lost", FormId(item));
                    continue;
                };
                let name = item_label(&rt.game.data.full_names, FormId(item), || rt.game.data.name(FormId(item)));
                // Caravan cards (Ringo's deck: 54 of them) join the player's cards; one
                // corner line for the first, not one per card.
                let card = rt.game.data.caravan_cards.contains_key(&FormId(item));
                let first_card = card && rt.game.player.caravan.cards.is_empty();
                let gift = fnv_game::coop_rewards::Gift { batch, item: FormId(item), count: count as i32, quest: (quest != 0).then_some(FormId(quest)), stage: (stage != u32::MAX).then_some(stage as i32) };
                let done_here = rt.game.coop_gift_done_here(&gift);
                // Into the played world, as the reward above. Split screen's player 2
                // gets every item (owner, 2026-11-20: "player 2 gets all items, caps and
                // XP from quests"; plan split-screen.md §8); an online guest keeps its own.
                let every = player_two.is_some();
                let taken = match sim.as_deref_mut() {
                    Some(sim) => crate::script::with_world(rt, sim, |rt| rt.game.take_coop_gift_as(&gift, &mut p.gift_batch, every)),
                    None => Err("no simulation world".to_string()),
                };
                match taken {
                    Ok(0) if done_here => info!("co-op: the host's hand-out {name} ({count}): this player did {} in its own game", rt.game.data.name(FormId(quest))),
                    Ok(0) => info!("co-op: the host's hand-out {name} ({count}): this player has its own"),
                    Ok(_) if card && !first_card => {}
                    Ok(_) if card => say(&mut corner, format!("{} handed out Caravan cards", mates.as_deref().and_then(|m| m.get(0)).map_or("The host's quest", |m| m.name.as_str()))),
                    Ok(n) => {
                        debug!("co-op: the host's hand-out {name}: {n} taken (batch {batch})");
                        p.hand_outs.add(now, item, name, n);
                    }
                    Err(e) => warn!("co-op: the hand-out {name} could not be given: {e}"),
                }
            }
            // The host's quest completed or failed: listed as done, and its line, in the
            // order the host's quests ended (item 205; sweep-duo-b2: the host showed 10
            // failed quests, the guest none; duo b4: VMS39, completed and failed a second
            // apart, showed neither). Item 180: Come Fly With Me, not the host's active
            // quest, showed no COMPLETED line on the guest before such lines were sent.
            Shared::QuestEnded { quest, failed } if p.role == Role::Guest && id == 0 => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else {
                    warn!("co-op: the host's quest {} ended before the scripts run", FormId(quest));
                    continue;
                };
                let name = rt.game.data.name(FormId(quest));
                let how = if failed { "failed" } else { "completed" };
                if !rt.game.coop_host_quest_ended(FormId(quest), failed) {
                    info!("co-op: the host {how} {name}: told already");
                    continue;
                }
                let quest_name = rt.game.data.quests.get(&FormId(quest)).and_then(|q| q.name.clone()).filter(|n| !n.trim().is_empty());
                match (quest_lines.as_deref_mut(), quest_name) {
                    (Some(lines), Some(qn)) => {
                        let n = if failed { crate::script_events::QuestNotice::Failed(qn) } else { crate::script_events::QuestNotice::Completed(qn) };
                        if !lines.holds(&n) {
                            info!("co-op: the host's quest: {}", crate::quest_messages::describe(&n));
                            lines.push(n);
                        }
                    }
                    // A quest the Pip-Boy does not list (no name) shows no line in the
                    // host's game either (docs/spec-notes/quest-messages.md §5).
                    _ => info!("co-op: the host {how} {name}: no quest line"),
                }
            }
            Shared::Save { kind, .. } if p.role != Role::Solo => {
                info!("co-op: player {} saved ({kind:?}): this game saves too", id + 1);
                p.saves.heard_save(kind);
            }
            Shared::Reload { .. } if p.role == Role::Guest && id == 0 => match p.saves.last.clone() {
                Some(path) => {
                    say(&mut corner, "Everyone is down: back to the last shared save".into());
                    // The save is this game's own spot: the new run goes beside the host
                    // (nvforever `coop::rejoin`; item 152).
                    std::env::set_var(REJOIN_ENV, "1");
                    std::env::set_var(SYNC_ENV, "1");
                    load.write(LoadRequest { path });
                }
                None => say(&mut corner, "Everyone is down, and this game has no shared save to go back to".into()),
            },
            // Joint progression (`fnv_game::coop_joint`; plan §3).
            Shared::JointChoice { character, on } if p.role == Role::Host && id != 0 => {
                info!("co-op: player {} shares quest progress: {} (character {character:016x})", id + 1, if on { "yes" } else { "no" });
                p.joint_peers.retain(|other, (c, _)| *other == id || *c != character);
                p.joint_peers.insert(id, (character, on));
            }
            Shared::StageResult { quest, stage, taken } if p.role == Role::Host => {
                info!("co-op: player {} {} {} stage {stage}", id + 1, if taken { "claimed" } else { "turned down" }, FormId(quest));
            }
            Shared::Stage { quest, stage, line, line_end, prior, to } if p.role == Role::Guest && id == 0 => {
                if !p.my_id.is_some_and(|m| m < 8 && to & (1 << m) != 0) || p.joint_on != Some(true) {
                    continue;
                }
                // Not kept as its own yet (just joined): held, in order, until it is.
                if !kept || script.as_deref().is_none_or(|s| s.rt.is_none()) {
                    let since = *p.held_since.get_or_insert(now);
                    if now.saturating_duration_since(since) < HOLD_FOR {
                        p.held.push(Shared::Stage { quest, stage, line, line_end, prior, to });
                    } else {
                        warn!("co-op: the host set {} stage {stage}: this game was not kept as its own in {} s, so nothing is claimed", FormId(quest), HOLD_FOR.as_secs());
                    }
                    continue;
                }
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                // The guest's own game as it was at join (`save::SoloBase`): its quests decide.
                let Some(own) = solo.as_deref().and_then(|s| s.0.as_deref()).map(|s| &s.game.quests) else {
                    warn!("co-op: the host set {} stage {stage}: this game's own save is not kept, so nothing is claimed", FormId(quest));
                    continue;
                };
                let q = FormId(quest);
                let offer = fnv_game::coop_joint::StageOffer { quest: q, stage, prior, line: (line != 0).then_some((FormId(line), line_end)), to: Vec::new() };
                let name = rt.game.data.quests.get(&q).and_then(|d| d.name.clone()).filter(|n| !n.trim().is_empty());
                let taken = rt.game.take_joint_offer(own, &offer);
                match &taken {
                    Ok(()) => {
                        info!("co-op: claimed {} stage {stage} for this character's own game", rt.game.data.name(q));
                        let first = rt.game.player.claims.stages.get(&q).is_some_and(|s| s.len() == 1);
                        if let (true, Some(n)) = (first, name) {
                            say(&mut corner, format!("Shared quest progress: {n}"));
                        }
                    }
                    Err(why) => {
                        info!("co-op: the host set {} stage {stage}: not claimed ({why})", rt.game.data.name(q));
                        // The host went on without this player (owner, 2026-11-20): told
                        // once per quest; rewards still come, the quest is not shared.
                        if let (fnv_game::coop_joint::TurnedDown::Missed(_), Some(n)) = (why, name) {
                            if p.unshared_told.insert(quest) {
                                let host = mates.as_deref().and_then(|m| m.get(0)).map_or("The host", |m| m.name.as_str());
                                say(&mut corner, format!("{host} went on without you: {n} is no longer shared. You still get XP and caps"));
                            }
                        }
                    }
                }
                p.outbox.push(Shared::StageResult { quest, stage, taken: taken.is_ok() });
            }
            // An online server runs its players' talks (`fnv_game::remote_talk`).
            Shared::TalkStart { .. } | Shared::TalkChoose { .. } | Shared::TalkLeave if p.role == Role::Host => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let Some(&actor) = p.peer_actors.get(&id) else { continue };
                use fnv_game::remote_talk::TalkOut;
                let what = match what {
                    Shared::TalkStart { npc } => TalkOut::Start(FormId(npc)),
                    Shared::TalkChoose { index } => TalkOut::Choose(index as usize),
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
                    Ok(got) => {
                        info!("online: the server's script: {c:?}");
                        if got > 0.0 {
                            say(&mut corner, format!("+{got} XP"));
                        }
                    }
                    Err(e) => warn!("online: the server's script's change {c:?}: {e}"),
                }
            }
            Shared::TalkView { to, view } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let conv = if view.is_empty() {
                    None
                } else {
                    match serde_json::from_slice::<fnv_game::dialogue::Conversation>(&view) {
                        Ok(c) => Some(c),
                        Err(e) => {
                            warn!("remote talk: the server's view could not be read: {e}");
                            continue;
                        }
                    }
                };
                // A view after this player left: nothing to show.
                if conv.is_some() || rt.game.remote_talk {
                    rt.game.apply_remote_talk(conv);
                }
            }
            Shared::OnlineReward { to, quest, xp, caps, item, count } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let r = fnv_game::online_fns::OnlineReward { player: FormId::PLAYER_REF, quest: FormId(quest), xp: f64::from(xp), caps: caps as i32, item: (item != 0 && count > 0).then_some((FormId(item), count as i32)) };
                match rt.game.take_online_reward(&r) {
                    Ok(got) => {
                        info!("online: the server's reward for {}: +{got} XP, {caps} caps{}", FormId(quest), if item != 0 { format!(", {count} x {}", FormId(item)) } else { String::new() });
                        if got > 0.0 {
                            say(&mut corner, format!("+{got} XP"));
                        }
                    }
                    Err(e) => warn!("online: the server's reward for {}: {e}", FormId(quest)),
                }
            }
            Shared::KillCredit { to, target, target_base, npc, xp, karma, killer, infamy } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let c = fnv_game::coop_kills::KillCredit {
                    player: FormId::PLAYER_REF,
                    target: FormId(target),
                    target_base: (target_base != 0).then_some(FormId(target_base)),
                    npc,
                    xp: f64::from(xp),
                    karma: f64::from(karma),
                    killer,
                    infamy: infamy.iter().map(|(r, d)| (FormId(*r), f64::from(*d))).collect(),
                };
                let got = rt.game.take_coop_kill_credit(&c);
                info!("co-op: kill credit for {}: +{got} XP, karma {karma:+}{}", FormId(target), if killer { " (the kill)" } else { "" });
                if got > 0.0 {
                    say(&mut corner, format!("+{got} XP"));
                }
            }
            Shared::HitCredit { to, target, weapon, part, dealt, critical, crippled } if p.role == Role::Guest && id == 0 && p.my_id == Some(to) => {
                let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { continue };
                let h = fnv_game::coop_kills::HitCredit {
                    player: FormId::PLAYER_REF,
                    target: FormId(target),
                    weapon: (weapon != 0).then_some(FormId(weapon)),
                    part: (part != u32::MAX).then_some(part),
                    dealt: f64::from(dealt),
                    critical,
                    crippled,
                };
                rt.game.take_coop_hit_credit(&h);
            }
            other => debug!("co-op: dropped {other:?} from player {}", id + 1),
        }
    }
    let host = mates.as_deref().and_then(|m| m.get(0)).map_or("The host's quest", |m| m.name.as_str());
    for line in p.hand_outs.due(host, now) {
        say(&mut corner, line);
    }
}

/// The host: rewards of the quests it completed, for the guests.
fn rewards(mut p: ResMut<CoopProgress>, script: Option<ResMut<ScriptState>>, mut corner: Option<ResMut<crate::corner_messages::CornerMessages>>) {
    let Some(mut st) = script else { return };
    let Some(rt) = st.rt.as_mut() else { return };
    let host = p.role == Role::Host;
    // An online server shares no rewards: each player's own come by
    // `fnv_game::online_fns` (PlayerChange, RewardParticipants).
    let share = host && !p.story_off && !rt.game.online_server;
    if rt.game.coop_rewards.on != share {
        rt.game.coop_rewards = fnv_game::coop_rewards::RewardLedger::default();
        rt.game.coop_rewards.on = share;
    }
    // Joint progression (`fnv_game::coop_joint`): a guest tells the host its choice and
    // character once; the host keeps the game's guest list current and sends its offers.
    if p.role != Role::Guest {
        p.joint_sent = false;
    }
    if p.role != Role::Host {
        p.joint_peers.clear();
        p.returns = Returns::default();
    }
    rt.game.coop_joint_on = !p.story_off && p.role == Role::Guest && p.joint_on == Some(true);
    if !p.story_off && p.role == Role::Guest && !p.joint_sent && p.my_id.is_some() {
        if let Some(on) = p.joint_on {
            let character = rt.game.ensure_character_id();
            p.outbox.push(Shared::JointChoice { character, on });
            p.joint_sent = true;
        }
    }
    // A client of an online server: its talk requests (`fnv_game::remote_talk`).
    for t in rt.game.take_remote_talk() {
        use fnv_game::remote_talk::TalkOut;
        p.outbox.push(match t {
            TalkOut::Start(npc) => Shared::TalkStart { npc: npc.0 },
            TalkOut::Choose(i) => Shared::TalkChoose { index: i.min(255) as u8 },
            TalkOut::Leave => Shared::TalkLeave,
        });
    }
    if !host {
        rt.game.coop_joint_away = false;
        return;
    }
    // Players that dropped and came back ([`Returns`]): story co-op's (§19).
    let now = std::time::Instant::now();
    if !p.story_off {
        let p = &mut *p;
        let (gone, back) = p.returns.track(&p.joint_peers, &p.connected, &p.peer_names, now);
        for n in gone {
            say(&mut corner, format!("{n} dropped: what they miss reaches them when they are back"));
        }
        for b in back {
            info!("co-op: {} is back: {} catch-up messages", b.name, b.items.len());
            if !b.items.is_empty() {
                say(&mut corner, format!("{} is back: caught up on what they missed", b.name));
            }
            p.outbox.extend(b.items);
        }
        // Players that left: their entries go (their character waits in `returns`).
        let present = p.present.clone();
        p.joint_peers.retain(|id, _| present.contains(id));
    }
    rt.game.coop_joint_away = p.returns.away_sharing();
    let before = p.outbox.len();
    rt.game.coop_joint_guests = p
        .joint_peers
        .iter()
        .filter(|(id, _)| p.connected.contains(id))
        .filter_map(|(id, &(character, on))| p.peer_actors.get(id).map(|a| (*a, fnv_game::coop_joint::JointGuest { character, on })))
        .collect();
    // Joint progression's offers: none without story co-op (`coop_joint_stage` makes none).
    for o in rt.game.take_joint_offers() {
        let to = o.to.iter().filter_map(|a| p.peer_actors.iter().find(|(_, x)| *x == a).map(|(id, _)| *id)).filter(|id| *id < 8).fold(0u8, |m, id| m | (1 << id));
        info!("co-op: {} stage {}: offered to the players sharing quest progress", rt.game.data.name(o.quest), o.stage);
        let (line, line_end) = o.line.map_or((0, false), |(i, e)| (i.0, e));
        p.outbox.push(Shared::Stage { quest: o.quest.0, stage: o.stage, line, line_end, prior: o.prior, to });
    }
    // Kill and hit credit for the guests (`fnv_game::coop_kills`, plan §4.2).
    let id_of = |a: FormId| p.peer_actors.iter().find(|(_, x)| **x == a).map(|(id, _)| *id);
    let mut credits = Vec::new();
    for c in rt.game.take_coop_kill_credits() {
        let Some(to) = id_of(c.player) else { continue };
        credits.push(Shared::KillCredit { to, target: c.target.0, target_base: c.target_base.map_or(0, |b| b.0), npc: c.npc, xp: c.xp.max(0.0).round() as u32, karma: c.karma.round() as i32, killer: c.killer, infamy: c.infamy.iter().map(|(r, d)| (r.0, d.round() as i32)).collect() });
    }
    for h in rt.game.take_coop_hit_credits() {
        let Some(to) = id_of(h.player) else { continue };
        credits.push(Shared::HitCredit { to, target: h.target.0, weapon: h.weapon.map_or(0, |w| w.0), part: h.part.unwrap_or(u32::MAX), dealt: h.dealt.max(0.0).round() as u32, critical: h.critical, crippled: h.crippled });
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
                    if let Some(l) = c.line.as_mut() {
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
    for g in std::mem::take(&mut rt.game.coop_rewards.gifts) {
        let of = match (g.quest, g.stage) {
            (Some(q), Some(s)) => format!(" by {} stage {s}", rt.game.data.name(q)),
            (Some(q), None) => format!(" by {}", rt.game.data.name(q)),
            _ => String::new(),
        };
        info!("co-op: a script handed the player {} ({}){of}: to the guests too", rt.game.data.name(g.item), g.count);
        p.outbox.push(Shared::Gift { batch: g.batch, item: g.item.0, count: g.count.max(0) as u32, quest: g.quest.map_or(0, |q| q.0), stage: g.stage.map_or(u32::MAX, |s| s as u32) });
    }
    for (q, failed) in std::mem::take(&mut rt.game.coop_rewards.ended) {
        info!("co-op: {} {}: to the guests", rt.game.data.name(q), if failed { "failed" } else { "completed" });
        p.outbox.push(Shared::QuestEnded { quest: q.0, failed });
    }
    for r in rt.game.coop_rewards.due(rt.game.frame) {
        if r.quest == fnv_game::coop_rewards::SCRIPT_XP {
            info!("co-op: {} XP from the host's scripts, no quest completed: to the guests", r.xp);
        } else {
            info!("co-op: {} completed: {} XP and {} caps to the guests", rt.game.data.name(r.quest), r.xp, r.caps);
        }
        p.outbox.push(Shared::Reward { quest: r.quest.0, xp: r.xp.max(0.0) as u32, caps: r.caps.max(0) as u32 });
    }
    // Kept for the players away, and the host warned while one dropped just now.
    if !p.story_off && p.returns.away() > 0 {
        let sent: Vec<Shared> = p.outbox[before..].to_vec();
        let name = |q: u32| rt.game.data.quests.get(&FormId(q)).and_then(|d| d.name.clone()).filter(|n| !n.trim().is_empty());
        for w in &sent {
            for line in p.returns.record(w, name, now) {
                say(&mut corner, line);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::SaveConfig;

    fn path(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn one_line_per_item_handed_out_with_its_count() {
        let mut handed = vec![(0x15, "Stimpak".to_string(), 4), (0x0A, "Bobby Pin".to_string(), 6), (0xE3778, "9mm Pistol".to_string(), 1)];
        // Doc Mitchell's 9mm rounds: one AddItem of 1 each, 25 times.
        handed.extend(std::iter::repeat_n((0x4241, "9mm Round".to_string(), 1), 25));
        assert_eq!(
            gift_lines("Host", &handed),
            ["Host handed out Stimpak (4)", "Host handed out Bobby Pin (6)", "Host handed out 9mm Pistol", "Host handed out 9mm Round (25)"]
        );
        // An item that comes again later in the same inbox joins its first line.
        let again = [(1, "A".to_string(), 1), (2, "B".to_string(), 2), (1, "A".to_string(), 2)];
        assert_eq!(gift_lines("Host", &again), ["Host handed out A (3)", "Host handed out B (2)"]);
        assert!(gift_lines("Host", &[]).is_empty());
    }

    #[test]
    fn a_stack_over_two_frames_is_one_line() {
        let t0 = std::time::Instant::now();
        let ms = |n: u64| t0 + std::time::Duration::from_millis(n);
        let mut h = HandOuts::default();
        h.add(t0, 0xE3778, "9mm Pistol".into(), 1);
        for _ in 0..7 {
            h.add(t0, 0x4241, "9mm Round".into(), 1);
        }
        // The next frame: still waiting for more.
        assert!(h.due("Host", ms(5)).is_empty());
        for _ in 0..15 {
            h.add(ms(5), 0x4241, "9mm Round".into(), 1);
        }
        assert!(h.due("Host", ms(400)).is_empty(), "under HOLD since the last piece");
        assert_eq!(h.due("Host", ms(505)), ["Host handed out 9mm Pistol", "Host handed out 9mm Round (22)"]);
        assert!(h.due("Host", ms(2000)).is_empty(), "told once");
    }

    #[test]
    fn hand_outs_show_the_items_name_not_its_editor_id() {
        let mut full = std::collections::HashMap::new();
        full.insert(FormId(0x000E3778), "9mm Pistol".to_string());
        full.insert(FormId(0x0000000F), String::new());
        assert_eq!(item_label(&full, FormId(0x000E3778), || "WeapNV9mmPistol".into()), "9mm Pistol");
        // No name to show: the Editor ID, as before.
        assert_eq!(item_label(&full, FormId(0x00001234), || "SomeItem".into()), "SomeItem");
        assert_eq!(item_label(&full, FormId(0x0000000F), || "Caps001".into()), "Caps001");
    }

    #[test]
    fn own_saves_are_told_followed_ones_are_not() {
        let mut s = SharedSaves::default();
        assert_eq!(s.saved(&path("a.nvs"), false, 0.0), Announce::Tell);
        assert_eq!(s.last, Some(path("a.nvs")));
        // Another player saved: this game follows, and does not tell again.
        s.heard_save(SaveKind::Quick);
        s.heard_save(SaveKind::Quick);
        assert_eq!(s.waiting, [SaveKind::Quick], "one save however often heard");
        s.following(path("quick.nvs"));
        assert_eq!(s.saved(&path("quick.nvs"), false, 100.0), Announce::Followed);
        assert_eq!(s.last, Some(path("quick.nvs")));
        // The same slot written again by this player's own hand: told.
        assert_eq!(s.saved(&path("quick.nvs"), false, 101.0), Announce::Tell);
    }

    #[test]
    fn autosaves_right_after_a_shared_save_are_quiet() {
        let mut s = SharedSaves::default();
        // The first autosave of a session is told.
        assert_eq!(s.saved(&path("auto.nvs"), true, 0.0), Announce::Tell);
        // The trip's autosave in each game: not another round.
        assert_eq!(s.saved(&path("auto.nvs"), true, 5.0), Announce::Quiet);
        // A manual save is always told.
        assert_eq!(s.saved(&path("Save 3.nvs"), false, 6.0), Announce::Tell);
        assert_eq!(s.last, Some(path("Save 3.nvs")));
        assert_eq!(s.saved(&path("auto.nvs"), true, 6.0 + AUTO_QUIET), Announce::Tell);
    }

    #[test]
    fn a_guest_down_alone_loads_its_last_save_once() {
        let mut s = SharedSaves { last: Some(path("q.nvs")), ..Default::default() };
        assert_eq!(s.alone(true, 0.0), DownStep::Wait);
        assert_eq!(s.alone(true, ALONE_HOLD - 0.1), DownStep::Wait);
        assert_eq!(s.alone(true, ALONE_HOLD), DownStep::Load(path("q.nvs")));
        assert_eq!(s.alone(true, ALONE_HOLD + 1.0), DownStep::Wait, "once");
        // Revived (or someone came near): the watch starts over.
        assert_eq!(s.alone(false, 20.0), DownStep::Wait);
        assert_eq!(s.alone(true, 21.0), DownStep::Wait);
        let mut n = SharedSaves::default();
        n.alone(true, 0.0);
        assert_eq!(n.alone(true, ALONE_HOLD), DownStep::NoSave);
    }

    #[test]
    fn everyone_down_needs_every_player() {
        assert!(everyone_down(true, [(true, false), (false, true)]), "a lost player cannot revive");
        assert!(!everyone_down(true, [(true, false), (false, false)]));
        assert!(!everyone_down(false, [(true, false)]));
        assert!(!everyone_down(true, []), "alone: not a co-op wipe");
    }

    #[test]
    fn all_down_tells_then_loads_once() {
        let mut s = SharedSaves::default();
        s.saved(&path("shared.nvs"), false, 0.0);
        assert_eq!(s.down(true, 10.0), DownStep::Wait);
        assert_eq!(s.down(true, 10.0 + DOWN_HOLD - 0.1), DownStep::Wait);
        // A revive in time: the watch starts again.
        assert_eq!(s.down(false, 12.0), DownStep::Wait);
        assert_eq!(s.down(true, 20.0), DownStep::Wait);
        assert_eq!(s.down(true, 20.0 + DOWN_HOLD), DownStep::TellReload);
        assert_eq!(s.down(true, 20.0 + DOWN_HOLD + 0.1), DownStep::Wait, "the message goes out first");
        assert_eq!(s.down(true, 20.0 + DOWN_HOLD + RELOAD_DELAY), DownStep::Load(path("shared.nvs")));
        assert_eq!(s.down(true, 30.0), DownStep::Wait, "once");
    }

    #[test]
    fn all_down_without_a_shared_save_says_so_once() {
        let mut s = SharedSaves::default();
        s.down(true, 0.0);
        assert_eq!(s.down(true, DOWN_HOLD), DownStep::NoSave);
        assert_eq!(s.down(true, DOWN_HOLD + 1.0), DownStep::Wait);
    }

    #[test]
    fn a_followed_manual_save_gets_a_new_name() {
        let cfg = SaveConfig { dir: None, autosave_travel: true, autosave_fast_travel: true, autosave_wait: true, autosave_sleep: true, autosave_scripts: true };
        assert_eq!(follow_request(SaveKind::Quick, &cfg).name, fnv_save::QUICK_NAME);
        assert_eq!(follow_request(SaveKind::Auto, &cfg).kind, SaveKind::Auto);
        assert_eq!(follow_request(SaveKind::Manual, &cfg).kind, SaveKind::Manual);
    }

    /// A player that drops gets, when back, what the host sent meanwhile, for it alone
    /// (owner, 2026-11-20); the host is warned once per quest in the first minute only.
    #[test]
    fn a_returning_player_gets_what_it_missed_and_the_host_is_warned_in_the_first_minute() {
        use std::collections::{BTreeMap, BTreeSet};
        use std::time::Duration;
        let t0 = std::time::Instant::now();
        let mut r = Returns::default();
        let joint: BTreeMap<u8, (u64, bool)> = [(1, (0xAAAA, true)), (2, (0xBBBB, true))].into();
        let names: BTreeMap<u8, String> = [(1, "Laptop".to_string()), (2, "Guest".to_string())].into();
        let both: BTreeSet<u8> = [1, 2].into();
        assert_eq!(r.track(&joint, &both, &names, t0), (vec![], vec![]));
        // Player 1 drops.
        let only2: BTreeSet<u8> = [2].into();
        let (gone, back) = r.track(&joint, &only2, &names, t0);
        assert_eq!((gone, back), (vec!["Laptop".to_string()], vec![]));
        assert!(r.away_sharing(), "its stages are still offered while it is away");
        assert_eq!(r.track(&joint, &only2, &names, t0).0, Vec::<String>::new(), "told once");
        let stage = |s: i32, prior: Vec<i32>| Shared::Stage { quest: 0x21A, stage: s, line: 0, line_end: false, prior, to: 0b100 };
        let name = |q: u32| (q == 0x21A).then(|| "Bye Bye Love".to_string());
        let w = r.record(&stage(40, vec![5, 10, 20, 30]), name, t0 + Duration::from_secs(10));
        assert_eq!(w, vec!["Laptop dropped 10 s ago: they get Bye Bye Love when they are back".to_string()]);
        assert!(r.record(&stage(50, vec![5, 10, 20, 30, 40]), name, t0 + Duration::from_secs(12)).is_empty(), "once per quest");
        assert!(r.record(&Shared::Reward { quest: 0x19, xp: 100, caps: 0 }, name, t0 + Duration::from_secs(70)).is_empty(), "past the minute: no warning");
        assert!(r.record(&Shared::Save { stamp: 1, kind: SaveKind::Auto }, name, t0).is_empty());
        // Back with a new id (a new join, same character): all three, in order, for it alone.
        let joint2: BTreeMap<u8, (u64, bool)> = [(3, (0xAAAA, true)), (2, (0xBBBB, true))].into();
        let names2: BTreeMap<u8, String> = [(3, "Laptop".to_string()), (2, "Guest".to_string())].into();
        let now: BTreeSet<u8> = [2, 3].into();
        let (gone, back) = r.track(&joint2, &now, &names2, t0 + Duration::from_secs(80));
        assert!(gone.is_empty());
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].id, 3);
        let to3 = |w: Shared| Shared::For { to: 3, what: Box::new(w) };
        let st = |s: i32, prior: Vec<i32>| Shared::Stage { quest: 0x21A, stage: s, line: 0, line_end: false, prior, to: 0b1000 };
        assert_eq!(back[0].items, vec![to3(st(40, vec![5, 10, 20, 30])), to3(st(50, vec![5, 10, 20, 30, 40])), to3(Shared::Reward { quest: 0x19, xp: 100, caps: 0 })]);
        assert_eq!(r.away(), 0);
        // Back without sharing quest progress: rewards only.
        let (_, _) = r.track(&joint2, &[2].into(), &names2, t0);
        r.record(&stage(60, vec![]), name, t0);
        r.record(&Shared::QuestEnded { quest: 0x21A, failed: false }, name, t0);
        let off: BTreeMap<u8, (u64, bool)> = [(3, (0xAAAA, false))].into();
        let (_, back) = r.track(&off, &[3].into(), &names2, t0);
        assert_eq!(back[0].items, vec![to3(Shared::QuestEnded { quest: 0x21A, failed: false })]);
    }

    /// A reward's corner line names the quest as the player sees it, never by editor ID.
    #[test]
    fn a_reward_line_names_the_quest_by_its_shown_name() {
        assert_eq!(reward_line("Host", Some("G.I. Blues"), 1200, 0), "Host completed G.I. Blues: +1200 XP");
        assert_eq!(reward_line("Host", Some("Bye Bye Love"), 200, 50), "Host completed Bye Bye Love: +200 XP, +50 caps");
        assert_eq!(reward_line("Host", None, 100, 0), "Host completed a quest: +100 XP");
    }

    /// Split screen's player 2 always shares quest progress and is never asked.
    #[test]
    fn split_screens_player_two_shares_without_being_asked() {
        let mut app = App::new();
        app.insert_resource(CoopProgress { role: Role::Guest, my_id: Some(1), ..default() })
            .init_resource::<crate::coop_social::Social>()
            .insert_resource(crate::coop_downed::SyncingScreen(false))
            .insert_resource(crate::split_screen::PlayerTwo)
            .add_systems(Update, joint_question);
        app.update();
        app.update();
        assert_eq!(app.world().resource::<CoopProgress>().joint_on, Some(true));
        assert!(!app.world().resource::<crate::coop_social::Social>().joint_ask, "never asked");
    }

    /// The join question waits for the syncing screen, takes the answer, and is asked
    /// again after the guest has left (plan §3.7).
    #[test]
    fn a_guest_is_asked_once_synced_and_again_after_leaving() {
        if std::env::var(JOINT_ENV).is_ok() {
            return;
        }
        let mut app = App::new();
        app.insert_resource(CoopProgress { role: Role::Guest, my_id: Some(1), ..default() })
            .init_resource::<crate::coop_social::Social>()
            .insert_resource(crate::coop_downed::SyncingScreen(true))
            .add_systems(Update, joint_question);
        app.update();
        assert!(!app.world().resource::<crate::coop_social::Social>().joint_ask, "not while syncing");
        app.world_mut().resource_mut::<crate::coop_downed::SyncingScreen>().0 = false;
        app.update();
        assert!(app.world().resource::<crate::coop_social::Social>().joint_ask);
        {
            let mut s = app.world_mut().resource_mut::<crate::coop_social::Social>();
            s.joint_ask = false;
            s.joint_answer = Some(false);
        }
        app.update();
        assert_eq!(app.world().resource::<CoopProgress>().joint_on, Some(false));
        app.update();
        assert!(!app.world().resource::<crate::coop_social::Social>().joint_ask, "answered: not asked again");
        app.world_mut().resource_mut::<CoopProgress>().role = Role::Solo;
        app.update();
        assert_eq!(app.world().resource::<CoopProgress>().joint_on, None);
        app.world_mut().resource_mut::<CoopProgress>().role = Role::Guest;
        app.update();
        assert!(app.world().resource::<crate::coop_social::Social>().joint_ask, "a new join asks again");
    }
}
