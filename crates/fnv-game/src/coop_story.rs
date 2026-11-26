//! What the host's story gives or takes from a co-op guest (private fork; queue items 67
//! and 81, owner 2026-11-07): it belongs to that host's world, so it is undone when the
//! guest leaves and never written into the guest's own save.
//!
//! - **What counts.** While this game is a guest ([`Game::coop_guest`]), every change a
//!   script makes to the player's items (AddItem, RemoveItem, RemoveAllItems), perks
//!   (AddPerk, RemovePerk) and spells (AddSpell, RemoveSpell) is recorded here as a net
//!   change ([`CoopStory`]). So are the companion perks the host's companions give
//!   (nvf-play `coop_companions`, item 67). Dead Money's collar and jumpsuit, the gear
//!   it takes, Old World Blues' gown: all come from scripts [observed: DM SCPT
//!   0x0100C59E `player.RemoveAllItems`, OWB adds and equips the Patient Gown,
//!   parity session 2026-11-07, queue item 84].
//! - **What does not.** What the player picks up, buys, loots or is paid, its XP, and
//!   the rewards shared when the host finishes a quest (`crate::coop_rewards`): none of
//!   that comes through a script function on the player [design: the queue's rule, "normal
//!   loot and rewards the guest earns stay"]. The console's lines do not count either
//!   (the player's own), except under the test aid that makes them (`console_counts`).
//! - **Undoing it** ([`CoopStory::undo_on`]): the guest's own save is its game as it was
//!   when it joined with the character as it is now (`GameSnapshot::with_character_of`).
//!   Before that, the character has the story's changes taken back: items given are
//!   removed (up to what is still carried), items taken are given back with their
//!   condition and mods, perks go back to the rank they had, spells added are removed and
//!   spells removed come back. Nothing is undone in the running game: the guest is still
//!   in the host's world [design].
//! - Not kept in saves: a guest's game that loads starts with nothing recorded, and the
//!   save it loaded had none of it [design].

use crate::data::GameData;
use crate::Game;
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};

/// The host's story's net changes to the guest's player (see the module notes).
#[derive(Debug, Clone, Default)]
pub struct CoopStory {
    /// Items by base form and extra data (not equipped), net count added (taken: < 0).
    pub items: Vec<(FormId, Extra, i32)>,
    /// Perks changed, with the rank the player had before the first change.
    pub perks: BTreeMap<FormId, u8>,
    /// Spells added (true) or removed (false), net.
    pub spells: BTreeMap<FormId, bool>,
    /// Items the story put on the player (equipped, maybe locked on) that the guest
    /// carried before: only taken off and unlocked in the guest's save ([`CoopStory::story_gear`]).
    pub unequip: BTreeSet<FormId>,
    /// Test aid: the console's lines count as the story's.
    pub console_counts: bool,
}

/// The player's items now, by base form and extra data (not equipped).
pub fn player_groups(g: &Game) -> Vec<(FormId, Extra, i32)> {
    let mut out: Vec<(FormId, Extra, i32)> = Vec::new();
    if let Some(inv) = g.world.peek(FormId::PLAYER_REF).and_then(|r| r.inventory.as_ref()) {
        for (item, extra, n) in inv.groups() {
            add_group(&mut out, item, Extra { equipped: false, ..extra }, n);
        }
    }
    out
}

fn add_group(list: &mut Vec<(FormId, Extra, i32)>, item: FormId, extra: Extra, n: i32) {
    match list.iter_mut().find(|(i, e, _)| *i == item && *e == extra) {
        Some(g) => g.2 += n,
        None => list.push((item, extra, n)),
    }
    list.retain(|g| g.2 != 0);
}

impl CoopStory {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.perks.is_empty() && self.spells.is_empty() && self.unequip.is_empty()
    }

    /// Record the change from `before` to `after` (the player's items around a script call).
    pub fn record_items(&mut self, before: &[(FormId, Extra, i32)], after: &[(FormId, Extra, i32)]) {
        for &(item, extra, n) in after {
            let was = before.iter().find(|(i, e, _)| *i == item && *e == extra).map_or(0, |g| g.2);
            if n != was {
                add_group(&mut self.items, item, extra, n - was);
            }
        }
        for &(item, extra, was) in before {
            if !after.iter().any(|(i, e, _)| *i == item && *e == extra) {
                add_group(&mut self.items, item, extra, -was);
            }
        }
    }

    /// Story gear put on the guest without a script function (scene-stalls'
    /// `Game::follow_story_gear`, the host's DLC outfit): `added` when this game gave the
    /// item (one is taken back in the guest's save), else the guest had one already and
    /// it is only taken off and unlocked there.
    pub fn story_gear(&mut self, item: FormId, added: bool) {
        if added {
            add_group(&mut self.items, item, Extra::default(), 1);
        }
        self.unequip.insert(item);
    }

    /// Record a perk change: `before` is the rank the player had just before it.
    pub fn record_perk(&mut self, perk: FormId, before: u8) {
        self.perks.entry(perk).or_insert(before);
    }

    /// Record a spell added (`added`) or removed.
    pub fn record_spell(&mut self, spell: FormId, added: bool) {
        match self.spells.get(&spell) {
            Some(&was) if was != added => {
                self.spells.remove(&spell);
            }
            _ => {
                self.spells.insert(spell, added);
            }
        }
    }

    /// This record without what `keep` keeps (P5: the unique rewards of quests the guest
    /// claimed a stage of, `crate::coop_uniques`): items given and perks and spells added
    /// that are kept are left out, so [`CoopStory::undo_on`] leaves them on the character.
    /// What the story took is still given back.
    pub fn without(&self, keep: impl Fn(FormId) -> bool) -> CoopStory {
        let mut s = self.clone();
        s.items.retain(|&(item, _, n)| n <= 0 || !keep(item));
        s.unequip.retain(|item| !keep(*item));
        s.perks.retain(|&perk, _| !keep(perk));
        s.spells.retain(|&spell, &mut added| !added || !keep(spell));
        s
    }

    /// Take the story's changes back from the player of `s` (a snapshot of the game as
    /// it is now; see the module notes). What was undone, for the log.
    pub fn undo_on(&self, s: &mut crate::game::GameSnapshot) -> Vec<String> {
        let p = FormId::PLAYER_REF;
        let mut done = Vec::new();
        if let Some(r) = s.sim.refs.get_mut(&p) {
            for item in self.unequip.iter().chain(self.items.iter().filter(|g| g.2 > 0).map(|g| &g.0)) {
                r.equip_locks.remove(item);
                if let Some(inv) = r.inventory.as_mut() {
                    let n = inv.count(*item);
                    for (e, c) in inv.take(*item, n) {
                        inv.add_extra(*item, c, Extra { equipped: false, ..e });
                    }
                }
            }
            if !self.unequip.is_empty() {
                done.push(format!("{} story items taken off", self.unequip.len()));
            }
        }
        if let Some(inv) = s.sim.refs.get_mut(&p).and_then(|r| r.inventory.as_mut()) {
            for &(item, extra, n) in &self.items {
                if n > 0 {
                    // Given: take it back, those units first, then any of the item.
                    let mut left = n;
                    let carried = inv.count(item).min(n);
                    for (_, x) in inv.take(item, carried) {
                        left -= x;
                    }
                    if left < n {
                        done.push(format!("{} x {item} given by the story taken back", n - left));
                    }
                } else if n < 0 {
                    inv.add_extra(item, -n, extra);
                    done.push(format!("{} x {item} the story took given back", -n));
                }
            }
        }
        for (&perk, &before) in &self.perks {
            // A perk a script took and gave back (or gave at the rank it had) is as it was.
            if s.player.perks.get(&perk).copied().unwrap_or(0) == before {
                continue;
            }
            match before {
                0 => {
                    s.player.perks.remove(&perk);
                }
                r => {
                    s.player.perks.insert(perk, r);
                }
            }
            done.push(format!("perk {perk} back to rank {before}"));
        }
        if let Some(x) = s.extra.get_mut(&p) {
            for (&spell, &added) in &self.spells {
                if added {
                    x.spells.retain(|&q| q != spell);
                } else if !x.spells.contains(&spell) {
                    x.spells.push(spell);
                }
            }
        }
        for (&spell, &added) in &self.spells {
            if added {
                s.effects.retain(|e| !(e.target == p && e.source == spell && e.worn.is_none()));
            }
            done.push(format!("spell {spell} {}", if added { "the story added removed" } else { "the story removed given back" }));
        }
        done
    }
}

impl Game<'_> {
    /// Whether a script call in `ctx` on the player counts as the host's story (module notes).
    pub fn story_counts(&self, ctx: &crate::functions::Ctx) -> bool {
        // A guest's own purchase is its own (`Game::guest_service`).
        self.coop_guest && self.guest_service == 0 && (self.coop_story.console_counts || &*ctx.unit != "console")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_story_that_takes_and_gives_back_leaves_nothing() {
        let (gear, collar) = (FormId(0x10), FormId(0x20));
        let worn = Extra { condition: Some(0.5), ..Extra::default() };
        let mut s = CoopStory::default();
        // Dead Money takes the gear ...
        s.record_items(&[(gear, worn, 1)], &[]);
        // ... gives the collar ...
        s.record_items(&[], &[(collar, Extra::default(), 1)]);
        assert_eq!(s.items, vec![(gear, worn, -1), (collar, Extra::default(), 1)]);
        // ... and gives the gear back.
        s.record_items(&[(collar, Extra::default(), 1)], &[(collar, Extra::default(), 1), (gear, worn, 1)]);
        assert_eq!(s.items, vec![(collar, Extra::default(), 1)]);
        // A perk keeps the rank before its first change; a spell added then removed is gone.
        s.record_perk(FormId(0x30), 0);
        s.record_perk(FormId(0x30), 1);
        assert_eq!(s.perks[&FormId(0x30)], 0);
        s.record_spell(FormId(0x40), true);
        s.record_spell(FormId(0x40), false);
        assert!(s.spells.is_empty());
    }

    #[test]
    fn without_leaves_kept_gifts_out_but_still_gives_back_what_was_taken() {
        let (unique, other, taken, perk, spell) = (FormId(0x10), FormId(0x11), FormId(0x12), FormId(0x30), FormId(0x40));
        let mut s = CoopStory::default();
        s.record_items(&[(taken, Extra::default(), 1)], &[(unique, Extra::default(), 1), (other, Extra::default(), 2)]);
        s.record_perk(perk, 0);
        s.record_spell(spell, true);
        s.story_gear(unique, false);
        let keep = |f: FormId| f == unique || f == perk || f == spell || f == taken;
        let w = s.without(keep);
        // The kept unique, perk and spell are not undone; the other gift is, and the
        // item the story took comes back even though `keep` names it.
        assert_eq!(w.items, vec![(other, Extra::default(), 2), (taken, Extra::default(), -1)]);
        assert!(w.perks.is_empty() && w.spells.is_empty() && w.unequip.is_empty());
        // Keeping nothing is the record as it was.
        let all = s.without(|_| false);
        assert_eq!((all.items, all.perks, all.spells, all.unequip), (s.items.clone(), s.perks.clone(), s.spells.clone(), s.unequip.clone()));
    }
}

// ---- Moved from `crate::coop` (story co-op split, §19) ----

/// What a co-op guest's quest list shows: the host's active quest ([`Game::coop_host_quest`]).
#[derive(Debug, Clone, PartialEq)]
pub struct HostQuest {
    pub quest: FormId,
    /// Its objectives shown or done, by index: whether each is done.
    pub objectives: BTreeMap<i32, bool>,
    pub completed: bool,
    pub failed: bool,
}

/// Stages done a [`HostQuestState`] carries at most: the highest ones.
pub const HOST_STAGES_DONE: usize = 32;

/// The host's story as a co-op guest's world reads it ([`Game::coop_host_story`]).
///
/// A guest leaves the story to the host: its own game's quests stay where its save had
/// them (it never talks to the quest NPCs), so a door or activator whose script asks
/// the story found the guest's own quest instead of the host's. Long 15's gate at the
/// Mojave Outpost opens only once `ALLong15EntranceQuest.iPapersPlease` is 1, set by
/// talking to the guard; the host's was, the guest's never is, and the guest's game ran
/// the script's other branch, the guard's conversation, which no script starts with a
/// guest: the gate did nothing [observed: owner's ship17 co-op, "guest cant use gate to
/// walk i15", host log 2026-11-13 03:39:17; the script's text in Long15Reloaded.esm
/// SCPT 0x1E0025C2].
///
/// - **What it holds.** Each quest the host's game has a state for (its stage, the
///   highest [`HOST_STAGES_DONE`] stages done, running, ended), and every variable of the
///   quests' scripts, as the host's game has them now ([`Game::story_view`]). nvforever's
///   `coop` sends them; a guest's game keeps the newest of each here.
/// - **Who reads it.** A script on a placed reference (a door, an activator, a trigger:
///   [`InstKey::Ref`]): `Quest.var`, GetStage, GetStageDone, GetQuestRunning and
///   GetQuestCompleted give the host's when it sent that quest [design]. The world's
///   references are the host's world's; a quest's own script (a mod's settings, the
///   guest's own story), a result script and a condition read the guest's own game, so
///   a guest's mod settings kept in quest variables stay its own [design].
/// - Nothing is written into the guest's quests: its own game, and its saves, keep them
///   [design: `save::KeepSolo`]. Not saved.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostStory {
    pub quests: BTreeMap<FormId, HostQuestState>,
    /// Quest script variables: (quest, variable index) to value.
    pub vars: BTreeMap<(FormId, u16), fnv_script::vm::Value>,
}

/// One quest of the [`HostStory`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostQuestState {
    /// GetStage.
    pub stage: i32,
    pub running: bool,
    /// Completed or failed (GetQuestCompleted).
    pub ended: bool,
    /// The highest stages done, at most [`HOST_STAGES_DONE`], in order.
    pub done: Vec<i32>,
    /// Failed (a Fail Quest stage, FailQuest); `ended` too.
    pub failed: bool,
    /// Its objectives shown or done, by index: whether each is done. A guest's quest list
    /// and objectives are the host's from these (item 205).
    pub objectives: BTreeMap<i32, bool>,
    /// When the host's quest list first showed it (the host's Pip-Boy's running count,
    /// larger is newer; 0: not yet), so a guest's list is in the host's order (item 205).
    pub seen: u64,
}

impl HostQuestState {
    /// GetStageDone: from the stages carried; a stage below the lowest carried, when some
    /// were left out, counts as done if it is not above the stage reached [hypothesis:
    /// close enough for a gate's check; the cap only bites on quests of more than
    /// [`HOST_STAGES_DONE`] stages].
    pub fn stage_done(&self, stage: i32) -> bool {
        if self.done.contains(&stage) {
            return true;
        }
        self.done.len() >= HOST_STAGES_DONE && self.done.first().is_some_and(|&low| stage < low)
    }
}

/// How near a story NPC every player must be for the host to talk to it, and how near the
/// host a guest must be for a script's move of the host to take it along (owner,
/// 2026-11-09: "within sight") [design: about the distance the HUD's compass shows].
pub const STORY_NEAR: f32 = 2000.0;

/// A co-op host's talk held for the other players ([`Game::story_gate`]).
#[derive(Debug, Clone, PartialEq)]
pub struct StoryWait {
    /// The story NPC.
    pub actor: FormId,
    /// The other players' actors that are not near it.
    pub far: Vec<FormId>,
    /// When the talk was last asked for ([`Game::time`]).
    pub at: f64,
    /// When this hold began ([`Game::time`]): asked again without a break, it keeps it.
    pub since: f64,
    /// Asked by the NPC's own greet, not the host's try to talk
    /// ([`Game::story_gate_npc`]).
    pub by_npc: bool,
}

/// How long (game seconds) a hold an NPC's greet asked for shows on the screens
/// ([`Game::story_gate_npc`]) [design: long enough to read the banner once].
pub const NPC_WAIT_SHOWN: f64 = 6.0;

impl StoryWait {
    /// Whether the screens show this hold at `now` ([`NPC_WAIT_SHOWN`]): always for the
    /// host's own try to talk, only at first for an NPC's greet.
    pub fn shown(&self, now: f64) -> bool {
        !self.by_npc || now - self.since < NPC_WAIT_SHOWN
    }
}

/// A story quest: the main quest's (by its Editor ID prefixes in FalloutNV.esm, as the
/// coverage report ranks them) or a DLC's main quest (NVDLC01MQ… to NVDLC04MQ…)
/// [observed: the Editor IDs of the four story add-ons' main quests].
pub(crate) fn story_quest(data: &GameData, q: FormId) -> bool {
    let Some(e) = data.edid_of.get(&q) else { return false };
    let e = e.to_ascii_lowercase();
    let plugin = data.load_order.get((q.0 >> 24) as usize).map(|p| p.to_ascii_lowercase()).unwrap_or_default();
    (plugin == "falloutnv.esm" && crate::coverage::MAIN_PREFIXES.iter().any(|p| e.starts_with(p))) || dlc_main_quest(&e)
}

/// NVDLC0nMQ…: an add-on's main quest.
fn dlc_main_quest(edid: &str) -> bool {
    edid.len() > 9 && edid.starts_with("nvdlc0") && edid.as_bytes()[6].is_ascii_digit() && &edid[7..9] == "mq"
}

/// The quests a compiled script names: the quests in its reference list (SetStage,
/// StartQuest, a quest variable set or read). A unit without compiled data falls back on
/// its source, the Editor ID after a SetStage or StartQuest [observed: Honest Hearts' Jed
/// greeting, line 0x0100F195, starts NVDLC02MQ01 by its reference list; the source scan
/// alone left Jed out, laptop run story-far 2026-11-09].
fn unit_quests(data: &GameData, unit: &fnv_script::unit::ScriptUnit) -> Vec<FormId> {
    if unit.has_scda {
        return unit
            .refs
            .iter()
            .copied()
            .filter_map(|r| match r {
                fnv_script::unit::RefSlot::Form(f) if data.is_quest(FormId(f)) => Some(FormId(f)),
                _ => None,
            })
            .collect();
    }
    unit.source.as_deref().map(|src| quests_named(data, src)).unwrap_or_default()
}

/// The quests a script's source sets a stage of or starts (SetStage, StartQuest), by the
/// Editor ID after the call.
fn quests_named(data: &GameData, source: &str) -> Vec<FormId> {
    let low = source.to_ascii_lowercase();
    let mut out = Vec::new();
    for call in ["setstage", "startquest"] {
        for (i, _) in low.match_indices(call) {
            let rest = low[i + call.len()..].trim_start();
            let name: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
            if let Some(q) = data.by_edid(&name) {
                out.push(q);
            }
        }
    }
    out
}

/// Every story quest's speakers ([`Game::story_npc`]).
fn story_speakers(data: &GameData) -> std::collections::HashMap<FormId, Vec<FormId>> {
    let mut out: std::collections::HashMap<FormId, Vec<FormId>> = std::collections::HashMap::new();
    for info in data.infos.values() {
        let mut quests: Vec<FormId> = info.quest.into_iter().filter(|q| story_quest(data, *q)).collect();
        for u in [info.begin, info.end].into_iter().flatten() {
            quests.extend(unit_quests(data, &data.unit(u).unit).into_iter().filter(|q| story_quest(data, *q)));
        }
        if quests.is_empty() {
            continue;
        }
        let Some(speaker) = info.speaker.or_else(|| crate::coverage::line_actor(data, info)) else { continue };
        let list = out.entry(speaker).or_default();
        for q in quests {
            if !list.contains(&q) {
                list.push(q);
            }
        }
    }
    out
}

/// Where an add-on checkpoint's gear may go (item 211; owner, 2026-11-14, via parity:
/// guests were seen in Dead Money's gear).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointGear {
    /// Not an add-on checkpoint's: it goes anywhere.
    Free,
    /// The checkpoint of this container holds this player's items now: it goes, and is
    /// taken away again when the checkpoint gives them back.
    In(FormId),
    /// An add-on checkpoint's, and this player's items are not in it: it does not go.
    Out,
}

/// The containers the load order's scripts put the player's whole inventory in: a
/// `player.RemoveAllItems <container>` call (Dead Money's bunker, SCPT 0x0100C59E into
/// NVDLC01PlayerEquipmentContainerRef 0x0100EFCC; FalloutNV.esm SCPT 0x0015E57A and INFO
/// 0x000E2849 into 0x000E3669) [observed: `fnvtool script decompile`].
pub fn strip_containers_of(data: &GameData) -> BTreeSet<FormId> {
    use fnv_script::ir::{Arg, Stmt};
    use fnv_script::unit::RefSlot;
    let remove_all = data.table.by_name("RemoveAllItems");
    let mut out = BTreeSet::new();
    for c in &data.units {
        c.program.walk(&mut |s| {
            let Stmt::Call { call } = s else { return };
            if Some(call.opcode) != remove_all || !matches!(call.on.and_then(|r| c.unit.slot(r)), Some(RefSlot::Form(f)) if f == FormId::PLAYER_REF.0) {
                return;
            }
            if let Some(Arg::Ref(r)) = call.args.first() {
                if let Some(RefSlot::Form(f)) = c.unit.slot(*r) {
                    out.insert(FormId(f));
                }
            }
        });
    }
    out
}

impl Game<'_> {
    /// On a guest: the host's quest view is `new` now (nvforever `coop`). The quest it
    /// showed before keeps its objectives, for that quest's page once it ended.
    pub fn coop_set_host_quest(&mut self, new: Option<HostQuest>) {
        if self.coop_host_quest == new {
            return;
        }
        if let Some(old) = self.coop_host_quest.take() {
            self.coop_host_objectives.insert(old.quest, old.objectives);
        }
        self.coop_host_quest = new;
    }

    /// On a guest: the host's `quest` ended, failed or completed (item 205). The guest's
    /// quest list shows it as done, as the host's own does ([`HostQuest`]). Whether this
    /// is news: a quest failed once is not told again; a completed quest that fails after
    /// is (a Fail Quest stage also reads as completed, `Game::set_stage`).
    pub fn coop_host_quest_ended(&mut self, quest: FormId, failed: bool) -> bool {
        match self.coop_host_ended.iter().position(|(q, _)| *q == quest) {
            Some(i) if self.coop_host_ended[i].1 || !failed => false,
            Some(i) => {
                self.coop_host_ended[i].1 = true;
                true
            }
            None => {
                self.coop_host_ended.push((quest, failed));
                true
            }
        }
    }

    /// The host's quest view and ended quests are forgotten: this game is no guest now.
    pub fn coop_forget_host_quests(&mut self) {
        self.coop_host_quest = None;
        self.coop_host_ended.clear();
        self.coop_host_objectives.clear();
    }

    /// The host's: its story now, for the guests ([`HostStory`]): each quest with a state
    /// (running, ended or with a stage done) and every variable of the quests' scripts.
    pub fn story_view(&self) -> HostStory {
        let quests = self
            .quests
            .iter()
            .filter(|(_, s)| s.running || s.completed || s.failed || !s.stages_done.is_empty())
            .map(|(q, s)| {
                let skip = s.stages_done.len().saturating_sub(HOST_STAGES_DONE);
                let objectives = s.objectives.iter().filter(|(_, o)| o.displayed || o.completed).map(|(i, o)| (*i, o.completed)).collect();
                (*q, HostQuestState { stage: s.stage(), running: s.running, ended: s.completed || s.failed, done: s.stages_done.iter().skip(skip).copied().collect(), failed: s.failed, objectives, seen: 0 })
            })
            .collect();
        let vars = self
            .instances
            .iter()
            .filter_map(|(k, i)| match k {
                crate::game::InstKey::Quest { quest } => Some((*quest, i)),
                _ => None,
            })
            .flat_map(|(q, i)| i.vars.iter().map(move |(ix, v)| ((q, *ix), *v)))
            .collect();
        HostStory { quests, vars }
    }

    /// A guest's: the host's story for a script running as `inst`, when it reads the
    /// host's ([`HostStory`]: a guest's game, a placed reference's script).
    pub fn host_story(&self, inst: Option<crate::game::InstKey>) -> Option<&HostStory> {
        (self.coop_guest && matches!(inst, Some(crate::game::InstKey::Ref { .. }))).then_some(&self.coop_host_story)
    }

    /// A guest: `actor` is a target of the host's active quest's open objectives, so the
    /// quest is on it and the guest leaves it to the host entirely ("Wait for <host>";
    /// owner, item 130 Q1) [design: guests are the host's companions].
    pub fn guest_quest_locked(&mut self, actor: FormId) -> bool {
        if !self.coop_guest {
            return false;
        }
        let Some(q) = self.coop_host_quest.as_ref().map(|h| h.quest) else { return false };
        self.check_quest_targets(q).iter().any(|t| t.target == actor)
    }

    /// `actor` is in a conversation with another player of the co-op game, not with this
    /// one ([`Game::coop_talking`] holds it, this game's own conversation does not): it
    /// offers no second conversation, "Wait for <host>" as a story NPC does (parity,
    /// 2026-11-14: guest B was offered "Talk" on Sarah Weintraub while the host talked
    /// to her) [design: one conversation per NPC].
    /// A replication guest's own script started (`started`) or stopped quest `q`: a story
    /// quest it started runs its script here until it stops ([`Game::guest_own_quests`]).
    /// True when the set changed; nothing off a replication guest.
    pub fn guest_own_quest(&mut self, q: FormId, started: bool) -> bool {
        if !self.world_logic_off {
            return false;
        }
        if started {
            self.guest_own_quests.insert(q)
        } else {
            self.guest_own_quests.remove(&q)
        }
    }

    /// What scripts put on the player that it still wears ([`Game::script_worn`]), with
    /// whether locked on: a co-op host's story gear, for the guests to wear too.
    pub fn story_gear(&self) -> Vec<(FormId, bool)> {
        let worn = |item: FormId| self.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.is_equipped(item));
        self.script_worn.iter().filter(|(item, _)| worn(**item)).map(|(item, locked)| (*item, *locked)).collect()
    }

    /// A co-op guest wears what the host's story put on the host's player (`host`, the
    /// host's [`Game::story_gear`]), and takes off what it no longer wears: a DLC start
    /// dresses every player alike (overnight item 84: Dead Money's collar and jumpsuit,
    /// QUST 0x01000FBF stage 5; Old World Blues' patient gown, QUST 0x03002FCB stage 10)
    /// [observed: `fnvtool script decompile`; design: the owner's rule]. An item the
    /// player lacks is added (as AddItem gives it, 99.9% health); a locked one is locked
    /// on here too. Taken off, an added item is taken away again, so nothing the host's
    /// story gave stays with the guest ([`Game::coop_story_gear`]). An item the guest
    /// already wears is its own and is left as it is, on and off ([`Game::coop_story_kept`]).
    /// `host` empty takes everything off (the guest left). Returns the items put on and
    /// taken off.
    pub fn follow_story_gear(&mut self, host: &[(FormId, bool)]) -> (Vec<FormId>, Vec<FormId>) {
        // Story co-op off (an online server, §19): nothing of a host's story is worn.
        if !self.story_coop {
            return (Vec::new(), Vec::new());
        }
        let me = FormId::PLAYER_REF;
        // An add-on checkpoint's gear only while this player's items are in it (item 211).
        let host: Vec<(FormId, bool)> = host.iter().copied().filter(|&(item, _)| self.coop_checkpoint_of(item) != CheckpointGear::Out).collect();
        let host = &host[..];
        let mut on = Vec::new();
        let wears = |g: &Self, item: FormId| g.world.peek(me).and_then(|s| s.inventory.as_ref()).is_some_and(|i| i.is_equipped(item));
        for &(item, locked) in host {
            if self.coop_story_gear.contains_key(&item) || self.coop_story_kept.contains(&item) {
                continue;
            }
            // Worn already (the guest's own Pip-Boy): its own, nothing to put on and
            // nothing to take off later.
            if wears(self, item) {
                self.coop_story_kept.insert(item);
                continue;
            }
            let had = self.world.item_count(me, item).unwrap_or(0) > 0;
            if !had && self.world.add_item_at_condition(me, item, 1, Some(0.999)).is_err() {
                continue;
            }
            let _ = self.world.lock_equip(me, item, None);
            if self.world.equip(me, item).is_ok() {
                if locked {
                    let _ = self.world.lock_equip(me, item, Some(fnv_sim::world::EquipLock::NoUnequip));
                }
                on.push(item);
            }
            self.coop_story_gear.insert(item, !had);
        }
        // The guest's own copy of an add-on checkpoint's gear the host's story took off
        // inside it goes too: NVDLC01MQ03 stage 100 takes the player's collar, whoever's
        // it is (item 211; tri9: guest B kept its own collar from its save).
        let dropped: Vec<FormId> = self.coop_story_kept.iter().copied().filter(|i| !host.iter().any(|(h, _)| h == i)).collect();
        for item in dropped {
            self.coop_story_kept.remove(&item);
            if matches!(self.coop_checkpoint_of(item), CheckpointGear::In(_)) {
                let _ = self.world.lock_equip(me, item, None);
                let _ = self.world.unequip(me, item);
                let _ = self.world.remove_item(me, item, 1);
                tracing::info!("co-op: {} taken from this player: the host's story took its own off inside the checkpoint", self.data.name(item));
            }
        }
        let gone: Vec<FormId> = self.coop_story_gear.keys().copied().filter(|i| !host.iter().any(|(h, _)| h == i)).collect();
        for &item in &gone {
            let added = self.coop_story_gear.remove(&item).unwrap_or(false);
            // An add-on checkpoint's gear the host's story took off inside it (Dead
            // Money's collar, NVDLC01MQ03 stage 100) goes from this player too (item 211).
            let mut checkpoint = false;
            for held in self.coop_checkpoint_gear.values_mut() {
                if let Some(i) = held.iter().position(|(h, _)| *h == item) {
                    held.remove(i);
                    checkpoint = true;
                }
            }
            let _ = self.world.lock_equip(me, item, None);
            let _ = self.world.unequip(me, item);
            if added || checkpoint {
                let _ = self.world.remove_item(me, item, 1);
            }
        }
        if !on.is_empty() || !gone.is_empty() {
            self.sync_actor_effects(me);
        }
        (on, gone)
    }

    /// Whether `actor` is a story NPC: one with a line of a story quest not yet completed
    /// or failed, or a line whose scripts set a stage of (or start) one ([`story_quest`]).
    /// Its speakers are found once, by the line's fixed speaker or its own GetIsID
    /// condition, as the coverage report finds them.
    pub fn story_npc(&mut self, actor: FormId) -> bool {
        let data = self.data;
        let base = crate::functions::base_of(self, actor);
        let speakers = self.story_speakers.get_or_insert_with(|| story_speakers(data));
        let quests: Vec<FormId> = [Some(actor), base].into_iter().flatten().filter_map(|k| speakers.get(&k)).flatten().copied().collect();
        quests.into_iter().any(|q| !self.quests.get(&q).is_some_and(|s| s.completed || s.failed))
    }

    /// The other players not within [`STORY_NEAR`] units of `actor` in its space.
    pub fn players_far_from(&self, actor: FormId) -> Vec<FormId> {
        let Some((space, at)) = self.space_pos(actor) else { return Vec::new() };
        self.coop_actors
            .keys()
            .copied()
            .filter(|p| !self.space_pos(*p).is_some_and(|(s, q)| s == space && (0..3).map(|i| (q[i] - at[i]).powi(2)).sum::<f32>() <= STORY_NEAR * STORY_NEAR))
            .collect()
    }

    /// A co-op host's talk with a story NPC waits until every other player is near it
    /// (owner, 2026-11-09: "testing host not being able to talk to important NPCs when
    /// guests are too far"; story NPCs, within sight): true while one is not, with the
    /// wait put in [`Game::coop_story_wait`] for the host's screen and the far players'
    /// prompts. Asked when the host's player starts a conversation and when an NPC's
    /// Dialogue package would force-greet it (`fnv_ai`); a script's StartConversation is
    /// not held (its scene goes on). No gate for a guest's game or a game alone; never a
    /// choice for the host (owner 2026-11-09: "It shouldn't be a choice the host should
    /// have to wait").
    pub fn story_gate(&mut self, actor: FormId) -> bool {
        self.story_hold(actor, false)
    }

    /// [`Game::story_gate`] for an NPC's own force greet or Say To line (`fnv_ai`): held
    /// the same way, but the hold is shown on the screens only for its first
    /// [`NPC_WAIT_SHOWN`] seconds. The NPC's package asks again every update for as long
    /// as a guest is away, so a banner would stay up through the host's normal play
    /// (owner, 2026-11-15: "WAITING FOR PLAYERS..." on the Strip while the host played,
    /// "it reads as a stuck co-op message"; a Strip Securitron's greet held for 16 s
    /// while the guest stayed in Freeside).
    pub fn story_gate_npc(&mut self, actor: FormId) -> bool {
        self.story_hold(actor, true)
    }

    fn story_hold(&mut self, actor: FormId, by_npc: bool) -> bool {
        // Story co-op off (an online server, §19): no story holds.
        if !self.story_coop {
            return false;
        }
        if self.coop_guest || self.coop_actors.is_empty() {
            self.coop_story_wait = None;
            return false;
        }
        let (actor, _) = self.talker(actor);
        let far = self.players_far_from(actor);
        if far.is_empty() || !self.story_npc(actor) {
            if self.coop_story_wait.as_ref().is_some_and(|w| w.actor == actor) {
                self.coop_story_wait = None;
            }
            return false;
        }
        // The same hold asked again keeps its start; the host's own try shows it again.
        let since = match &self.coop_story_wait {
            Some(w) if w.actor == actor && self.time - w.at <= NPC_WAIT_SHOWN && (by_npc || !w.by_npc) => w.since,
            _ => self.time,
        };
        let by_npc = by_npc && self.coop_story_wait.as_ref().is_none_or(|w| w.actor != actor || w.by_npc || self.time - w.at > NPC_WAIT_SHOWN);
        self.coop_story_wait = Some(StoryWait { actor, far, at: self.time, since, by_npc });
        true
    }

    /// Hand over this player's items of form type `code` (-1: all), but those in
    /// `except` (a form list), to checkpoint `container`; what it took, counted.
    pub fn coop_check_in(&mut self, container: FormId, code: i32, except: Option<FormId>) -> i32 {
        if code == 0 {
            return 0;
        }
        let except = except.map(|l| crate::functions::refs::list_members(self, l)).unwrap_or_default();
        // In the checkpoint even with nothing to hand over (`Game::coop_checkpoint_of`).
        self.coop_checked.entry(container).or_default();
        let forms = self.world.forms;
        let stacks: Vec<(FormId, i32)> = self.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map(|i| i.iter().collect()).unwrap_or_default();
        let mut took = 0;
        for (item, n) in stacks {
            let Some(it) = forms.item(item) else { continue };
            if it.non_playable_biped() || except.contains(&item) || self.world.is_quest_item(item) {
                continue;
            }
            if code != -1 && forms.sig(item).as_ref().and_then(crate::functions::items::form_type_code) != Some(code) {
                continue;
            }
            let Ok(inv) = self.world.inventory_mut(FormId::PLAYER_REF) else { continue };
            let groups = fnv_sim::inventory::unequipped(inv.take(item, n));
            let held = self.coop_checked.entry(container).or_default();
            for (extra, c) in groups {
                took += c;
                held.push((item, c, extra));
            }
        }
        took
    }

    /// Give this player back what checkpoint `container` holds of its; how many. The
    /// checkpoint's gear it was handed meanwhile goes first ([`Game::coop_checkpoint_of`]).
    pub fn coop_check_out(&mut self, container: FormId) -> i32 {
        let me = FormId::PLAYER_REF;
        // What the checkpoint's story handed this player and the host's story did not take
        // back is its own now, as the original leaves it with the host (item 211).
        let gear = self.coop_checkpoint_gear.remove(&container).unwrap_or_default();
        for (item, _) in gear {
            if self.coop_story_gear.remove(&item).is_some() {
                let _ = self.world.lock_equip(me, item, None);
            }
            if self.world.item_count(me, item).unwrap_or(0) > 0 {
                tracing::info!("co-op: {} is this player's now: the checkpoint {container} gives its items back", self.data.name(item));
            }
        }
        let Some(held) = self.coop_checked.remove(&container) else { return 0 };
        let mut gave = 0;
        for (item, c, extra) in held {
            if self.world.add_item_extra(FormId::PLAYER_REF, item, c, extra).is_ok() {
                gave += c;
            }
        }
        gave
    }

    /// Where `form` (a hand-out's quest, or an item of the host's story gear) may go on
    /// this player ([`CheckpointGear`]).
    pub fn coop_checkpoint_of(&mut self, form: FormId) -> CheckpointGear {
        let data = self.data;
        let plugin = form.0 >> 24;
        if plugin == 0 || form.0 >= 0xFF00_0000 {
            return CheckpointGear::Free;
        }
        let strip = self.strip_containers.get_or_insert_with(|| strip_containers_of(data));
        if !strip.iter().any(|c| c.0 >> 24 == plugin) {
            return CheckpointGear::Free;
        }
        match self.coop_checked.keys().find(|c| c.0 >> 24 == plugin && strip.contains(c)) {
            Some(c) => CheckpointGear::In(*c),
            None => CheckpointGear::Out,
        }
    }
}
