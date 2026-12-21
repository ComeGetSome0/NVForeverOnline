//! Conversations an online server runs for its players (private fork,
//! docs/design/online-server.md §5.1, phase P5b, D11).
//!
//! - **Which**: on a client of an online server (`Game::online_services`), a talk with an
//!   actor whose base form is not of the official masters (the server's own content,
//!   where its personal quests are), or with an actor that has a line of a quest that is
//!   not a master's: the line's speaker or a `GetIsID` in its or its quest's conditions
//!   (a daily given by a master's NPC, [`Game::talks_on_server`]). The masters' vendors and
//!   doctors are still talked to in the player's own game, where their barter and
//!   services work on the player's own inventory [design: until the server holds the
//!   inventories, P7].
//! - **Client**: opening such a talk queues [`TalkOut::Start`] instead
//!   (`Game::open_dialogue`); the engine sends it. The server's view of the conversation
//!   comes back as a [`Conversation`] and is shown as the game's own
//!   ([`Game::apply_remote_talk`]) while [`Game::remote_talk`] holds: it does not run
//!   here (`Game::update_dialogue` leaves it alone), and the player's choice and leave
//!   are queued ([`TalkOut::Choose`], [`TalkOut::Leave`]) for the server.
//! - **Server**: the engine runs each player's request with that player as the subject
//!   (`crate::personal`), and sends [`Game::talk_view`] to the player when it changed.
//!
//! Not yet: the actor's OnActivate is not run for a talk started this way (the talk
//! starts at once on the server); the response's voice and subtitle on the client come
//! from the view's line. Log: `remote talk: …`.

use crate::dialogue::Conversation;
use crate::Game;
use fnv_sim::FormId;

/// How far from the player's actor (units) an actor may be for the server to start a talk
/// with it: the activation distance with a margin for the delay [design].
pub const REACH: f64 = 600.0;

/// What a client asks the server to do with its conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TalkOut {
    Start(FormId),
    Choose(usize),
    Leave,
}

impl Game<'_> {
    /// Whether a talk with `actor` is run by the online server this game is a client of
    /// (module notes).
    pub fn talks_on_server(&self, actor: FormId) -> bool {
        if !self.online_services {
            return false;
        }
        // Test aid `NVF_PLAY_TEST_REMOTE_TALK` (nvforever `online.rs`): every talk.
        if self.remote_talk_all {
            return true;
        }
        let base = crate::functions::base_of(self, actor).unwrap_or(actor);
        !self.story_plugins.contains(&((base.0 >> 24) as u8)) || self.server_talkers().contains(&base)
    }

    /// The actors with a line of a quest that is not a master's (module notes), found once.
    pub fn server_talkers(&self) -> &std::collections::BTreeSet<FormId> {
        self.server_talkers.get_or_init(|| {
            /// `GetIsID` (condition function index) [observed: functions.json, 72].
            const GET_IS_ID: u16 = 72;
            let data = self.data;
            let story = &self.story_plugins;
            let named = |conds: &[crate::cond::Condition], out: &mut std::collections::BTreeSet<FormId>| {
                for c in conds.iter().filter(|c| c.function == GET_IS_ID) {
                    if let Some(fnv_script::vm::ArgValue::Value(fnv_script::vm::Value::Ref(r))) = c.params.first() {
                        out.insert(FormId(*r));
                    }
                }
            };
            let mut out = std::collections::BTreeSet::new();
            for d in data.infos.values() {
                let Some(q) = d.quest.filter(|q| !story.contains(&((q.0 >> 24) as u8))) else { continue };
                out.extend(d.speaker);
                named(&d.conditions, &mut out);
                if let Some(qd) = data.quests.get(&q) {
                    named(&qd.conditions, &mut out);
                }
            }
            tracing::info!("remote talk: {} actors have lines of quests that are not the masters'", out.len());
            out
        })
    }

    /// The client's requests since the last call, for the engine to send.
    pub fn take_remote_talk(&mut self) -> Vec<TalkOut> {
        std::mem::take(&mut self.remote_talk_out)
    }

    /// Show the server's view of this player's conversation; `None` ends it here. A view
    /// after this player left is not shown, nor counted as a new list (the dialogue
    /// menu's stamp, `dialogue_serial`) unless what it says or offers changed.
    ///
    /// Tab leaves it at any list ([`Conversation::topic_list`]), with a Goodbye or without.
    pub fn apply_remote_talk(&mut self, view: Option<Conversation>) {
        match view {
            Some(_) if self.remote_talk_left => {}
            Some(c) => {
                let c = Conversation { topic_list: true, ..c };
                if !self.remote_talk {
                    tracing::info!("remote talk: the server's conversation with {} is shown here", self.data.name(c.actor));
                }
                let said = |c: &Conversation| (c.actor, c.line.as_ref().map(|l| (l.info, l.response)), c.choices.clone(), c.lines);
                if self.dialogue.as_ref().map(said) != Some(said(&c)) {
                    self.dialogue_serial = self.dialogue_serial.wrapping_add(1);
                }
                self.dialogue = Some(c);
                self.remote_talk = true;
            }
            None => {
                if self.remote_talk {
                    tracing::info!("remote talk: the server's conversation ended");
                }
                self.remote_talk = false;
                self.remote_talk_left = false;
                self.dialogue = None;
            }
        }
    }

    /// The server's view of `player`'s conversation, to send to it.
    pub fn talk_view(&self, player: FormId) -> Option<Conversation> {
        self.conversation_of(player).cloned()
    }

    /// Run a client's request on the server, with its player as the subject.
    pub fn run_remote_talk(&mut self, player: FormId, what: TalkOut) -> Result<(), String> {
        if !self.online_server {
            return Err("not an online server".into());
        }
        // The actor must be in reach of the player's actor [design: the review of
        // 2026-11-27; a client could ask for any actor loaded].
        if let TalkOut::Start(actor) = what {
            match crate::nvse_showoff5::distance_between(self, player, actor) {
                Some(d) if d <= REACH => {}
                Some(d) => return Err(format!("{} is {d:.0} units away, more than {REACH}", self.data.name(actor))),
                None => {
                    let at = |r: FormId| self.world.peek(r).map(|s| (s.cell, s.pos)).or_else(|| self.world.placed.get(r).map(|p| (p.cell, p.pos)));
                    return Err(format!("{} is not in the player's space (player {:?}, actor {:?})", self.data.name(actor), at(player), at(actor)));
                }
            }
        }
        self.with_subject(player, |g| match what {
            TalkOut::Start(actor) => g.start_dialogue(actor, None).map(|_| ()),
            TalkOut::Choose(i) => g.choose(i).map(|_| ()),
            TalkOut::Leave => {
                g.end_dialogue();
                Ok(())
            }
        })
    }
}
