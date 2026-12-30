//! Subjects and personal quests on an online server (private fork,
//! docs/design/online-server.md §5.1, §6.2, phase P5b; the owner chose the server-side
//! way, D11).
//!
//! - **The subject** ([`Game::subject`]) is the player a script runs for. While it is
//!   set, a script's `player` (reference `0x14`) means the subject's actor. Every load of
//!   a script's reference list comes through one place, `Exec::ref_value` in
//!   `crate::game` (an expression, a calling reference, an argument, an extender
//!   expression) [observed 2026-11-26: `fnv_script::vm` reads `Token::Ref`, a call's
//!   reference, `Arg::Ref` and `XExpr::Ref` there], and maps `0x14` there.
//! - **A personal quest** ([`Game::personal_quests`]) has one copy per player: its
//!   [`QuestState`] (stages, objectives, completion) and its script's variables (the
//!   quest's [`Instance`]). [`Game::with_subject`] puts that player's copies in the
//!   game's own tables for the time of the call and takes them back after, so every
//!   function that reads or writes quest state (GetStage, SetStage, the Pip-Boy's lists,
//!   the quest's own script) works on the subject's copy unchanged [design: one swap
//!   instead of a subject check in each of the about 100 places that read `Game::quests`,
//!   counted 2026-11-26].
//! - Each frame a personal quest's script runs once for each player whose copy runs
//!   ([`Game::personal_owners`]), with that player as the subject (`Game::tick`).
//!
//! Not yet: a conversation's result scripts and an activation's OnActivate with the
//! player as the subject (they run in the player's own game today), the player's state
//! that `0x14` stands for beside the quests (XP, perks, karma: `Game::player`), and
//! keeping the copies in the server's database (§16). Log: `personal: …`.

use crate::game::{InstKey, Instance};
use crate::quest::QuestState;
use crate::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// One player's conversation: [`Game::dialogue`] and [`Game::talking_through`] while it is
/// not the subject.
#[derive(Debug, Clone, Default)]
pub struct Talk {
    pub dialogue: Option<crate::dialogue::Conversation>,
    pub talking_through: Option<(FormId, FormId)>,
}

/// One player's copy of a personal quest.
#[derive(Debug, Clone, Default)]
pub struct PersonalCopy {
    pub state: QuestState,
    pub script: Option<Instance>,
}

impl Game<'_> {
    /// Mark `quest` personal: each player gets a copy of its own (module notes). The
    /// shared copy is left as it is and no longer runs.
    pub fn set_personal(&mut self, quest: FormId) {
        if self.personal_quests.insert(quest) {
            tracing::info!("personal: quest {quest} {} is personal: one copy per player", self.data.quests.get(&quest).and_then(|d| d.edid.clone()).unwrap_or_default());
        }
    }

    /// The key a player's copies are kept by: its name, so a player that leaves and comes
    /// back with a new actor finds its copies (the review of 2026-11-27); else its actor.
    pub fn personal_key(&self, player: FormId) -> String {
        self.online_actors.get(&player).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| format!("{player}"))
    }

    /// The players here with a personal quest running, in order.
    pub fn personal_owners(&self) -> Vec<FormId> {
        self.online_actors.keys().copied().filter(|&p| self.personal_state.get(&self.personal_key(p)).is_some_and(|m| m.values().any(|c| c.state.running))).collect()
    }

    /// The players with a conversation of their own open, in order.
    pub fn personal_talkers(&self) -> Vec<FormId> {
        self.personal_talk.iter().filter(|(_, t)| t.dialogue.is_some()).map(|(p, _)| *p).collect()
    }

    /// `player`'s own conversation, if one is open.
    pub fn conversation_of(&self, player: FormId) -> Option<&crate::dialogue::Conversation> {
        if self.subject == Some(player) {
            return self.dialogue.as_ref();
        }
        self.personal_talk.get(&player).and_then(|t| t.dialogue.as_ref())
    }

    /// `player`'s copy of personal quest `quest`, if it has one.
    pub fn personal_copy(&self, player: FormId, quest: FormId) -> Option<&PersonalCopy> {
        self.personal_state.get(&self.personal_key(player)).and_then(|m| m.get(&quest))
    }

    /// Run `f` with `player` as the subject: `0x14` is its actor and every personal
    /// quest is its copy (module notes). Nested calls for the same player run as one.
    pub fn with_subject<R>(&mut self, player: FormId, f: impl FnOnce(&mut Self) -> R) -> R {
        if self.subject == Some(player) {
            return f(self);
        }
        let outer = self.subject.take();
        if let Some(o) = outer {
            self.put_back(o);
        }
        self.take_out(player);
        self.subject = Some(player);
        let r = f(self);
        self.subject = None;
        self.put_back(player);
        if let Some(o) = outer {
            self.take_out(o);
            self.subject = Some(o);
        }
        r
    }

    /// The subject's actor for a reference a script names: `0x14` while a subject is
    /// set, else the reference itself; on a server with no player of its own
    /// ([`Game::no_player`]) `0x14` with no subject names nobody (the empty reference: a
    /// call on it is skipped), counted in [`Game::player_named_nobody`].
    pub fn as_subject(&self, r: FormId) -> FormId {
        match self.subject {
            Some(s) if r == FormId::PLAYER_REF => s,
            None if r == FormId::PLAYER_REF && self.no_player => {
                self.player_named_nobody.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                FormId(0)
            }
            _ => r,
        }
    }

    /// The action reference as a script reads it: a block run for a subject is given
    /// `0x14` (its `OnTriggerEnter player` takes that), and the script's own `player` is
    /// the subject's actor ([`Game::as_subject`]), so the two are one only as that actor. A
    /// bear trap asks `IsActionRef player` before its box and keeps `GetActionRef` as the
    /// one its teeth hurt [observed: SCPT 0x0002CBA1; online-server.md §26.308].
    pub(crate) fn who_acts(&self, action_ref: Option<FormId>) -> Option<FormId> {
        match self.subject {
            Some(s) if action_ref == Some(FormId::PLAYER_REF) => Some(s),
            _ => action_ref,
        }
    }

    /// Put `player`'s copies into the game's tables, keeping the shared ones aside.
    fn take_out(&mut self, player: FormId) {
        let quests: Vec<FormId> = self.personal_quests.iter().copied().collect();
        let key = self.personal_key(player);
        let mine = self.personal_state.entry(key).or_default();
        let mut aside = BTreeMap::new();
        for q in quests {
            let copy = mine.remove(&q).unwrap_or_default();
            let key = InstKey::Quest { quest: q };
            let shared_state = self.quests.remove(&q).unwrap_or_default();
            let shared_script = self.instances.remove(&key);
            self.quests.insert(q, copy.state);
            if let Some(i) = copy.script {
                self.instances.insert(key, i);
            }
            aside.insert(q, PersonalCopy { state: shared_state, script: shared_script });
        }
        self.personal_aside = aside;
        // Its conversation in, the game's own aside.
        let mine = self.personal_talk.remove(&player).unwrap_or_default();
        let shared = Talk { dialogue: self.dialogue.take(), talking_through: self.talking_through.take() };
        self.dialogue = mine.dialogue;
        self.talking_through = mine.talking_through;
        self.personal_talk_aside = shared;
    }

    /// Take `player`'s copies back out of the game's tables and restore the shared ones.
    fn put_back(&mut self, player: FormId) {
        let shared = std::mem::take(&mut self.personal_talk_aside);
        let mine = Talk { dialogue: self.dialogue.take(), talking_through: self.talking_through.take() };
        if mine.dialogue.is_some() {
            self.personal_talk.insert(player, mine);
        }
        self.dialogue = shared.dialogue;
        self.talking_through = shared.talking_through;
        let aside = std::mem::take(&mut self.personal_aside);
        let key = self.personal_key(player);
        let mine = self.personal_state.entry(key).or_default();
        for (q, shared) in aside {
            let key = InstKey::Quest { quest: q };
            let state = self.quests.remove(&q).unwrap_or_default();
            let script = self.instances.remove(&key);
            mine.insert(q, PersonalCopy { state, script });
            self.quests.insert(q, shared.state);
            if let Some(i) = shared.script {
                self.instances.insert(key, i);
            }
        }
    }
}
