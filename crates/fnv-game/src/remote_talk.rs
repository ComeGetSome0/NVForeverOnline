//! Conversations an online server runs for its players (private fork,
//! docs/design/online-server.md §5.1, phase P5b, D11).
//!
//! - **Which**: on a client of an online server (`Game::online_services`), a talk with an
//!   actor whose base form is not of the official masters (the server's own content,
//!   where its personal quests are: [`Game::talks_on_server`]). The masters' vendors and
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
        // Test aid `NVF_PLAY_TEST_REMOTE_TALK` (nvforever `coop.rs`): every talk.
        if self.remote_talk_all {
            return true;
        }
        let base = crate::functions::base_of(self, actor).unwrap_or(actor);
        !self.story_plugins.contains(&((base.0 >> 24) as u8))
    }

    /// The client's requests since the last call, for the engine to send.
    pub fn take_remote_talk(&mut self) -> Vec<TalkOut> {
        std::mem::take(&mut self.remote_talk_out)
    }

    /// Show the server's view of this player's conversation; `None` ends it here.
    pub fn apply_remote_talk(&mut self, view: Option<Conversation>) {
        match view {
            Some(c) => {
                if !self.remote_talk {
                    tracing::info!("remote talk: the server's conversation with {} is shown here", self.data.name(c.actor));
                }
                self.dialogue = Some(c);
                self.remote_talk = true;
                self.dialogue_serial = self.dialogue_serial.wrapping_add(1);
            }
            None => {
                if self.remote_talk {
                    tracing::info!("remote talk: the server's conversation ended");
                }
                self.remote_talk = false;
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
