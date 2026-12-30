//! An online guest's doctor (overnight queue, owner 2026-11-15: "Doctor heal and rad removal
//! paid for by the GUEST apply to nothing, or to the host"). The services a guest buys
//! act on the guest, the player in the dialogue, and are its own.
//!
//! **How the masters' doctors work** [observed: FalloutNV.esm, `fnvtool script decompile`]:
//! - Rad removal: the line's result sets a stage of a doctor quest and takes the caps
//!   (INFO 0x000CE87F `SetStage VDoctors 30`, `player.RemoveItem Caps 100`); the stage's
//!   result is `player.RestoreAV RadiationRads 1000` (QUST 0x000CE959 stage 30).
//! - Healing and the addiction cure: the line sets the doctor's own Variable01 (1 heals,
//!   2 cures) and takes the caps (INFO 0x000CE882 `SetActorValue Variable01 1`,
//!   `player.RemoveItem Caps 75`). The doctor's object script then holds the player's
//!   controls, fades the screen and, 8 s later (10 s for the cure), sets the quest's
//!   stage 10 (`player.ResetHealth`) or 20 (the addictions' spells removed) and puts
//!   Variable01 to 3 (SCPT 0x0013A7F6, and a dozen alike).
//!
//! **Why a guest got nothing.** A guest was offered only lines that trade, deal Caravan,
//! exchange chips or call ResetHealth themselves; and a replication guest's game runs no
//! world reference's script (`Game::world_logic_off`), so a doctor's Variable01 set in
//! the guest's game set nothing going there, and the host's doctor never heard of it.
//!
//! **What a guest does now** [design]:
//! - It is offered a doctor's service lines ([`Services::lines`]): lines whose scripts
//!   only set a stage of a doctor quest ([`Services::quests`]), set the speaker's actor
//!   value, and take the payment, said by a doctor ([`Services::doctors`]).
//! - The line's scripts run in the guest's own game as before: `player` there is the
//!   guest's character, so the guest pays and the stage's result acts on it.
//! - The doctor's object script then runs in the guest's game for [`DOCTOR_RUN`] seconds
//!   (`Game::guest_own_refs`), as the original runs it for the player who paid: the fade,
//!   the controls, and the stage that heals or cures the guest. The host's doctor is not
//!   told; the host's game is untouched.
//! - What these scripts change of the guest's items and spells is the guest's own: the
//!   caps it paid stay paid and a cure stays
//!   cured in its own save (`Game::guest_service`). So do a cashier's chips.
//!
//! **On an online server** (docs/design/online-server.md §26.246) a player's health, limbs,
//! rads and effects are the server's: what the doctor did in the player's own game was put
//! back by the server some seconds later, and only the caps stayed paid. So the player's game
//! notes each care it was given ([`Game::take_cares`]: the doctor, the line that bought it,
//! the doctor quest's stage or the line itself), and the server, once the line is paid
//! ([`Game::care_price`]), gives the same care to the player's stand-in ([`Game::give_care`]).
//! It runs the stage's result scripts themselves, with the player as the subject: the
//! doctors' quests are barred there (`crate::quest_gate`), so SetStage would do nothing.
//! The addiction cure is offered by a flag a master's quest keeps, which runs in no such
//! game: it is set from the player's own addictions ([`Game::note_addictions`]).

use crate::data::{GameData, UnitId};
use crate::game::{Game, InstKey};
use fnv_script::ir::{Arg, Stmt, VarRef, VarSlot};
use fnv_script::vm::Value;
use fnv_script::unit::RefSlot;
use fnv_sim::FormId;
use std::collections::{BTreeMap, BTreeSet};

const SET_STAGE: u16 = 0x1039;
const RESET_HEALTH: u16 = 0x1150;
const RESTORE_AV: u16 = 0x1182;
const REMOVE_SPELL: u16 = 0x101D;
const SHOW_MESSAGE: u16 = 0x1059;
const SET_AV: u16 = 0x100F;
const REMOVE_ITEM: u16 = 0x1052;
const START_QUEST: u16 = 0x1036;
const DISABLE_CONTROLS: u16 = 0x1061;

/// How long a doctor's script runs in a guest's game after the guest's line: its
/// procedures take 8 s and 10 s and wait for the fade's end [observed: SCPT 0x0013A7F6
/// timers], with room to spare [design].
pub const DOCTOR_RUN: f32 = 30.0;

/// How far from a doctor (units) its care is still given by the server: a merchant's reach
/// (the server's copy of an NPC may stand a little elsewhere) [design].
pub const CARE_REACH: f64 = crate::online::traders::MERCHANT_REACH;

/// Bottle caps [observed: FalloutNV.esm MISC Caps001].
const CAPS: FormId = FormId(0xF);
/// The dialogue condition GetIsID [observed: functions.json, 72].
const GET_IS_ID: u16 = 72;

/// A care a doctor gave an online server's player in its own game (module notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Care {
    /// The doctor's reference.
    pub doctor: FormId,
    /// The line (INFO) that bought it.
    pub line: FormId,
    /// The doctor quest and its stage that saw to the player; `None`: the line's own script
    /// did (ResetHealth in it).
    pub stage: Option<(FormId, i32)>,
}

/// The masters' (and any mod's) doctors, found once from the data.
#[derive(Debug, Default)]
pub struct Services {
    /// Quests with no objectives whose stages only see to the player: heal it, restore
    /// its values, remove its spells (VDoctors 0x000CE959, Doctors 0x000963D4,
    /// 0x0015F0C0).
    pub quests: BTreeSet<FormId>,
    /// Object scripts that set a stage of one of [`Services::quests`].
    pub scripts: BTreeSet<FormId>,
    /// The base forms running one of [`Services::scripts`].
    pub doctors: BTreeSet<FormId>,
    /// The lines a guest may buy a doctor's service with.
    pub lines: BTreeSet<FormId>,
    /// The addiction cures ([`Services::quests`]' stages that remove spells and clear a flag).
    pub cures: Vec<Cure>,
}

/// A cure of the addictions: the spells it removes, and the flag it clears, by which the
/// doctors' lines offer it (VDoctors stage 20: `set Generic.addicted to 0`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cure {
    pub spells: BTreeSet<FormId>,
    /// The flag's quest and the variable's index in its script.
    pub flag: (FormId, u16),
}

fn calls(data: &GameData, u: UnitId) -> BTreeMap<u16, u64> {
    let mut n = BTreeMap::new();
    crate::intro::calls(&data.unit(u).program, &mut n);
    n
}

/// The quests a unit's reference list names.
fn quests_named(data: &GameData, u: UnitId) -> Vec<FormId> {
    data.unit(u)
        .unit
        .refs
        .iter()
        .filter_map(|r| match r {
            RefSlot::Form(f) if data.is_quest(FormId(*f)) => Some(FormId(*f)),
            _ => None,
        })
        .collect()
}

/// The cure a doctor quest's stage script is, if it is one that clears a quest's flag.
fn cure(data: &GameData, u: UnitId) -> Option<Cure> {
    let c = data.unit(u);
    let form = |r| match c.unit.slot(r) {
        Some(RefSlot::Form(f)) => Some(FormId(f)),
        _ => None,
    };
    let (mut spells, mut flag) = (BTreeSet::new(), None);
    for s in &c.program.top {
        match s {
            Stmt::Call { call } if call.opcode == REMOVE_SPELL => {
                if let Some(Arg::Ref(r)) = call.args.first() {
                    spells.extend(form(*r));
                }
            }
            Stmt::Set { target: VarRef { on: Some(q), var: VarSlot::Local { index, .. } }, .. } => {
                flag = form(*q).filter(|q| data.is_quest(*q)).map(|q| (q, *index)).or(flag);
            }
            _ => {}
        }
    }
    flag.filter(|_| !spells.is_empty()).map(|flag| Cure { spells, flag })
}

/// Find the doctors (module notes).
pub fn services(data: &GameData) -> Services {
    let cares = [RESET_HEALTH, RESTORE_AV, REMOVE_SPELL];
    let quests: BTreeSet<FormId> = data
        .quests
        .iter()
        .filter(|(_, d)| d.objectives.is_empty())
        .filter(|(_, d)| {
            let units: Vec<UnitId> = d.stages.values().flatten().filter_map(|e| e.unit).collect();
            let all: Vec<BTreeMap<u16, u64>> = units.iter().map(|&u| calls(data, u)).collect();
            !all.is_empty()
                && all.iter().any(|c| c.keys().any(|k| cares.contains(k)))
                && all.iter().all(|c| c.keys().all(|k| cares.contains(k) || *k == SHOW_MESSAGE))
        })
        .map(|(q, _)| *q)
        .collect();
    let scripts: BTreeSet<FormId> = data
        .scripts
        .iter()
        .filter(|(_, &u)| calls(data, u).contains_key(&SET_STAGE) && quests_named(data, u).iter().any(|q| quests.contains(q)))
        .map(|(s, _)| *s)
        .collect();
    let doctors: BTreeSet<FormId> = data.form_script.iter().filter(|(_, s)| scripts.contains(s)).map(|(b, _)| *b).collect();
    let lines = data
        .infos
        .iter()
        .filter(|(_, d)| {
            let units: Vec<UnitId> = d.begin.into_iter().chain(d.end).collect();
            if units.is_empty() {
                return false;
            }
            let mut n: BTreeMap<u16, u64> = BTreeMap::new();
            let mut named = Vec::new();
            for &u in &units {
                n.extend(calls(data, u));
                named.extend(quests_named(data, u));
            }
            // Doctor Usanagi's heal lines hold the controls and start a quest that is a timer
            // alone, which gives them back (ImplantTimerQuest: no stage, no objective)
            // [observed: FalloutNV.esm INFO 0x0014CCB9, 0x0014CCBB, 0x0014CCC0].
            let only = n.keys().all(|k| [SET_STAGE, SET_AV, REMOVE_ITEM, START_QUEST, DISABLE_CONTROLS].contains(k));
            let timer = |q: &FormId| data.quests.get(q).is_some_and(|d| d.stages.is_empty() && d.objectives.is_empty());
            let named_ok = named.iter().all(|q| quests.contains(q) || timer(q));
            let stage = n.contains_key(&SET_STAGE) && !named.is_empty();
            let doctor = n.contains_key(&SET_AV) && crate::coverage::line_actor(data, d).is_some_and(|a| doctors.contains(&a));
            only && named_ok && (stage || doctor)
        })
        .map(|(i, _)| *i)
        .collect();
    let mut cures: Vec<Cure> = Vec::new();
    for u in quests.iter().filter_map(|q| data.quests.get(q)).flat_map(|d| d.stages.values().flatten()).filter_map(|e| e.unit) {
        cures.extend(cure(data, u).filter(|c| !cures.contains(c)));
    }
    Services { quests, scripts, doctors, lines, cures }
}

/// The actor a line belongs to (`crate::coverage::line_actor`): its fixed speaker, else
/// its own GetIsID condition's.
pub fn line_speaker(data: &GameData, info: &crate::data::InfoDef) -> Option<FormId> {
    crate::coverage::line_actor(data, info)
}

impl Game<'_> {
    /// The doctors of the load order ([`services`]), found once.
    pub fn online_services(&self) -> &Services {
        self.doctor_services.get_or_init(|| services(self.data))
    }

    /// An online server's player's game, before a talk's choices are listed: the flag by which
    /// the doctors offer the addiction cure says whether this player has one of the addictions
    /// it removes. The quest whose script keeps it (Generic, SCPT 0x00032DF1) is a master's and
    /// runs in no such game, so the flag stayed 0 and no doctor offered the cure.
    pub(crate) fn note_addictions(&mut self) {
        if !(self.is_remote_client && self.online_services) {
            return;
        }
        let me = FormId::PLAYER_REF;
        self.sync_actor_effects(me);
        let flags: Vec<((FormId, u16), bool)> =
            self.online_services().cures.iter().map(|c| (c.flag, self.effects.iter().any(|e| e.target == me && c.spells.contains(&e.source)))).collect();
        let mut all: BTreeMap<(FormId, u16), bool> = BTreeMap::new();
        for (f, on) in flags {
            *all.entry(f).or_default() |= on;
        }
        for ((quest, index), on) in all {
            let script = self.data.quests.get(&quest).and_then(|q| q.script);
            self.store(InstKey::Quest { quest }, script, index, Value::Num(f64::from(u8::from(on))), "a doctor's cure", false);
        }
    }

    /// Run a dialogue line's result script `unit`, said by `actor`. In an online guest's
    /// game it is the guest's own doing (`Game::guest_service`), and a doctor's script it
    /// sets going runs here ([`Game::guest_own_refs`]).
    ///
    /// On an online server's player a line that buys a care is noted, and the care too when
    /// the line's own script gives it (module notes).
    pub fn run_info_result(&mut self, actor: FormId, info: FormId, unit: UnitId, quest: Option<FormId>) {
        let guest = self.is_remote_client;
        if guest {
            self.guest_service += 1;
        }
        if guest && self.online_services {
            let heals = calls(self.data, unit).contains_key(&RESET_HEALTH);
            if heals || self.online_services().lines.contains(&info) {
                self.care_line = Some((actor, info));
            }
            if heals {
                self.cares.push(Care { doctor: actor, line: info, stage: None });
            }
        }
        self.run_result(unit, crate::game::RunCtx { self_ref: Some(actor), action_ref: None, quest });
        if guest {
            self.guest_service -= 1;
            let script = self.ref_script(actor);
            if script.is_some_and(|s| self.online_services().scripts.contains(&s)) && !self.guest_own_refs.contains_key(&actor) {
                tracing::info!("online: this guest's line set {}'s doctor script going: it runs here for {DOCTOR_RUN} s", self.data.name(actor));
                self.guest_own_refs.insert(actor, DOCTOR_RUN);
            }
        }
    }

    /// A guest's: the references of [`Game::guest_own_refs`] whose scripts run this frame,
    /// their time counted down by `dt` (gone when it runs out).
    pub(crate) fn guest_own_refs_due(&mut self, dt: f64) -> Vec<FormId> {
        if !self.is_remote_client {
            self.guest_own_refs.clear();
            return Vec::new();
        }
        // One whose list of choices is open waits for the answer (a lift's floors,
        // `crate::online::trips`).
        let mut own = std::mem::take(&mut self.guest_own_refs);
        own.retain(|&r, left| {
            if !self.box_waits_for(r) {
                *left -= dt as f32;
            }
            *left > 0.0
        });
        self.guest_own_refs = own;
        self.guest_own_refs.keys().copied().filter(|&r| self.present(r)).collect()
    }

    /// A stage of a doctor quest ran in this game, an online server's player's: a care to
    /// tell the server, when a line bought it (module notes).
    pub(crate) fn note_care_stage(&mut self, quest: FormId, stage: i32) {
        if !(self.is_remote_client && self.online_services && self.guest_service > 0) {
            return;
        }
        if let Some((doctor, line)) = self.care_line.filter(|_| self.online_services().quests.contains(&quest)) {
            self.cares.push(Care { doctor, line, stage: Some((quest, stage)) });
        }
    }

    /// The cares this player was given since the last call, for the engine to tell the server.
    pub fn take_cares(&mut self) -> Vec<Care> {
        std::mem::take(&mut self.cares)
    }

    /// The units of a line's result scripts.
    fn line_units(&self, line: FormId) -> Vec<UnitId> {
        self.data.infos.get(&line).map(|d| d.begin.into_iter().chain(d.end).collect()).unwrap_or_default()
    }

    /// The caps `line` takes: the sum of its scripts' plain `RemoveItem Caps001 n`; the least
    /// of them when they stand under conditions alone; 0 when it takes none.
    pub fn care_price(&self, line: FormId) -> i32 {
        let (mut plain, mut under): (i32, Option<i32>) = (0, None);
        for u in self.line_units(line) {
            let c = self.data.unit(u);
            let takes = |s: &Stmt| -> Option<i32> {
                let Stmt::Call { call } = s else { return None };
                let item = match call.args.first() {
                    Some(Arg::Ref(r)) => c.unit.slot(*r),
                    _ => None,
                };
                if call.opcode != REMOVE_ITEM || !matches!(item, Some(RefSlot::Form(f)) if FormId(f) == CAPS) {
                    return None;
                }
                // A count that is not a number (a variable) is a cap at least.
                Some(match call.args.get(1) {
                    Some(Arg::Int(n)) => (*n).max(0),
                    Some(Arg::Float(n)) => *n as i32,
                    _ => 1,
                })
            };
            plain = c.program.top.iter().filter_map(takes).fold(plain, i32::saturating_add);
            c.program.walk(&mut |s| {
                if let Some(n) = takes(s) {
                    under = Some(under.map_or(n, |m| m.min(n)));
                }
            });
        }
        if plain > 0 { plain } else { under.unwrap_or(0) }
    }

    /// Why `care` is none `player` (a stand-in) can have been given, if so: the doctor is
    /// there, alive and near, the line is one it says, and the care is that line's.
    fn care_refused(&self, player: FormId, care: Care) -> Option<String> {
        let Care { doctor, line, stage } = care;
        let data = self.data;
        let Some(def) = data.infos.get(&line) else { return Some(format!("{line} is no line")) };
        if self.is_dead(player) || self.is_dead(doctor) {
            return Some("one of them is dead".into());
        }
        match crate::nvse_showoff5::distance_in(&self.world, player, doctor) {
            Some(d) if d <= CARE_REACH => {}
            Some(d) => return Some(format!("{d:.0} units from {doctor}, more than {CARE_REACH}")),
            None => return Some(format!("not in {doctor}'s space")),
        }
        let base = crate::functions::base_of(self, doctor).unwrap_or(doctor);
        let mut speakers: Vec<FormId> = def.speaker.into_iter().collect();
        for c in def.conditions.iter().filter(|c| c.function == GET_IS_ID) {
            if let Some(fnv_script::vm::ArgValue::Value(fnv_script::vm::Value::Ref(r))) = c.params.first() {
                speakers.push(FormId(*r));
            }
        }
        let services = self.online_services();
        if !speakers.is_empty() && !speakers.contains(&base) && !services.doctors.contains(&base) {
            return Some(format!("{} does not say {line}", data.name(base)));
        }
        let units = self.line_units(line);
        match stage {
            None if units.iter().any(|&u| calls(data, u).contains_key(&RESET_HEALTH)) => None,
            None => Some(format!("{line} heals nobody itself")),
            Some((quest, stage)) => {
                if !services.lines.contains(&line) || !services.quests.contains(&quest) {
                    return Some(format!("{line} buys nothing of {quest}"));
                }
                if !data.quests.get(&quest).is_some_and(|q| q.stages.contains_key(&stage)) {
                    return Some(format!("{quest} has no stage {stage}"));
                }
                let by_script = self.ref_script(doctor).filter(|s| services.scripts.contains(s)).and_then(|s| data.scripts.get(&s).copied());
                let named = units.into_iter().chain(by_script).any(|u| quests_named(data, u).contains(&quest));
                (!named).then(|| format!("neither {line} nor {}'s script names {quest}", data.name(base)))
            }
        }
    }

    /// An online server's: `player`, a stand-in, is given `care` as its own game gave it
    /// (module notes); `Err` why not, nothing changed.
    pub fn give_care(&mut self, player: FormId, care: Care) -> Result<(), String> {
        if let Some(why) = self.care_refused(player, care) {
            return Err(why);
        }
        let Some((quest, stage)) = care.stage else {
            crate::functions::actor::make_whole(self, player);
            return Ok(());
        };
        let entries = self.data.quests.get(&quest).and_then(|q| q.stages.get(&stage)).cloned().unwrap_or_default();
        // The stage's message is the player's own game's to show: a box of the server's stays.
        let shown = self.message_box.take();
        self.with_subject(player, |g| {
            let who = Some(FormId::PLAYER_REF);
            let pass: Vec<bool> = entries.iter().map(|e| g.conditions_pass(&e.conditions, who, who, &format!("QUST {quest} stage {stage}"))).collect();
            for (e, _) in entries.iter().zip(pass).filter(|(_, p)| *p) {
                if let Some(u) = e.unit {
                    g.run_result(u, crate::game::RunCtx { quest: Some(quest), ..Default::default() });
                }
            }
        });
        self.message_box = shown;
        Ok(())
    }
}
