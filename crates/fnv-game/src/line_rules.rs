//! An online server's rules for dialogue topics that its Lua scripts set (private fork,
//! docs/design/online-server.md §26.203): a topic of the server's plugin stays an ordinary
//! GECK topic (its lines, their conditions and result scripts); what a GECK condition
//! cannot ask, a script's own state, is a rule by the topic's Editor ID
//! (`nvf.dialogue.gate`), and a script may hear a topic chosen (`nvf.dialogue.on`).
//!
//! - **Gated**: a topic in the list a player chooses from (`Game::offer`, behind
//!   [`crate::Game::build_choices`])
//!   is offered to a player only while the server holds it open for that player
//!   ([`LineRules::open`], which the server fills from the scripts' answers while the
//!   player talks). The topic's own conditions hold as before: the gate only takes away.
//!   With no player as the subject (`crate::personal`) a gated topic is not offered.
//!   A list already offered loses a topic shut since ([`crate::Game::drop_shut_choices`],
//!   which the server calls after each asking), and a shut topic picked from a list the
//!   server has not cleaned yet is refused (`Game::choose`). A topic opened since is in
//!   the next list built, not put into the one on show.
//! - **Heard**: a choice of a heard topic is noted ([`LineRules::chosen`]) for the server
//!   to tell the scripts.
//!
//! No game data: topics, players and actors are form ids.

use fnv_sim::FormId;
use std::collections::BTreeSet;

/// A heard topic a player chose: the player (the subject, if any), the actor spoken with
/// and the topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub player: Option<FormId>,
    pub actor: FormId,
    pub topic: FormId,
}

/// The rules and what the server noted (module notes).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LineRules {
    /// The topics some script gates, and those some script hears.
    pub gated: BTreeSet<FormId>,
    pub heard: BTreeSet<FormId>,
    /// (player, topic): the gated topics held open for a player now.
    pub open: BTreeSet<(FormId, FormId)>,
    /// The heard topics chosen since the server last took them.
    pub chosen: Vec<Chosen>,
}

/// The most choices kept for the server (it takes them every frame).
const CHOSEN_MAX: usize = 256;

impl crate::Game<'_> {
    /// Whether `topic` is gated and not open for the subject (module notes).
    pub(crate) fn topic_shut(&self, topic: FormId) -> bool {
        self.line_rules.as_ref().is_some_and(|r| r.gated.contains(&topic) && !self.subject.is_some_and(|p| r.open.contains(&(p, topic))))
    }

    /// Take the topics shut for `player` out of the list it is choosing from; how many
    /// went. A list that would be left empty stays (the choice is refused instead).
    pub fn drop_shut_choices(&mut self, player: FormId) -> usize {
        self.with_subject(player, |g| g.drop_shut(false))
    }

    /// The subject's list without the topics shut for it. `all`: also when none is left.
    pub(crate) fn drop_shut(&mut self, all: bool) -> usize {
        let Some(c) = self.dialogue.as_ref() else { return 0 };
        let keep: Vec<bool> = c.choices.iter().map(|ch| !self.topic_shut(ch.topic)).collect();
        let gone = keep.iter().filter(|k| !**k).count();
        if gone == 0 || (!all && gone == keep.len()) {
            return 0;
        }
        if let Some(c) = self.dialogue.as_mut() {
            let mut k = keep.into_iter();
            c.choices.retain(|_| k.next().unwrap_or(true));
        }
        gone
    }

    /// Note that the subject chose `topic` in its talk with `actor`, if a script hears it.
    pub(crate) fn note_chosen(&mut self, actor: FormId, topic: FormId) {
        let player = self.subject;
        if let Some(r) = self.line_rules.as_mut().filter(|r| r.heard.contains(&topic) && r.chosen.len() < CHOSEN_MAX) {
            r.chosen.push(Chosen { player, actor, topic });
        }
    }
}
