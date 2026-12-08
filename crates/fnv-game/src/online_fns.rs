//! NVForever's own script functions for an online server's world events (private fork,
//! docs/design/online-server.md §6.1, §7, §8, phase P3). Their catalogue rows are
//! `fnv_script::table::NVFOREVER_FUNCTIONS_JSON`; scripts call them by name, as the
//! extenders' functions ([`crate::game`]'s `ext_call`), and a unit whose source names one
//! is compiled from its source (`crate::source_compile`).
//!
//! - **Who the players are** ([`Game::online_players`]): on a server, the players'
//!   stand-in actors (`Game::online_actors`), in the order they were made (join order); in
//!   solo and online, the player first, then online's other players.
//! - **Participants** of a shared quest ([`Game::online_participants`]): players a script
//!   adds, one by one, all near a reference, or all who hit an actor within the kill
//!   credit's window (`crate::online::kills`). Kept until `ClearQuestParticipants`; not
//!   saved [design: an event's round lasts minutes].
//! - **Rewards** ([`OnlineReward`]): `RewardParticipants` queues XP, caps and an item for
//!   each participant; the engine sends each its own ([`Game::take_online_rewards`]),
//!   and the player's game takes it ([`Game::take_online_reward`]). In solo the player's
//!   own reward is given at once.
//!
//! Log: `online: …` for each reward and each participant added.

use crate::Game;
use fnv_script::vm::XVal;
use fnv_sim::FormId;

/// A reward for one player, queued by `RewardParticipants`.
#[derive(Debug, Clone, PartialEq)]
pub struct OnlineReward {
    /// The player's actor in the server's world.
    pub player: FormId,
    pub quest: FormId,
    pub xp: f64,
    pub caps: i32,
    pub item: Option<(FormId, i32)>,
}

/// What a script run for an online server's subject (`crate::personal`) gave its player
/// or took: XP (before the player's perks), karma, or an item (`count` below 0 taken).
/// The engine sends it to that player alone; its game takes it
/// ([`Game::take_player_change`]) [design: until the server holds the characters, P7].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlayerChange {
    pub player: FormId,
    pub xp: f64,
    pub karma: f64,
    pub item: Option<(FormId, i32)>,
}

impl Default for PlayerChange {
    fn default() -> Self {
        PlayerChange { player: FormId(0), xp: 0.0, karma: 0.0, item: None }
    }
}

const NAMES: [&str; 11] = [
    "getrealtimeseconds",
    "isonlineserver",
    "getplayercount",
    "getnthplayer",
    "isplayer",
    "addquestparticipant",
    "addquestparticipantsnear",
    "addquestparticipantswhohit",
    "getquestparticipantcount",
    "clearquestparticipants",
    "rewardparticipants",
];

/// Whether `name` (any case) is one of these functions.
pub fn handles(name: &str) -> bool {
    NAMES.iter().any(|n| n.eq_ignore_ascii_case(name))
}

/// Whether a script's source names one of these functions: such a unit runs from its
/// source (`crate::source_compile`).
pub fn named_in(source: &str) -> bool {
    let low = source.to_ascii_lowercase();
    NAMES.iter().any(|n| low.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| w == *n))
}

fn num(args: &[XVal], i: usize) -> f64 {
    match args.get(i) {
        Some(XVal::Num(x)) => *x,
        Some(XVal::Ref(r)) => f64::from(*r),
        _ => 0.0,
    }
}

fn form(args: &[XVal], i: usize) -> Option<FormId> {
    match args.get(i) {
        Some(XVal::Ref(r)) if *r != 0 => Some(FormId(*r)),
        Some(XVal::Num(x)) if *x > 0.0 => Some(FormId(*x as u32)),
        _ => None,
    }
}

fn yes(b: bool) -> XVal {
    XVal::Num(if b { 1.0 } else { 0.0 })
}

/// Call `name` (any case) with `args`; `None` when it is not one of these functions.
pub fn call(g: &mut Game, name: &str, args: &[XVal]) -> Option<Result<XVal, String>> {
    let name = name.to_ascii_lowercase();
    if !handles(&name) {
        return None;
    }
    Some(match name.as_str() {
        "getrealtimeseconds" => Ok(XVal::Num(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64()))),
        "isonlineserver" => Ok(yes(g.online_server)),
        "getplayercount" => Ok(XVal::Num(g.online_players().len() as f64)),
        "getnthplayer" => {
            let n = num(args, 0);
            Ok(XVal::Ref(if n >= 0.0 { g.online_players().get(n as usize).map_or(0, |r| r.0) } else { 0 }))
        }
        "isplayer" => Ok(yes(form(args, 0).is_some_and(|r| g.online_players().contains(&r)))),
        "addquestparticipant" => match (form(args, 0), form(args, 1)) {
            (Some(q), Some(p)) => Ok(XVal::Num(g.add_online_participants(q, &[p]) as f64)),
            _ => Err("AddQuestParticipant: a quest and a player".into()),
        },
        "addquestparticipantsnear" => match (form(args, 0), form(args, 1)) {
            (Some(q), Some(center)) => {
                let radius = num(args, 2);
                let near: Vec<FormId> = g.online_players().into_iter().filter(|&p| crate::nvse_showoff5::distance_between(g, p, center).is_some_and(|d| d <= radius)).collect();
                Ok(XVal::Num(g.add_online_participants(q, &near) as f64))
            }
            _ => Err("AddQuestParticipantsNear: a quest and a reference".into()),
        },
        "addquestparticipantswhohit" => match (form(args, 0), form(args, 1)) {
            (Some(q), Some(actor)) => {
                let hit: Vec<FormId> = g.online_players().into_iter().filter(|&p| g.in_combat_with(p, actor)).collect();
                Ok(XVal::Num(g.add_online_participants(q, &hit) as f64))
            }
            _ => Err("AddQuestParticipantsWhoHit: a quest and an actor".into()),
        },
        "getquestparticipantcount" => Ok(XVal::Num(form(args, 0).and_then(|q| g.online_participants.get(&q)).map_or(0, |s| s.len()) as f64)),
        "clearquestparticipants" => Ok(XVal::Num(form(args, 0).and_then(|q| g.online_participants.remove(&q)).map_or(0, |s| s.len()) as f64)),
        "rewardparticipants" => match form(args, 0) {
            Some(q) => {
                let (xp, caps) = (num(args, 1).max(0.0).trunc(), num(args, 2).max(0.0) as i32);
                let item = form(args, 3).map(|i| (i, if args.len() > 4 { num(args, 4).max(1.0) as i32 } else { 1 }));
                Ok(XVal::Num(g.reward_online_participants(q, xp, caps, item) as f64))
            }
            None => Err("RewardParticipants: a quest".into()),
        },
        _ => unreachable!(),
    })
}

impl Game<'_> {
    /// The players: on a server its players' actors in join order; else the player,
    /// then online's other players (module notes; the player layer's `Game::players`).
    pub fn online_players(&self) -> Vec<FormId> {
        self.players()
    }

    /// Add `players` to `quest`'s participants; the number newly added.
    pub fn add_online_participants(&mut self, quest: FormId, players: &[FormId]) -> usize {
        let known = self.online_players();
        let set = self.online_participants.entry(quest).or_default();
        let mut added = 0;
        for &p in players.iter().filter(|p| known.contains(p)) {
            if set.insert(p) {
                added += 1;
                tracing::info!("online: {p} takes part in quest {quest}");
            }
        }
        added
    }

    /// Queue `quest`'s reward for each of its participants (the player's own, in solo or
    /// online, is given at once); the number rewarded.
    pub fn reward_online_participants(&mut self, quest: FormId, xp: f64, caps: i32, item: Option<(FormId, i32)>) -> usize {
        let players: Vec<FormId> = self.online_participants.get(&quest).map(|s| s.iter().copied().collect()).unwrap_or_default();
        for &player in &players {
            let r = OnlineReward { player, quest, xp, caps, item };
            tracing::info!("online: quest {quest} rewards {player}: {xp} XP, {caps} caps{}", item.map_or(String::new(), |(i, n)| format!(", {n} x {i}")));
            if player == FormId::PLAYER_REF {
                if let Err(e) = self.take_online_reward(&r) {
                    tracing::warn!("online: the player's reward for quest {quest}: {e}");
                }
            } else {
                self.online_rewards.push(r);
            }
        }
        players.len()
    }

    /// Queue a subject's change for its player (module notes).
    pub fn queue_player_change(&mut self, c: PlayerChange) {
        tracing::info!("online: for {}: {c:?}", c.player);
        self.player_changes.push(c);
    }

    /// The subjects' changes since the last call, for the engine to send.
    pub fn take_player_changes(&mut self) -> Vec<PlayerChange> {
        std::mem::take(&mut self.player_changes)
    }

    /// This game's player takes change `c` from its server: XP as RewardXP gives it,
    /// karma, an item added or taken as AddItem and RemoveItem do. The XP gained.
    pub fn take_player_change(&mut self, c: &PlayerChange) -> Result<f64, String> {
        let me = FormId::PLAYER_REF;
        let gained = if c.xp != 0.0 { crate::experience::award(self, crate::experience::Source::Server, c.xp) } else { 0.0 };
        if c.karma != 0.0 {
            self.change_karma(c.karma, "the server's script");
        }
        match c.item {
            Some((item, n)) if n > 0 => {
                for (i, k) in self.world.add_item(me, item, n).map_err(|e| e.to_string())? {
                    self.emit(crate::trace::EventKind::ItemAdded { to: me, item: i, count: k, silent: false });
                }
            }
            Some((item, n)) if n < 0 => {
                let taken = self.world.remove_item(me, item, -n).map_err(|e| e.to_string())?;
                if taken > 0 {
                    self.emit(crate::trace::EventKind::ItemRemoved { from: me, item, count: taken, silent: false });
                }
            }
            _ => {}
        }
        Ok(gained)
    }

    /// Whether `actor` (a client's player in the server's world) stands within
    /// [`crate::remote_talk::REACH`] of `reference` in one space: an online server's check of a
    /// client's take from, or put in, a shared container (online-server.md §18.1). `Err`
    /// says why not.
    pub fn in_reach(&self, actor: FormId, reference: FormId) -> Result<f64, String> {
        in_reach_of(&self.world, actor, reference)
    }

    /// This game's player takes `xp` (as RewardXP gives it: its perks change it) and
    /// `caps` (as AddItem adds them, the note shown). The XP gained. (Was online's
    /// `take_online_reward`, which story online's removal took with it.)
    pub fn take_reward(&mut self, xp: f64, caps: i32) -> Result<f64, String> {
        /// Bottle caps [observed: FalloutNV.esm MISC Caps001 0x0000000F].
        const CAPS: FormId = FormId(0x0000_000F);
        let gained = if xp > 0.0 { crate::experience::award(self, crate::experience::Source::Server, xp.trunc()) } else { 0.0 };
        if caps > 0 {
            let added = self.world.add_item(FormId::PLAYER_REF, CAPS, caps).map_err(|e| e.to_string())?;
            for (item, count) in added {
                self.emit(crate::trace::EventKind::ItemAdded { to: FormId::PLAYER_REF, item, count, silent: false });
            }
        }
        Ok(gained)
    }

    /// The rewards queued for other players since the last call, for the engine to send.
    pub fn take_online_rewards(&mut self) -> Vec<OnlineReward> {
        std::mem::take(&mut self.online_rewards)
    }

    /// This game's player takes reward `r`: the XP as RewardXP gives it, the caps and the
    /// item as AddItem adds them. Returns the XP gained.
    pub fn take_online_reward(&mut self, r: &OnlineReward) -> Result<f64, String> {
        let gained = self.take_reward(r.xp, r.caps)?;
        if let Some((item, count)) = r.item.filter(|(_, n)| *n > 0) {
            let added = self.world.add_item(FormId::PLAYER_REF, item, count).map_err(|e| e.to_string())?;
            for (item, count) in added {
                self.emit(crate::trace::EventKind::ItemAdded { to: FormId::PLAYER_REF, item, count, silent: false });
            }
        }
        Ok(gained)
    }
}

/// [`Game::in_reach`] in `world` itself: the same rule (within
/// [`crate::remote_talk::REACH`], one space) read straight from an online server's world,
/// with no game round it, so its checks need not lend the world to the scripts.
pub fn in_reach_of(world: &fnv_sim::World, actor: FormId, reference: FormId) -> Result<f64, String> {
    match crate::nvse_showoff5::distance_in(world, actor, reference) {
        Some(d) if d <= crate::remote_talk::REACH => Ok(d),
        Some(d) => Err(format!("{d:.0} units away, more than {}", crate::remote_talk::REACH)),
        None => {
            let at = |r: FormId| world.peek(r).map(|s| (s.cell, s.pos)).or_else(|| world.placed.get(r).map(|p| (p.cell, p.pos)));
            Err(format!("not in the player's space (player {:?}, reference {:?})", at(actor), at(reference)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_names_the_functions_as_words_only() {
        assert!(named_in("begin GameMode\n  RewardParticipants MyEvent 100 50\nend"));
        assert!(named_in("if GetRealTimeSeconds >= fNext"));
        assert!(!named_in("set RewardParticipantsDone to 1"), "part of a longer name");
        assert!(handles("GetNthPlayer") && !handles("GetPlayer"));
    }
}

