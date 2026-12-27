//! Conversations an online server runs for its players (private fork,
//! docs/design/online-server.md §5.1, phase P5b, D11).
//!
//! - **Which**: on a client of an online server (`Game::online_services`), a talk with an
//!   actor whose base form is not of the official masters (the server's own content,
//!   where its personal quests are), or with an actor that has a line of a quest that is
//!   not a master's: the line's speaker or a `GetIsID` in its or its quest's conditions
//!   (a daily given by a master's NPC, [`Game::talks_on_server`]), or one the server says
//!   it has lines for that no plugin holds ([`Game::online_talkers`], `crate::served_talk`). The masters' vendors and
//!   doctors are still talked to in the player's own game, where their barter and
//!   services work on the player's own inventory [design: until the server holds the
//!   inventories, P7].
//! - **Client**: opening such a talk queues [`TalkOut::Start`] instead
//!   (`Game::open_dialogue`); the engine sends it. The server's view of the conversation
//!   comes back as a [`Conversation`] and is shown as the game's own
//!   ([`Game::apply_remote_talk`]) while [`Game::remote_talk`] holds: it does not run
//!   here (`Game::update_dialogue` leaves it alone), and the player's choice, leave and
//!   click through a line are queued ([`TalkOut::Choose`], [`TalkOut::Leave`],
//!   [`TalkOut::Skip`]) for the server. A click names what it cuts short, so one that
//!   comes after the server went on by itself cuts nothing (§26.268).
//! - **Trade and services** (§26.230): a master's vendor or doctor keeps them when the
//!   server runs its talk. The client puts the actor's own trading lines
//!   ([`Game::guest_lines`], from its masters' greeting) into the server's list, before its
//!   Goodbye; a server's row whose line opens a barter, Caravan, repair or recipe menu, or
//!   is a masters' trading line, is said here too: such a menu is this player's screen, and
//!   the server has none. Picking one leaves the server's conversation and goes on in this
//!   game ([`Game::choose_here`]), as with a vendor the server has no lines for.
//!   A merchant without such a line, one of the server's own plugins too, gets the entry of
//!   `crate::online::traders`.
//! - **One conversation at a time**: a view that comes while this game runs another
//!   conversation is not shown, and the server is told the player left.
//! - **Server**: the engine runs each player's request with that player as the subject
//!   (`crate::personal`), and sends [`Game::talk_view`] to the player when it changed.
//!
//! Not yet: the actor's OnActivate is not run for a talk started this way (the talk
//! starts at once on the server); the response's voice and subtitle on the client come
//! from the view's line. Log: `remote talk: …`.

use crate::dialogue::{Choice, Conversation};
use crate::served_talk::Texts;
use crate::Game;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};

/// How far from the player's actor (units) an actor may be for the server to start a talk
/// with it: the activation distance with a margin for the delay [design].
pub const REACH: f64 = 600.0;

/// What a client asks the server to do with its conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TalkOut {
    Start(FormId),
    Choose(usize),
    Leave,
    /// What is being said is cut short: response `response` of the conversation's line
    /// number `lines` ([`Conversation::lines`]).
    Skip { lines: u32, response: u8 },
}

/// A conversation as the server sends it to its player: with the words of the lines and
/// topics the player's own data does not have (`crate::served_talk`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TalkView {
    #[serde(flatten)]
    pub talk: Conversation,
    #[serde(default, skip_serializing_if = "Texts::is_empty")]
    pub texts: Texts,
}

/// The list shown for a server's view that offers choices (module notes).
#[derive(Debug, Clone)]
pub struct ShownList {
    /// The view it was made for: the actor, the lines said, the server's choices.
    actor: FormId,
    lines: u32,
    served: Vec<Choice>,
    /// What is shown.
    choices: Vec<Choice>,
    /// Each shown entry's index in the server's list; `None`: said in this game.
    pub(crate) rows: Vec<Option<usize>>,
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
        !self.story_plugins.contains(&((base.0 >> 24) as u8)) || self.server_talkers().contains(&base) || self.online_talkers.contains(&base)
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
    pub fn apply_remote_talk(&mut self, view: Option<TalkView>) {
        match view {
            Some(_) if self.remote_talk_left => {}
            Some(TalkView { talk: c, texts }) => {
                // This game runs a conversation of its own: one at a time (module notes).
                if !self.remote_talk && self.dialogue.is_some() {
                    tracing::info!("remote talk: another conversation runs here; the server's with {} is left", self.data.name(c.actor));
                    self.remote_talk_out.push(TalkOut::Leave);
                    self.remote_talk_left = true;
                    return;
                }
                self.hear_served(texts);
                let c = self.with_own_services(c);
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
                self.remote_talk_list = None;
                self.dialogue = None;
                self.forget_served();
            }
        }
    }

    /// The server's view `c` with the lines said in this game in its list (module notes).
    fn with_own_services(&mut self, mut c: Conversation) -> Conversation {
        if !self.is_remote_client || c.choices.is_empty() {
            self.remote_talk_list = None;
            return c;
        }
        // The same list again (the server sends an open one each second): as it was made.
        if let Some(l) = self.remote_talk_list.as_ref().filter(|l| l.actor == c.actor && l.lines == c.lines && l.served == c.choices) {
            c.choices = l.choices.clone();
            return c;
        }
        let served = std::mem::take(&mut c.choices);
        let data = self.data;
        let mut rows: Vec<(Option<usize>, Choice)> = served
            .iter()
            .enumerate()
            .map(|(i, ch)| {
                let here = data.infos.get(&ch.info).is_some_and(|d| crate::online::character::opens_service_menu(data, d) || (self.masters_line(d) && self.guest_lines().contains(&ch.info)));
                ((!here).then_some(i), ch.clone())
            })
            .collect();
        // Beside the greeting's list and the topic list, not inside a quest's question.
        if c.topic_list || c.lines <= 1 {
            let mut own = self.own_services(c.actor);
            own.retain(|o| !rows.iter().any(|(_, r)| r.topic == o.topic || r.info == o.info));
            // A merchant's own entry only where no other line trades (`crate::online::traders`).
            own.retain(|o| o.info != crate::online::traders::TRADE_LINE);
            let listed: Vec<Choice> = rows.iter().map(|(_, r)| r.clone()).chain(own.iter().cloned()).collect();
            own.extend(self.merchant_trade_choice(c.actor, &listed));
            if !own.is_empty() {
                tracing::info!("remote talk: {} trading lines of {} listed beside the server's", own.len(), data.name(c.actor));
            }
            let last = rows.last().is_some_and(|(_, r)| r.goodbye || Some(r.topic) == data.goodbye);
            let at = rows.len() - usize::from(last);
            rows.splice(at..at, own.into_iter().map(|o| (None, o)));
        }
        let (rows, choices): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        c.choices = choices.clone();
        self.remote_talk_list = Some(ShownList { actor: c.actor, lines: c.lines, served, choices, rows });
        c
    }

    /// Whether line `d` is of an official master's quest.
    fn masters_line(&self, d: &crate::data::InfoDef) -> bool {
        d.quest.is_none_or(|q| self.story_plugins.contains(&((q.0 >> 24) as u8)))
    }

    /// The trading and service lines `actor`, a master's, offers after the greeting the
    /// masters give it (`Game::guest_opening`, the server's own greetings left out).
    fn own_services(&mut self, actor: FormId) -> Vec<Choice> {
        let data = self.data;
        let base = crate::functions::base_of(self, actor).unwrap_or(actor);
        let Some(greeting) = data.greeting.filter(|_| self.story_plugins.contains(&((base.0 >> 24) as u8))) else { return Vec::new() };
        let said = data.lines_tried(greeting).iter().copied().find(|&i| data.infos.get(&i).is_some_and(|d| self.masters_line(d)) && self.can_say(actor, Some(FormId::PLAYER_REF), i));
        let none = crate::data::InfoDef::default();
        let def = said.and_then(|i| data.infos.get(&i)).filter(|d| !d.choices.is_empty()).unwrap_or(&none);
        let mut out = self.build_choices(actor, greeting, def);
        let lines = self.guest_lines();
        out.retain(|c| lines.contains(&c.info) && data.infos.get(&c.info).is_some_and(|d| self.masters_line(d)));
        out
    }

    /// The player picked entry `index` of the list shown, a line said in this game: the
    /// server's conversation is left and the actor goes on here (module notes).
    pub(crate) fn choose_here(&mut self, index: usize, topic: FormId) -> Result<FormId, String> {
        let c = self.dialogue.take().ok_or("no conversation is running")?;
        let choice = c.choices.get(index).cloned().ok_or("no such choice")?;
        tracing::info!("remote talk: {} is said in this game; the server's conversation is left", choice.info);
        self.remote_talk_out.push(TalkOut::Leave);
        self.apply_remote_talk(None);
        self.remote_talk_left = true;
        self.dialogue_serial = self.dialogue_serial.wrapping_add(1);
        self.dialogue = Some(Conversation { line: None, choices: vec![choice], topic_list: true, then: None, ending: false, ..c });
        self.emit(crate::trace::EventKind::DialogueStarted { actor: c.actor, topic });
        self.choose(0)
    }

    /// The server's view of `player`'s conversation, to send to it.
    pub fn talk_view(&self, player: FormId) -> Option<TalkView> {
        self.conversation_of(player).map(|c| TalkView { talk: c.clone(), texts: self.served_texts(c) })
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
                // A merchant from as far as it trades (`crate::online::traders`).
                Some(d) if d <= crate::online::traders::MERCHANT_REACH && self.online_merchant(actor) => {}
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
            TalkOut::Skip { lines, response } => {
                // Said to its end meanwhile: what comes after it is not cut.
                let now = g.dialogue.as_ref().and_then(|c| Some((c.lines, c.line.as_ref()?.response)));
                if now == Some((lines, usize::from(response))) {
                    g.skip_response();
                }
                Ok(())
            }
        })
    }
}
