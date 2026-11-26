//! Story co-op's progression (private fork; docs/design/online-server.md §19): what is
//! only for the original game's story shared by 2-4 players, moved out of
//! `crate::coop_progress` (which keeps the mailbox, the role and the network core's
//! messages). Its systems run only while story co-op is on (`CoopProgress::story_off`
//! false): the joint question, shared saves announced and followed, everyone down or
//! alone down loading the last save; and its parts: the returning player's catch-up
//! ([`Returns`]), hand-out lines ([`HandOuts`]), shared saves ([`SharedSaves`]).

use crate::coop_progress::*;
use crate::save::{LoadRequest, SaveConfig, SaveDone, SaveRequest};
use bevy::prelude::*;
use fnv_save::SaveKind;
use fnv_sim::FormId;
use std::path::{Path, PathBuf};

/// An autosave or system save this soon (seconds) after the last shared save is not
/// announced.
pub const AUTO_QUIET: f64 = 20.0;

/// Everyone must stay down this long before the host reloads (a revive in flight).
pub const DOWN_HOLD: f64 = 3.0;

/// The host loads this long after telling the guests to.
pub const RELOAD_DELAY: f64 = 0.5;

/// A guest down with nobody near loads its last save after this long (seconds).
pub const ALONE_HOLD: f64 = 5.0;

/// How long a guest holds the host's stage offers while its own game is not kept yet.
pub const HOLD_FOR: std::time::Duration = std::time::Duration::from_secs(120);

/// The host's catch-up for players that drop and come back (owner, 2026-11-20: "when
/// someone reconnects they will get whatever they would've gotten had they been there").
///
/// - A player (its character's stable ID, [`Shared::JointChoice`]) that no connected id
///   answers for any more, lost or gone, is **away** from that moment.
/// - Everything the host sends its players while one is away (stage offers, quest
///   rewards, hand-outs, quests ended) is kept for it, at most [`Returns::KEEP_MAX`], for
///   as long as the host's game runs.
/// - When it is back (its connection heard again, or a new join with the same
///   character), it gets all of it, in order, for it alone ([`Shared::For`]): a stage
///   offer only when it shares quest progress this time. Its own game's checks decide
///   each one as they would have then, so the quest stays shared.
/// - For [`Returns::WARN_FOR`] after a player dropped, the host is told when it moves a
///   quest on or turns one in: a warning, never a block (owner: "it should warn the host,
///   not prevent").
#[derive(Debug, Default)]
pub struct Returns {
    pub(crate) away: std::collections::BTreeMap<u64, Away>,
}

#[derive(Debug)]
pub(crate) struct Away {
    pub(crate) name: String,
    /// It shared quest progress when it dropped.
    pub(crate) on: bool,
    pub(crate) since: std::time::Instant,
    pub(crate) backlog: Vec<Shared>,
    pub(crate) warned: std::collections::BTreeSet<u32>,
}

/// A player back: its id, name and what it gets.
#[derive(Debug, PartialEq)]
pub struct Back {
    pub id: u8,
    pub name: String,
    pub items: Vec<Shared>,
}

impl Returns {
    /// How long after a drop the host is warned about moving quests on.
    pub const WARN_FOR: std::time::Duration = std::time::Duration::from_secs(60);
    /// At most this much is kept for one player.
    pub const KEEP_MAX: usize = 2000;

    /// Who went away and who came back: `joint` is each player's character and choice by
    /// id, `connected` the ids heard from now. Returns the names of the newly away, and
    /// the players back with their catch-up.
    pub fn track(&mut self, joint: &std::collections::BTreeMap<u8, (u64, bool)>, connected: &std::collections::BTreeSet<u8>, names: &std::collections::BTreeMap<u8, String>, now: std::time::Instant) -> (Vec<String>, Vec<Back>) {
        let here = |ch: u64| joint.iter().find(|(id, (c, _))| *c == ch && connected.contains(id)).map(|(id, (_, on))| (*id, *on));
        let mut gone = Vec::new();
        for (id, &(ch, on)) in joint {
            if here(ch).is_none() && !self.away.contains_key(&ch) {
                let name = names.get(id).cloned().unwrap_or_else(|| format!("Player {}", id + 1));
                gone.push(name.clone());
                self.away.insert(ch, Away { name, on, since: now, backlog: Vec::new(), warned: Default::default() });
            }
        }
        let mut back = Vec::new();
        let chars: Vec<u64> = self.away.keys().copied().collect();
        for ch in chars {
            let Some((id, on)) = here(ch) else { continue };
            let Some(a) = self.away.remove(&ch) else { continue };
            let items = a
                .backlog
                .into_iter()
                .filter_map(|w| match w {
                    Shared::Stage { quest, stage, line, line_end, prior, .. } if on && id < 8 => Some(Shared::Stage { quest, stage, line, line_end, prior, to: 1 << id }),
                    Shared::Stage { .. } => None,
                    w => Some(w),
                })
                .map(|w| Shared::For { to: id, what: Box::new(w) })
                .collect();
            back.push(Back { id, name: names.get(&id).cloned().unwrap_or(a.name), items });
        }
        (gone, back)
    }

    /// Keeps `what`, just sent to the players here, for each player away; returns the
    /// host's warnings: one per quest and player while that player dropped less than
    /// [`Returns::WARN_FOR`] ago. `quest_name` names a quest the Pip-Boy lists.
    pub fn record(&mut self, what: &Shared, quest_name: impl Fn(u32) -> Option<String>, now: std::time::Instant) -> Vec<String> {
        let quest = match what {
            Shared::Stage { quest, .. } | Shared::QuestEnded { quest, .. } => Some(*quest),
            Shared::Reward { quest, .. } | Shared::Gift { quest, .. } => Some(*quest).filter(|q| *q != 0),
            _ => return Vec::new(),
        };
        let mut warn = Vec::new();
        for a in self.away.values_mut() {
            if a.backlog.len() < Self::KEEP_MAX {
                a.backlog.push(what.clone());
            }
            let Some(q) = quest else { continue };
            let since = now.saturating_duration_since(a.since);
            if since < Self::WARN_FOR && a.warned.insert(q) {
                if let Some(n) = quest_name(q) {
                    warn.push(format!("{} dropped {} s ago: they get {n} when they are back", a.name, since.as_secs().max(1)));
                }
            }
        }
        warn
    }

    /// Players away now.
    pub fn away(&self) -> usize {
        self.away.len()
    }

    /// Whether a player away shared quest progress (its stages must still be offered,
    /// `fnv_game::Game::coop_joint_away`).
    pub fn away_sharing(&self) -> bool {
        self.away.values().any(|a| a.on)
    }
}

/// A guest's hand-outs taken and not yet told: their lines ([`gift_lines`]) wait until
/// no hand-out has come for [`HandOuts::HOLD`], so a stack the host's script adds a piece
/// at a time is one line even when the pieces arrive over several frames (b21 duo: Doc
/// Mitchell's 22 single 9mm rounds came in two frames 5 ms apart, "9mm Round (7)" then
/// "9mm Round (15)") [design].
#[derive(Debug, Default)]
pub struct HandOuts {
    pub(crate) pending: Vec<(u32, String, i32)>,
    pub(crate) last: Option<std::time::Instant>,
}

impl HandOuts {
    /// How long the lines wait for more of the same hand-out.
    pub const HOLD: std::time::Duration = std::time::Duration::from_millis(500);

    pub fn add(&mut self, now: std::time::Instant, item: u32, name: String, n: i32) {
        self.pending.push((item, name, n));
        self.last = Some(now);
    }

    /// The lines to show now: all of them once [`Self::HOLD`] has passed since the last.
    pub fn due(&mut self, host: &str, now: std::time::Instant) -> Vec<String> {
        match self.last {
            Some(t) if now.duration_since(t) >= Self::HOLD => {
                self.last = None;
                gift_lines(host, &std::mem::take(&mut self.pending))
            }
            _ => Vec::new(),
        }
    }
}

/// What a game does about its own save just written ([`SharedSaves::saved`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Announce {
    /// Tell the others to save too.
    Tell,
    /// One another player asked for: already shared.
    Followed,
    /// An autosave right after a shared save: not told.
    Quiet,
}

/// What the host's all-down watch asks for ([`SharedSaves::down`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownStep {
    Wait,
    /// Tell the guests to load their last shared save.
    TellReload,
    /// Load this game's last shared save.
    Load(PathBuf),
    /// Everyone is down and there is no shared save to go back to.
    NoSave,
}

/// The shared saves' bookkeeping (module notes); pure, so it is tested alone.
#[derive(Debug, Clone, Default)]
pub struct SharedSaves {
    /// Saves another player asked for, still to be asked of the save system.
    pub waiting: Vec<SaveKind>,
    /// Saves asked for because another player saved: not announced when written.
    pub(crate) following: Vec<PathBuf>,
    /// The last shared save, and when it was written (seconds).
    pub last: Option<PathBuf>,
    pub(crate) last_at: Option<f64>,
    /// The host's all-down watch: since when everyone is down, and when the reload was told.
    pub(crate) down_since: Option<f64>,
    pub(crate) told_at: Option<f64>,
    pub(crate) loaded: bool,
    pub(crate) told_no_save: bool,
    /// A guest's watch while down alone: since when, and whether it loaded or said so.
    pub(crate) alone_since: Option<f64>,
    pub(crate) alone_done: bool,
}

impl SharedSaves {
    /// Another player saved `kind`: this game saves it too (once, however often heard
    /// before it could).
    pub fn heard_save(&mut self, kind: SaveKind) {
        if !self.waiting.contains(&kind) {
            self.waiting.push(kind);
        }
    }

    /// A followed save was asked for, to be written at `path`.
    pub fn following(&mut self, path: PathBuf) {
        self.following.push(path);
    }

    /// This game wrote the save at `path` (`auto`: an autosave or system save) at `now`.
    pub fn saved(&mut self, path: &Path, auto: bool, now: f64) -> Announce {
        let what = if let Some(i) = self.following.iter().position(|p| p == path) {
            self.following.remove(i);
            Announce::Followed
        } else if auto && self.last_at.is_some_and(|t| now - t < AUTO_QUIET) {
            Announce::Quiet
        } else {
            Announce::Tell
        };
        if what != Announce::Quiet {
            self.last = Some(path.to_path_buf());
            self.last_at = Some(now);
        }
        what
    }

    /// The host's watch, each frame: `all_down` now, at `now` (seconds).
    pub fn down(&mut self, all_down: bool, now: f64) -> DownStep {
        if !all_down {
            self.down_since = None;
            self.told_at = None;
            self.loaded = false;
            self.told_no_save = false;
            return DownStep::Wait;
        }
        let since = *self.down_since.get_or_insert(now);
        if self.loaded || now - since < DOWN_HOLD {
            return DownStep::Wait;
        }
        let Some(path) = self.last.clone() else {
            if self.told_no_save {
                return DownStep::Wait;
            }
            self.told_no_save = true;
            return DownStep::NoSave;
        };
        match self.told_at {
            None => {
                self.told_at = Some(now);
                DownStep::TellReload
            }
            Some(t) if now - t >= RELOAD_DELAY => {
                self.loaded = true;
                DownStep::Load(path)
            }
            Some(_) => DownStep::Wait,
        }
    }
}

impl SharedSaves {
    /// A guest's watch, each frame: down with nobody near (`alone`) at `now`.
    pub fn alone(&mut self, alone: bool, now: f64) -> DownStep {
        if !alone {
            self.alone_since = None;
            self.alone_done = false;
            return DownStep::Wait;
        }
        let since = *self.alone_since.get_or_insert(now);
        if self.alone_done || now - since < ALONE_HOLD {
            return DownStep::Wait;
        }
        self.alone_done = true;
        match self.last.clone() {
            Some(path) => DownStep::Load(path),
            None => DownStep::NoSave,
        }
    }
}

/// Every player is down: this one, and each other one down or lost (nobody left to
/// revive); `others` is (down, lost) per other player, and there must be one.
pub fn everyone_down(me_down: bool, others: impl IntoIterator<Item = (bool, bool)>) -> bool {
    let mut any = false;
    for (down, lost) in others {
        any = true;
        if !down && !lost {
            return false;
        }
    }
    me_down && any
}

/// The save request a followed save of `kind` makes (a manual save gets a new name).
pub(crate) fn follow_request(kind: SaveKind, cfg: &SaveConfig) -> SaveRequest {
    let name = match kind {
        SaveKind::Quick => fnv_save::QUICK_NAME.to_string(),
        SaveKind::Auto => fnv_save::AUTO_NAME.to_string(),
        SaveKind::System => fnv_save::SYSTEM_NAME.to_string(),
        SaveKind::Manual => crate::pause::new_save_name(cfg),
    };
    SaveRequest { name, kind }
}

pub(crate) fn stamp() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u32)
}

/// The corner line for a quest reward the host's completion brought: the quest by its shown
/// name, or "a quest" when it has none (an editor ID is not for the player's eyes).
pub(crate) fn reward_line(host: &str, quest: Option<&str>, xp: impl std::fmt::Display, caps: u32) -> String {
    let caps = if caps > 0 { format!(", +{caps} caps") } else { String::new() };
    match quest {
        Some(q) => format!("{host} completed {q}: +{xp} XP{caps}"),
        None => format!("{host} completed a quest: +{xp} XP{caps}"),
    }
}

/// The name a hand-out's line shows: the item's FULL, as the player sees it elsewhere;
/// its Editor ID only when it has none (b19: "Host handed out WeapNV9mmPistol").
pub(crate) fn item_label(full_names: &std::collections::HashMap<FormId, String>, item: FormId, edid: impl FnOnce() -> String) -> String {
    full_names.get(&item).filter(|n| !n.is_empty()).cloned().unwrap_or_else(edid)
}

/// The corner lines of hand-outs taken together (item, name, count given; [`HandOuts`]):
/// one per item, its counts added up, in the order the items first came. A script that adds a
/// stack a round at a time (Doc Mitchell's 9mm rounds: 25 AddItem calls of 1, b20 duo)
/// was one uncounted "9mm Round" line. The count in brackets after the name, as this
/// game's own item lines have it (`script_events`) [design: the original's wording for a
/// counted hand-out is not in the data files; observer-checks.md].
pub(crate) fn gift_lines(host: &str, handed: &[(u32, String, i32)]) -> Vec<String> {
    let mut order: Vec<(u32, &str, i32)> = Vec::new();
    for (item, name, n) in handed {
        match order.iter_mut().find(|(i, _, _)| i == item) {
            Some(o) => o.2 += n,
            None => order.push((*item, name, *n)),
        }
    }
    order.into_iter().map(|(_, name, n)| if n > 1 { format!("{host} handed out {name} ({n})") } else { format!("{host} handed out {name}") }).collect()
}

/// `NVF_COOP_JOINT=1` / `0`: the join question answered without asking (test runs).
pub const JOINT_ENV: &str = "NVF_COOP_JOINT";

/// A guest's join question for joint progression (plan §3.7): asked once the syncing
/// screen is down, answered with Y or N (`crate::coop_social`); the answer holds while
/// this run stays a guest. A host or a solo game forgets it, so the next join asks again.
/// Split screen's player 2 ([`crate::split_screen::PlayerTwo`]) is never asked: its quests
/// are always shared [owner 2026-11-20: "Quests are always shared for split-screen
/// players"; "Shared progression is built in ... There is no opt-in"].
pub(crate) fn joint_question(mut p: ResMut<CoopProgress>, social: Option<ResMut<crate::coop_social::Social>>, syncing: Option<Res<crate::coop_downed::SyncingScreen>>, player_two: Option<Res<crate::split_screen::PlayerTwo>>) {
    let Some(mut social) = social else { return };
    if p.role != Role::Guest {
        p.joint_on = None;
        social.joint_ask = false;
        social.joint_answer = None;
        return;
    }
    if p.joint_on.is_some() {
        return;
    }
    if player_two.is_some() {
        info!("co-op: share quest progress: yes (split screen's player 2)");
        p.joint_on = Some(true);
        social.joint_ask = false;
        return;
    }
    if let Some(v) = std::env::var(JOINT_ENV).ok().filter(|v| v == "0" || v == "1") {
        info!("co-op: share quest progress: {} ({JOINT_ENV})", if v == "1" { "yes" } else { "no" });
        p.joint_on = Some(v == "1");
        return;
    }
    if let Some(yes) = social.joint_answer.take() {
        p.joint_on = Some(yes);
        return;
    }
    if !social.joint_ask && !syncing.is_some_and(|s| s.0) && p.my_id.is_some() {
        info!("co-op: asking whether to share quest progress this session");
        social.joint_ask = true;
    }
}

/// This game's saves: announced to the others unless followed or quiet.
pub(crate) fn announce_saves(mut p: ResMut<CoopProgress>, mut done: MessageReader<SaveDone>, cfg: Res<SaveConfig>, time: Res<Time>) {
    let now = time.elapsed_secs_f64();
    for d in done.read() {
        if d.result.is_err() || p.role == Role::Solo {
            continue;
        }
        let slot = |n: &str| cfg.path_of(n).ok();
        let kind = if Some(&d.path) == slot(fnv_save::QUICK_NAME).as_ref() {
            SaveKind::Quick
        } else if Some(&d.path) == slot(fnv_save::AUTO_NAME).as_ref() {
            SaveKind::Auto
        } else if Some(&d.path) == slot(fnv_save::SYSTEM_NAME).as_ref() {
            SaveKind::System
        } else {
            SaveKind::Manual
        };
        let what = p.saves.saved(&d.path, matches!(kind, SaveKind::Auto | SaveKind::System), now);
        if what != Announce::Quiet {
            std::env::set_var(SHARED_ENV, &d.path);
        }
        if what == Announce::Tell {
            let stamp = stamp();
            info!("co-op: saved {} ({kind:?}): every game saves too (shared save {stamp:08x})", d.path.display());
            p.outbox.push(Shared::Save { stamp, kind });
        }
    }
}

/// Saves another player made, written here as soon as saving is allowed.
pub(crate) fn follow_saves(world: &mut World) {
    if world.get_resource::<CoopProgress>().is_none_or(|p| p.saves.waiting.is_empty()) || world.contains_resource::<crate::save::PendingEngine>() {
        return;
    }
    if crate::save::not_now(world).is_some() {
        return;
    }
    let cfg = world.resource::<SaveConfig>().clone();
    let kinds = std::mem::take(&mut world.resource_mut::<CoopProgress>().saves.waiting);
    for kind in kinds {
        let r = follow_request(kind, &cfg);
        match cfg.path_of(&r.name) {
            Ok(path) => {
                info!("save: a co-op save: {:?} because another player saved", r.name);
                world.resource_mut::<CoopProgress>().saves.following(path);
                world.write_message(r);
            }
            Err(e) => warn!("save: a co-op save cannot be made: {e}"),
        }
    }
}

/// The host: everyone down for [`DOWN_HOLD`]: every game back to its last shared save.
pub(crate) fn all_down(mut p: ResMut<CoopProgress>, time: Res<Time>, mut corner: Option<ResMut<crate::corner_messages::CornerMessages>>, mut load: MessageWriter<LoadRequest>) {
    let p = &mut *p;
    if p.role != Role::Host {
        return;
    }
    match p.saves.down(p.everyone_down, time.elapsed_secs_f64()) {
        DownStep::Wait => {}
        DownStep::TellReload => {
            say(&mut corner, "Everyone is down: back to the last shared save".into());
            p.outbox.push(Shared::Reload { stamp: stamp() });
        }
        DownStep::Load(path) => {
            info!("co-op: everyone down: loading the last shared save {}", path.display());
            load.write(LoadRequest { path });
        }
        DownStep::NoSave => say(&mut corner, "Everyone is down, and there is no shared save to go back to".into()),
    }
}

/// A guest down with nobody near: its own last save (module notes).
pub(crate) fn alone_down(mut p: ResMut<CoopProgress>, time: Res<Time>, mut corner: Option<ResMut<crate::corner_messages::CornerMessages>>, mut load: MessageWriter<LoadRequest>) {
    let p = &mut *p;
    let alone = p.role == Role::Guest && p.alone_down;
    match p.saves.alone(alone, time.elapsed_secs_f64()) {
        DownStep::Load(path) => {
            say(&mut corner, "Down with nobody near: back to your last save".into());
            info!("co-op: down far from the other players: loading this game's last save {}", path.display());
            std::env::set_var(SYNC_ENV, "1");
            load.write(LoadRequest { path });
        }
        DownStep::NoSave => say(&mut corner, "Down with nobody near, and no save to go back to: respawn by another player".into()),
        _ => {}
    }
}
