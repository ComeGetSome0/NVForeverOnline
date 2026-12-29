//! Dialogue an online server has that no plugin holds (private fork,
//! docs/design/online-server.md §26.276): the quest editor's topics and lines, read from the
//! server's quest files and put on its running game, again each time they change. So a new
//! line needs neither a plugin on the players' side nor a restart.
//!
//! - **On the server** ([`Game::set_served_talk`]): the topics, their one line each and the
//!   greetings of the NPCs that say them stand beside the records, and the dialogue finds
//!   them through the [`DialogueView`](crate::dialogue_edits::DialogueView). A served
//!   greeting comes before any plugin's when a player talks to its speaker; no script's
//!   SayTo says one. A served topic is also linked from GREETING, as the editor's plugin had
//!   them, so it is offered after another plugin's greeting of that NPC too.
//!   A line that ends the talk (a greeting of an NPC with nothing to offer) is said in a
//!   conversation of that one line, not in the world: what is said in the world players read
//!   from their own data, and they do not have it.
//! - **On a client** ([`Game::hear_served`]): the server's view of a conversation brings the
//!   words it shows ([`Texts`], `crate::remote_talk`), and they stand here the same way
//!   while the talk lasts.
//! - **Numbers**: a topic or a line is a form of this run only, from [`FIRST`] up, given by
//!   the server and kept as long as it runs. None is ever saved.
//! - **The plugin of before**: `OnlineQuests.esp` once held the same topics and lines. While
//!   served ones are set, those of that plugin are left out ([`ServedTalk::replaces`]).

use crate::data::{info_flag, topic_type, GameData, InfoDef, Response, TopicDef};
use crate::Game;
use fnv_sim::FormId;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The first served form: a range of the index no plugin has (0xFE) that nothing else uses
/// (`nvse_data::CLONE_BASE`, `nvse_jg_nif`, the players' puppets) [design].
pub const FIRST: u32 = 0xFEC0_0000;
/// How many there may be.
pub const MOST: u32 = 0x10_0000;

/// Whether `id` is a served topic or line.
pub fn served(id: FormId) -> bool {
    (FIRST..FIRST + MOST).contains(&id.0)
}

/// One line to serve: what its speaker says, a subtitle each, and what comes after.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub id: FormId,
    /// The base form of who says it.
    pub speaker: FormId,
    pub says: Vec<String>,
    /// The topics offered after it.
    pub offers: Vec<FormId>,
    /// It ends the conversation.
    pub leaves: bool,
    /// It does more than that (a quest is taken, a thing handed in): it is no goodbye of the
    /// list, so Tab does not say it and the game's own Goodbye is offered beside it.
    pub acts: bool,
}

/// One topic to serve: what the player says, and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub id: FormId,
    /// The name the server's scripts know it by.
    pub edid: String,
    pub say: String,
    pub line: Line,
}

/// The words of a conversation's served lines and topics, for the player it is with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Texts {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<(FormId, Vec<String>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub topics: Vec<(FormId, String)>,
}

impl Texts {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty() && self.topics.is_empty()
    }
}

/// What is served (module notes).
#[derive(Debug, Clone, Default)]
pub struct ServedTalk {
    infos: HashMap<FormId, InfoDef>,
    topics: HashMap<FormId, TopicDef>,
    by_edid: HashMap<String, FormId>,
    greetings: Vec<FormId>,
    /// The lines that end the talk and do something ([`Line::acts`]).
    acts: HashSet<FormId>,
    /// The topics linked from GREETING, those of the plugins included.
    linked: Vec<FormId>,
    /// The index of the plugin whose lines these stand for.
    replaces: Option<u8>,
}

fn info(l: &Line, topic: Option<FormId>, link_from: Option<FormId>) -> InfoDef {
    InfoDef {
        speaker: Some(l.speaker).filter(|s| s.0 != 0),
        topic,
        goodbye: l.leaves,
        flags: if l.leaves { info_flag::GOODBYE } else { 0 },
        response_chars: l.says.iter().map(|s| s.chars().count()).collect(),
        // Neutral at 50, as the editor's plugin had them.
        responses: l.says.iter().enumerate().map(|(i, s)| Response { number: i as u8 + 1, emotion_value: 50, text: s.clone(), ..Default::default() }).collect(),
        choices: l.offers.clone(),
        link_from: link_from.into_iter().collect(),
        ..Default::default()
    }
}

impl ServedTalk {
    /// `plugin`: the file name of the plugin whose topics and lines these stand for.
    pub fn new(data: &GameData, greetings: &[Line], topics: &[Topic], plugin: &str) -> ServedTalk {
        let mut s = ServedTalk { replaces: data.load_order.iter().position(|p| p.eq_ignore_ascii_case(plugin)).and_then(|i| u8::try_from(i).ok()), ..Default::default() };
        for l in greetings {
            s.infos.insert(l.id, info(l, data.greeting, None));
            s.greetings.push(l.id);
        }
        let mut linked: Vec<FormId> = data.greeting.and_then(|g| data.linked_from.get(&g)).into_iter().flatten().copied().filter(|t| !s.replaced(*t)).collect();
        for (i, t) in topics.iter().enumerate() {
            s.infos.insert(t.line.id, info(&t.line, Some(t.id), data.greeting));
            if t.line.acts {
                s.acts.insert(t.line.id);
            }
            s.topics.insert(t.id, TopicDef { form: t.id, edid: Some(t.edid.clone()), name: Some(t.say.clone()), topic_type: topic_type::TOPIC, order: (usize::MAX, i), ..Default::default() });
            s.by_edid.insert(t.edid.to_lowercase(), t.id);
            linked.push(t.id);
        }
        s.linked = linked;
        s
    }

    pub fn is_empty(&self) -> bool {
        self.infos.is_empty() && self.topics.is_empty()
    }

    /// Whether `id` is of the plugin these stand for.
    fn replaced(&self, id: FormId) -> bool {
        self.replaces == Some((id.0 >> 24) as u8)
    }

    pub(crate) fn info(&self, id: &FormId) -> Option<&InfoDef> {
        self.infos.get(id)
    }

    pub(crate) fn topic(&self, id: &FormId) -> Option<&TopicDef> {
        self.topics.get(id)
    }

    /// Whether `id` is a line that does something as it ends the talk ([`Line::acts`]).
    pub(crate) fn acts(&self, id: &FormId) -> bool {
        self.acts.contains(id)
    }

    /// The topics linked from GREETING, when these change them.
    pub(crate) fn linked(&self) -> Option<&[FormId]> {
        (!self.topics.is_empty()).then_some(&self.linked[..])
    }

    /// The lines tried for `topic` (`GameData::lines_tried`), without the greetings.
    pub(crate) fn lines_tried(&self, data: &GameData, topic: FormId) -> Vec<FormId> {
        if self.topics.contains_key(&topic) {
            return self.infos.iter().filter(|(_, d)| d.topic == Some(topic)).map(|(i, _)| *i).collect();
        }
        let mut out = data.lines_tried(topic);
        if self.replaces.is_some() {
            out.retain(|i| !self.replaced(*i));
        }
        out
    }
}

impl Game<'_> {
    /// Serve `talk` from now on, in place of what was served (module notes). A conversation
    /// that says or offers a line which is no more ends. How many ended.
    pub fn set_served_talk(&mut self, talk: ServedTalk) -> usize {
        self.served = Arc::new(talk);
        let now = Arc::clone(&self.served);
        let gone = |i: FormId| served(i) && now.info(&i).is_none();
        let stale: Vec<FormId> = self
            .personal_talkers()
            .into_iter()
            .filter(|p| self.conversation_of(*p).is_some_and(|c| c.line.as_ref().is_some_and(|l| gone(l.info)) || c.choices.iter().any(|ch| gone(ch.info))))
            .collect();
        for p in &stale {
            self.with_subject(*p, |g| g.end_dialogue());
        }
        stale.len()
    }

    /// The served topic of that Editor ID.
    pub fn served_topic(&self, edid: &str) -> Option<FormId> {
        self.served.by_edid.get(&edid.to_lowercase()).copied()
    }

    /// The Editor ID of a served topic.
    pub fn served_edid(&self, topic: FormId) -> Option<&str> {
        self.served.topic(&topic)?.edid.as_deref()
    }

    /// The base forms of who says a served line.
    pub fn served_speakers(&self) -> Vec<FormId> {
        let all: HashSet<FormId> = self.served.infos.values().filter_map(|d| d.speaker).collect();
        let mut out: Vec<FormId> = all.into_iter().collect();
        out.sort();
        out
    }

    /// The served greeting `speaker` can say to the player now.
    pub(crate) fn served_greeting(&mut self, speaker: FormId) -> Option<FormId> {
        let served = Arc::clone(&self.served);
        served.greetings.iter().copied().find(|&i| self.can_say(speaker, Some(FormId::PLAYER_REF), i))
    }

    /// The words of `c`'s served lines and topics, for its player's game.
    pub fn served_texts(&self, c: &crate::dialogue::Conversation) -> Texts {
        let mut t = Texts::default();
        let says = |i: FormId| self.served.info(&i).map(|d| (i, d.responses.iter().map(|r| r.text.clone()).collect::<Vec<_>>()));
        t.lines.extend(c.line.as_ref().and_then(|l| says(l.info)));
        for ch in &c.choices {
            if let Some(name) = self.served.topic(&ch.topic).and_then(|d| d.name.clone()) {
                t.topics.push((ch.topic, name));
            }
        }
        t
    }

    /// The words of the server's conversation, on its player's game: they stand here until
    /// the talk ends ([`Game::forget_served`]).
    pub(crate) fn hear_served(&mut self, texts: Texts) {
        if texts.is_empty() {
            return;
        }
        let s = Arc::make_mut(&mut self.served);
        for (id, says) in texts.lines.into_iter().filter(|(i, _)| served(*i)) {
            s.infos.insert(id, info(&Line { id, speaker: FormId(0), says, offers: Vec::new(), leaves: false, acts: false }, None, None));
        }
        for (id, name) in texts.topics.into_iter().filter(|(i, _)| served(*i)) {
            s.topics.insert(id, TopicDef { form: id, name: Some(name), topic_type: topic_type::TOPIC, ..Default::default() });
        }
        // What this game's own talks go by is as it was.
        s.linked = self.data.greeting.and_then(|g| self.data.linked_from.get(&g)).cloned().unwrap_or_default();
    }

    /// The server's conversation is over: its words are not kept.
    pub(crate) fn forget_served(&mut self) {
        if !self.served.is_empty() && !self.online_server {
            self.served = Arc::default();
        }
    }
}
