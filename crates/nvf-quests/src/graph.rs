//! A quest drawn as a diagram (docs/design/online-server.md §26.266): **nodes** joined by
//! wires. An NPC's line with the player's answers, a goal (bring, kill, go to a point, use a
//! thing), an ending with its reward. Where a character is in it is one node; an answer or a goal met
//! moves it along its wire.
//!
//! - **Talk.** `line` is what the NPC says as an answer of the same NPC's leads here. Where
//!   the character comes to the node any other way (from a goal, from another NPC, in a new
//!   conversation) the player opens it with `ask`, which the NPC answers with `line`; with
//!   no `ask` the answers are listed at once.
//! - **Before the quest.** From `start` on, while one NPC's talk goes from node to node,
//!   nothing is taken: the conversation begins anew each time. The quest is taken as an
//!   answer leads to a goal, to another NPC or to an ending. A diagram that never does is a
//!   plain dialogue.
//! - **Leaving.** An answer with no wire ends the conversation; the character stays at the
//!   node. One marked as a goodbye (`bye`) ends it too and still goes where its wire leads:
//!   to a goal, to an ending, or to the node the next conversation begins at. Before the
//!   quest is taken nothing is kept, so a wire to the same NPC's talk then does nothing.
//! - **Using things.** A `use` is met once the player has activated by hand each of `uses`:
//!   things that stand in the game's world, or ones the server keeps at a point for it. It
//!   may ask for what an answer may (a level, a skill, items, a quest done), and each thing
//!   used takes and gives what the node says.
//!
//! The server's Lua runs it (`tools/online/server/scripts/quests/lib/graph.luau`) and reads
//! the same fields.

use crate::model::{Quest, Record, Words};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const NODES_MAX: usize = 64;
/// Lines of a list that fit without scrolling [design].
pub const ANSWERS_MAX: usize = 8;
/// The things of one `use` [design].
pub const USES_MAX: usize = 16;
/// The kinds of things a player's hand uses and that stay where they are: activators,
/// terminals, containers, doors, furniture and talking activators (those the game's
/// `describe` offers, engine/nvf-play/src/activate.rs, less what is taken or talked to).
pub const USED: [&[u8; 4]; 6] = [b"ACTI", b"TERM", b"CONT", b"DOOR", b"FURN", b"TACT"];

/// The skills and attributes an answer may ask for, by the console's names
/// [documented: GECK wiki, Actor Value Codes].
pub const SKILLS: [(&str, &str); 20] = [
    ("Barter", "Бартер"),
    ("EnergyWeapons", "Энергооружие"),
    ("Explosives", "Взрывчатка"),
    ("Lockpick", "Взлом замков"),
    ("Medicine", "Медицина"),
    ("MeleeWeapons", "Холодное оружие"),
    ("Repair", "Ремонт"),
    ("Science", "Наука"),
    ("Guns", "Оружие"),
    ("Sneak", "Скрытность"),
    ("Speech", "Красноречие"),
    ("Survival", "Выживание"),
    ("Unarmed", "Без оружия"),
    ("Strength", "Сила"),
    ("Perception", "Восприятие"),
    ("Endurance", "Выносливость"),
    ("Charisma", "Харизма"),
    ("Intelligence", "Интеллект"),
    ("Agility", "Ловкость"),
    ("Luck", "Удача"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Step {
    #[default]
    Talk,
    /// Have so many of an item.
    Fetch,
    Kill,
    /// Come to a point.
    Go,
    /// Activate things by hand.
    Use,
    End,
}

impl Step {
    pub const ALL: [Step; 6] = [Step::Talk, Step::Fetch, Step::Kill, Step::Go, Step::Use, Step::End];
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}
fn is_zero_form(n: &u32) -> bool {
    *n == 0
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// What the player may answer at a talk.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Answer {
    /// Its topic: the Editor ID and the number (its line's is the next one).
    pub topic: String,
    #[serde(skip_serializing_if = "is_zero_form")]
    pub form: u32,
    /// The node it leads to; empty: the conversation ends.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next: String,
    /// A goodbye: the conversation ends with it wherever it leads.
    #[serde(skip_serializing_if = "is_false")]
    pub bye: bool,
    /// Listed only for who has these: a level, a skill, items, a quest done once.
    #[serde(skip_serializing_if = "is_zero")]
    pub level: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub skill: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub skill_min: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub after: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub has: Vec<(String, i64)>,
    /// What choosing it does: items taken (and so asked for) and given, caps, XP.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub take: Vec<(String, i64)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub give: Vec<(String, i64)>,
    #[serde(skip_serializing_if = "is_zero")]
    pub caps: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub xp: i64,
    pub say: Words,
    /// The NPC's answer, before the line of the node it leads to.
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub reply: Words,
}

impl Answer {
    /// Whether it asks for anything.
    pub fn asks(&self) -> bool {
        self.level > 0 || !self.skill.is_empty() || !self.after.is_empty() || !self.has.is_empty() || !self.take.is_empty()
    }

    pub fn pays(&self) -> bool {
        self.caps != 0 || self.xp != 0 || !self.give.is_empty()
    }

    /// Whether choosing it does more than end the conversation: it leads on, or something
    /// is taken or given.
    pub fn acts(&self) -> bool {
        !self.next.is_empty() || !self.take.is_empty() || self.pays()
    }

    /// Whether the conversation ends with it.
    pub fn leaves(&self) -> bool {
        self.bye || self.next.is_empty()
    }
}

fn no_record(r: &Record) -> bool {
    *r == Record::default()
}

/// A thing to use: one that is placed in the world (`thing`), or one like `like` that the
/// server keeps at `point`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Use {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub point: String,
    /// The placed one: its Editor ID, or for the many that have none its plugin and its
    /// number there.
    #[serde(skip_serializing_if = "no_record")]
    pub thing: Record,
    #[serde(skip_serializing_if = "no_record")]
    pub like: Record,
    /// What the goal calls it.
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub name: Words,
}

impl Use {
    /// Whether the server puts it there.
    pub fn put(&self) -> bool {
        !no_record(&self.like)
    }

    /// As the data call it: an Editor ID, else its plugin and number, as the server's Lua
    /// names it (lib/graph.luau).
    pub fn called(&self) -> String {
        let r = if self.put() { &self.like } else { &self.thing };
        if r.edid.is_empty() && !r.plugin.is_empty() { format!("{}:{:06X}", r.plugin, r.form) } else { r.edid.clone() }
    }

    fn settle(&mut self) {
        if self.put() {
            self.thing = Record::default();
        } else {
            self.point.clear();
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub id: String,
    pub kind: Step,
    /// Its place in the diagram.
    pub x: i32,
    pub y: i32,
    /// A goal's: where it leads once it is met.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub next: String,

    /// Talk: with whom, and the topic of `ask`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub npc: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub topic: String,
    #[serde(skip_serializing_if = "is_zero_form")]
    pub form: u32,

    #[serde(skip_serializing_if = "String::is_empty")]
    pub item: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub target: Vec<String>,
    #[serde(rename = "match", skip_serializing_if = "Vec::is_empty")]
    pub part: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub names: Vec<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub count: i64,
    #[serde(skip_serializing_if = "is_false")]
    pub party: bool,
    /// Go: where; kill: where `spawn` appears for this player.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub point: String,
    /// Go: how near is there, in the game's units.
    #[serde(skip_serializing_if = "is_zero")]
    pub radius: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub spawn: Vec<(String, i64)>,

    /// Use: what each thing asks for, as an [`Answer`] does, and takes and gives.
    #[serde(skip_serializing_if = "is_zero")]
    pub level: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub skill: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub skill_min: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub after: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub has: Vec<(String, i64)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub take: Vec<(String, i64)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub give: Vec<(String, i64)>,

    /// End: the reward.
    #[serde(skip_serializing_if = "is_zero")]
    pub caps: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub xp: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<(String, i64)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub perks: Vec<String>,

    /// The Pip-Boy's words for this step; empty: made of its goal.
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub text: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub item_name: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub target_name: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub ask: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub line: Words,
    /// Use: told to who does not have what it asks for.
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub refuse: Words,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
    /// Use: the things, each of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uses: Vec<Use>,
}

/// How near a point is there when nothing is said: some ten steps [design].
pub const RADIUS: i64 = 600;

impl Node {
    pub fn new(id: &str, kind: Step, x: i32, y: i32) -> Node {
        let mut n = Node { id: id.into(), kind, x, y, ..Default::default() };
        if kind == Step::Talk {
            n.answers.push(Answer::default());
        }
        n.settle();
        n
    }

    /// Nothing of another kind's.
    fn settle(&mut self) {
        let k = self.kind;
        if k != Step::Talk {
            self.npc.clear();
            self.topic.clear();
            self.form = 0;
            self.ask = Words::default();
            self.line = Words::default();
            self.answers.clear();
        }
        if matches!(k, Step::Talk | Step::End) {
            self.next.clear();
        }
        if k != Step::Fetch {
            self.item.clear();
            self.item_name = Words::default();
        }
        if k != Step::Kill {
            self.target.clear();
            self.part.clear();
            self.names.clear();
            self.target_name = Words::default();
            self.spawn.clear();
            self.party = false;
        }
        if !matches!(k, Step::Go | Step::Kill) || (k == Step::Kill && self.spawn.is_empty()) {
            self.point.clear();
        }
        if !self.spawn.is_empty() {
            // The goal is those who appear: all of them.
            self.target.clear();
            self.part.clear();
            self.names.clear();
            self.count = self.spawn.iter().map(|s| s.1.max(0)).sum();
        }
        self.radius = if k != Step::Go { 0 } else if self.radius <= 0 { RADIUS } else { self.radius };
        self.count = if matches!(k, Step::Fetch | Step::Kill) { self.count.max(1) } else { 0 };
        if k == Step::Use {
            self.uses.iter_mut().for_each(Use::settle);
        } else {
            self.uses.clear();
            self.refuse = Words::default();
            self.ask_for(Answer::default());
        }
        if k != Step::End {
            (self.caps, self.xp) = (0, 0);
            self.items.clear();
            self.perks.clear();
        }
    }

    /// What a `use` asks for, takes and gives, as an answer's; [`Node::ask_for`]: and back.
    pub fn asks(&self) -> Answer {
        let n = self.clone();
        Answer { level: n.level, skill: n.skill, skill_min: n.skill_min, after: n.after, has: n.has, take: n.take, give: n.give, ..Default::default() }
    }

    pub fn ask_for(&mut self, a: Answer) {
        (self.level, self.skill, self.skill_min, self.after) = (a.level, a.skill, a.skill_min, a.after);
        (self.has, self.take, self.give) = (a.has, a.take, a.give);
    }

    /// The points it goes by.
    pub fn points(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.point).chain(self.uses.iter().map(|u| &u.point)).filter(|p| !p.is_empty())
    }

    pub fn points_mut(&mut self) -> impl Iterator<Item = &mut String> {
        std::iter::once(&mut self.point).chain(self.uses.iter_mut().map(|u| &mut u.point))
    }

    /// The Editor IDs of the items it asks for, takes and gives.
    pub fn things(&self) -> impl Iterator<Item = &String> {
        let own = [&self.has, &self.take, &self.give, &self.items].into_iter();
        std::iter::once(&self.item).chain(own.chain(self.answers.iter().flat_map(|a| [&a.has, &a.take, &a.give])).flatten().map(|i| &i.0)).filter(|e| !e.is_empty())
    }

    pub fn things_mut(&mut self) -> impl Iterator<Item = &mut String> {
        let own = [&mut self.has, &mut self.take, &mut self.give, &mut self.items].into_iter();
        std::iter::once(&mut self.item).chain(own.chain(self.answers.iter_mut().flat_map(|a| [&mut a.has, &mut a.take, &mut a.give])).flatten().map(|i| &mut i.0))
    }

    /// Every text of it.
    pub fn texts(&self) -> impl Iterator<Item = &Words> {
        [&self.text, &self.item_name, &self.target_name, &self.ask, &self.line, &self.refuse].into_iter().chain(self.uses.iter().map(|u| &u.name)).chain(self.answers.iter().flat_map(|a| [&a.say, &a.reply]))
    }

    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut Words> {
        [&mut self.text, &mut self.item_name, &mut self.target_name, &mut self.ask, &mut self.line, &mut self.refuse].into_iter().chain(self.uses.iter_mut().map(|u| &mut u.name)).chain(self.answers.iter_mut().flat_map(|a| [&mut a.say, &mut a.reply]))
    }

    /// Where its wires lead.
    pub fn leads(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.next.as_str()).chain(self.answers.iter().map(|a| a.next.as_str())).filter(|n| !n.is_empty())
    }
}

impl Quest {
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    /// Whether the talk goes on from `from` to node `to`: the same NPC has it.
    pub fn goes_on(&self, from: &Node, to: &str) -> bool {
        from.kind == Step::Talk && self.node(to).is_some_and(|t| t.kind == Step::Talk && t.npc == from.npc)
    }

    /// A new node beside nothing else: its id.
    pub fn add_node(&mut self, kind: Step, x: i32, y: i32) -> String {
        let id = (1..).map(|n| format!("n{n}")).find(|i| self.node(i).is_none()).expect("a number is free");
        self.nodes.push(Node::new(&id, kind, x, y));
        self.settle_graph();
        id
    }

    /// Take node `id` out, and the wires to it.
    pub fn remove_node(&mut self, id: &str) {
        self.nodes.retain(|n| n.id != id);
        for n in &mut self.nodes {
            for next in std::iter::once(&mut n.next).chain(n.answers.iter_mut().map(|a| &mut a.next)) {
                if next == id {
                    next.clear();
                }
            }
        }
        self.settle_graph();
    }

    /// Put in order what follows from the diagram: the start is a node, the giver its NPC,
    /// each node has only what its kind has, each line of the player's a topic of its own.
    pub fn settle_graph(&mut self) {
        for n in &mut self.nodes {
            n.settle();
        }
        if self.node(&self.start).is_none() {
            self.start = self.nodes.iter().find(|n| n.kind == Step::Talk).or(self.nodes.first()).map_or(String::new(), |n| n.id.clone());
        }
        self.giver = self.node(&self.start).map_or(String::new(), |n| n.npc.clone());
        let prefix = format!("MPE_{}_", self.id);
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut topics: Vec<&mut String> = self.nodes.iter_mut().filter(|n| n.kind == Step::Talk).flat_map(|n| std::iter::once(&mut n.topic).chain(n.answers.iter_mut().map(|a| &mut a.topic))).collect();
        for t in &mut topics {
            if !t.is_empty() && !seen.insert(t.to_ascii_lowercase()) {
                t.clear();
            }
        }
        let mut k = 0;
        for t in topics.into_iter().filter(|t| t.is_empty()) {
            *t = loop {
                k += 1;
                let made = format!("{prefix}T{k}");
                if seen.insert(made.to_ascii_lowercase()) {
                    break made;
                }
            };
        }
    }

    /// The talks before the quest is taken: from the start, while the same NPC's go on.
    pub fn before(&self) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        let mut at: Vec<&Node> = self.node(&self.start).filter(|n| n.kind == Step::Talk).into_iter().collect();
        while let Some(n) = at.pop() {
            if out.insert(n.id.as_str()) {
                at.extend(n.answers.iter().filter(|a| self.goes_on(n, &a.next)).filter_map(|a| self.node(&a.next)));
            }
        }
        out
    }

    /// The nodes that can be come to from `from`, itself only by a way back.
    pub fn reached(&self, from: &str) -> BTreeSet<&str> {
        let mut out = BTreeSet::new();
        let mut at: Vec<&str> = self.node(from).into_iter().flat_map(Node::leads).collect();
        while let Some(id) = at.pop() {
            let Some(n) = self.node(id) else { continue };
            if out.insert(n.id.as_str()) {
                at.extend(n.leads());
            }
        }
        out
    }

    /// Whether it can be taken at all: a diagram that is only talk is a plain dialogue.
    pub fn is_dialogue(&self) -> bool {
        self.kind == crate::model::Kind::Graph && self.reached(&self.start).into_iter().all(|id| self.before().contains(id))
    }

    /// Whether node `id` is come to in the middle of its NPC's talk, and any other way.
    pub fn comes(&self, id: &str) -> (bool, bool) {
        let mut out = (false, id == self.start);
        for n in &self.nodes {
            let wires = std::iter::once((&n.next, false)).chain(n.answers.iter().map(|a| (&a.next, a.bye)));
            for (_, bye) in wires.filter(|(to, _)| *to == id) {
                if self.goes_on(n, id) && !bye {
                    out.0 = true;
                } else {
                    out.1 = true;
                }
            }
        }
        out
    }

    /// The simple quest drawn: the same topics do the same.
    pub fn to_graph(&mut self) {
        use crate::model::Kind;
        // A dungeon is no node of a diagram yet.
        if matches!(self.kind, Kind::Graph | Kind::Dungeon) {
            return;
        }
        let taker = if self.receiver.is_empty() { self.giver.clone() } else { self.receiver.clone() };
        // Each talk of a simple quest is one line of the player's: a node with one answer.
        let talk = |id: &str, x: i32, npc: &str, topic: &str, say: &Words, reply: &Words, bye: bool, next: &str| {
            let mut n = Node::new(id, Step::Talk, x, 0);
            n.npc = npc.into();
            n.answers[0] = Answer { topic: topic.into(), next: next.into(), bye, say: say.clone(), reply: reply.clone(), ..Default::default() };
            n
        };
        let mut nodes = vec![talk("n1", 0, &self.giver, &self.offer, &self.offer_say, &self.offer_answer, self.offer_bye, "n2")];
        let end = Node { caps: self.caps, xp: self.xp, items: self.items.clone(), perks: self.perks.clone(), ..Node::new("n4", Step::End, 960, 0) };
        match self.kind {
            Kind::Fetch | Kind::Kill | Kind::Deliver => {
                let mut done = talk("n3", 640, &taker, &self.done, &self.done_say, &self.done_answer, self.done_bye, "n4");
                let things = vec![(self.item.clone(), self.count)];
                if self.kind != Kind::Kill {
                    done.answers[0].take = things.clone();
                }
                if self.kind == Kind::Deliver {
                    nodes[0].answers[0].give = things;
                    nodes[0].answers[0].next = "n3".into();
                } else {
                    let mut goal = Node::new("n2", if self.kind == Kind::Kill { Step::Kill } else { Step::Fetch }, 320, 0);
                    goal.next = "n3".into();
                    goal.count = self.count;
                    goal.item.clone_from(&self.item);
                    goal.item_name.clone_from(&self.item_name);
                    goal.target.clone_from(&self.target);
                    goal.part.clone_from(&self.part);
                    goal.names.clone_from(&self.names);
                    goal.target_name.clone_from(&self.target_name);
                    goal.party = self.party;
                    nodes.push(goal);
                }
                nodes.push(done);
            }
            Kind::Talk => {
                let back = !self.done.is_empty();
                nodes.push(talk("n2", 320, &taker, &self.to, &self.to_say, &self.to_answer, self.to_bye, if back { "n3" } else { "n4" }));
                if back {
                    nodes.push(talk("n3", 640, &self.giver, &self.done, &self.done_say, &self.done_answer, self.done_bye, "n4"));
                }
            }
            Kind::Graph | Kind::Dungeon => {}
        }
        nodes.push(end);
        self.nodes = nodes;
        self.start = "n1".into();
        self.kind = Kind::Graph;
        self.settle();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check;
    use crate::folder::Folder;
    use crate::model::{Book, Kind, Lang};
    use crate::points::Point;

    fn w(t: &str) -> Words {
        Words::new(t, "")
    }

    fn answer(say: &str, next: &str) -> Answer {
        Answer { say: w(say), next: next.into(), ..Default::default() }
    }

    /// Sunny tells of a camp, sends there, and Pete pays.
    fn drawn() -> (Book, Folder) {
        let mut b = Book::default();
        let sunny = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, w("Sunny"));
        let pete = b.npc_for("GSEasyPete", "FalloutNV.esm", 0x104C7F, w("Pete"));
        let mut q = Quest { id: "camp".into(), kind: Kind::Graph, name: w("The camp"), terms: crate::terms::Terms { cooldown: 60, ..Default::default() }, ..Default::default() };
        for k in [Step::Talk, Step::Talk, Step::Go, Step::Talk, Step::End] {
            q.add_node(k, 0, 0);
        }
        let n = &mut q.nodes;
        (n[0].npc, n[0].ask, n[0].line) = (sunny.clone(), w("Any work?"), w("Maybe."));
        n[0].answers = vec![answer("Tell me.", "n2"), Answer { reply: w("Too bad."), ..answer("No.", "") }, answer("Bye.", "")];
        (n[1].npc, n[1].line) = (sunny, w("There is a camp.\nGo there."));
        n[1].answers = vec![Answer { reply: w("Good."), ..answer("I will.", "n3") }];
        (n[2].point, n[2].next) = ("camp".into(), "n4".into());
        (n[3].npc, n[3].ask, n[3].line) = (pete, w("It is done."), w("Here."));
        n[3].answers = vec![answer("Thanks.", "n5")];
        n[4].caps = 50;
        q.settle();
        b.quests.insert("camp".into(), q);
        b.settle_forms();
        b.points.insert("camp".into(), Point { id: "camp".into(), name: "Camp".into(), cell: "WastelandNV".into(), ..Default::default() });
        (b, Folder::default())
    }

    fn wrong(b: &Book, f: &Folder) -> Vec<String> {
        check(b, f, Lang::En, None).into_iter().filter(|p| p.error).map(|p| format!("{}: {}", p.node.unwrap_or_default(), p.text.en)).collect()
    }

    #[test]
    fn a_diagram_s_lines_are_said() {
        let (b, f) = drawn();
        assert_eq!(wrong(&b, &f), Vec::<String>::new());
        let talk = crate::talk::Talk::of(&b, Lang::En).unwrap();
        let q = &b.quests["camp"];
        let topic = |form: u32| talk.topics.iter().find(|t| t.form == form);
        let line = |form: u32| topic(form).map(|t| (t.line.says.join("|"), t.line.leaves)).expect("its line");
        let n = &q.nodes;
        assert_eq!(line(n[0].form), ("Maybe.".into(), false));
        // What the next node of hers says is the answer's own line; what ends the talk ends it.
        assert_eq!(line(n[0].answers[0].form), ("There is a camp.|Go there.".into(), false));
        assert_eq!(line(n[0].answers[1].form), ("Too bad.".into(), true));
        assert_eq!(line(n[0].answers[2].form), ("...".into(), true), "every line has a subtitle");
        // It leads to a goal: his words wait for him.
        assert_eq!(line(n[1].answers[0].form), ("Good.".into(), false));
        assert!(topic(n[1].form).is_none(), "nobody opens the second node");
        // While the talk goes on its answers are listed and nothing else of hers.
        let lists = |form: u32| topic(form).unwrap().line.offers.clone();
        assert_eq!(lists(n[0].form), n[0].answers.iter().map(|a| a.form).collect::<Vec<_>>());
        assert_eq!(lists(n[0].answers[0].form), [n[1].answers[0].form]);
        assert!(lists(n[1].answers[0].form).contains(&n[0].form), "the quest taken, all that she has");
    }

    #[test]
    fn a_goodbye_ends_the_talk_wherever_it_leads() {
        let (mut b, f) = drawn();
        let q = b.quests.get_mut("camp").unwrap();
        // To a goal, to an ending, and to her own next node.
        q.nodes[1].answers[0].bye = true;
        q.nodes[3].answers[0].bye = true;
        q.nodes[0].answers[0].bye = true;
        assert_eq!((q.comes("n2"), q.comes("n3")), ((false, true), (false, true)));
        assert_eq!(wrong(&b, &f), Vec::<String>::new());
        let told = check(&b, &f, Lang::En, None);
        assert!(told.iter().any(|p| p.node.as_deref() == Some("n1") && p.text.en.starts_with("Answer 1: the talk ends here")), "{told:?}");
        let talk = crate::talk::Talk::of(&b, Lang::En).unwrap();
        let line = |a: &Answer| talk.topics.iter().find(|t| t.form == a.form).map(|t| (t.line.says.join("|"), t.line.leaves && t.line.acts, t.line.offers.len())).unwrap();
        let n = &b.quests["camp"].nodes;
        assert_eq!(line(&n[1].answers[0]), ("Good.".into(), true, 0));
        assert_eq!(line(&n[3].answers[0]), ("...".into(), true, 0));
        assert_eq!(line(&n[0].answers[0]), ("...".into(), true, 0), "the next node's line is not said");
    }

    #[test]
    fn a_diagram_is_the_same_after_its_file() {
        let (mut b, _) = drawn();
        b.quests.get_mut("camp").unwrap().nodes[1].answers[0].bye = true;
        let q = &b.quests["camp"];
        let text = toml::to_string(q).unwrap();
        assert_eq!(toml::from_str::<Quest>(&text).unwrap(), *q, "{text}");
        assert!(q.before().into_iter().eq(["n1", "n2"]) && !q.is_dialogue());
        assert_eq!((q.comes("n2"), q.comes("n4"), q.comes("n1")), ((true, false), (false, true), (false, true)));
    }

    #[test]
    fn a_node_s_faults_are_told_by_its_name() {
        let (mut b, f) = drawn();
        b.points.clear();
        let q = b.quests.get_mut("camp").unwrap();
        q.nodes[0].answers[0].say = Words::default();
        q.nodes[1].answers[0].give = vec![("Stimpak".into(), 0)];
        q.nodes[3].answers[0].next = "n9".into();
        let e = wrong(&b, &f);
        for n in ["n1", "n2", "n3", "n4"] {
            assert!(e.iter().any(|p| p.starts_with(&format!("{n}: "))), "{n}: {e:?}");
        }
        // Only talk: a dialogue, which is never done.
        let (mut b, f) = drawn();
        let q = b.quests.get_mut("camp").unwrap();
        for n in ["n3", "n4", "n5"] {
            q.remove_node(n);
        }
        assert!(q.is_dialogue() && q.nodes[1].answers[0].next.is_empty());
        assert_eq!(wrong(&b, &f), Vec::<String>::new());
    }

    /// The diagram with a thing to use in place of the way to the camp.
    fn with_use() -> (Book, Folder) {
        let (mut b, f) = drawn();
        let placed = Record { edid: String::new(), plugin: "FalloutNV.esm".into(), form: 0x12_3456 };
        let pump = Record { edid: "FakePump".into(), plugin: "FalloutNV.esm".into(), form: 7 };
        let n = &mut b.quests.get_mut("camp").unwrap().nodes[2];
        (n.kind, n.skill, n.skill_min, n.refuse) = (Step::Use, "Repair".into(), 30, w("You do not know how."));
        n.take = vec![("SpareParts".into(), 1)];
        // A point is only of what the server puts there.
        n.uses = vec![Use { thing: placed.clone(), point: "camp".into(), name: w("Fuse box"), ..Default::default() }, Use { like: pump, thing: placed, point: "camp".into(), name: w("Pump") }];
        b.quests.get_mut("camp").unwrap().settle();
        (b, f)
    }

    #[test]
    fn things_to_use_are_the_same_after_the_file() {
        let (b, f) = with_use();
        assert_eq!(wrong(&b, &f), Vec::<String>::new());
        let q = &b.quests["camp"];
        let text = toml::to_string(q).unwrap();
        assert_eq!(toml::from_str::<Quest>(&text).unwrap(), *q, "{text}");
        let n = &q.nodes[2];
        assert!(n.point.is_empty() && n.uses[0].point.is_empty() && !n.uses[0].put());
        assert!(n.uses[1].put() && n.uses[1].thing == Record::default());
        assert_eq!((n.uses[0].called().as_str(), n.uses[1].called().as_str()), ("FalloutNV.esm:123456", "FakePump"));
        assert_eq!(n.points().collect::<Vec<_>>(), ["camp"]);
        // Another kind of node has none of it.
        let mut n = n.clone();
        n.kind = Step::Go;
        n.settle();
        assert!(n.uses.is_empty() && !n.asks().asks() && n.refuse.is_empty());
    }

    #[test]
    fn what_is_wrong_with_things_to_use_is_told() {
        type Change = fn(&mut Node);
        let cases: [(Change, &str); 6] = [
            (|n| n.uses.clear(), "Nothing to use is chosen"),
            (|n| n.uses[0].thing = Record::default(), "Thing 1: not chosen"),
            (|n| n.uses[1].point.clear(), "Thing 2: no point chosen"),
            (|n| n.uses[1].point = "moon".into(), "Thing 2: there is no point moon"),
            (|n| n.uses.push(n.uses[0].clone()), "Thing 3: it is in the list twice"),
            (|n| n.skill = "Juggling".into(), "Juggling"),
        ];
        for (change, says) in cases {
            let (mut b, f) = with_use();
            change(&mut b.quests.get_mut("camp").unwrap().nodes[2]);
            let e = wrong(&b, &f);
            assert!(e.iter().any(|p| p.starts_with("n3: ") && p.contains(says)), "{says}: {e:?}");
        }
        // Two kinds of things at one point.
        let (mut b, f) = with_use();
        let mut n = b.quests["camp"].nodes[2].clone();
        n.uses[1].like.edid = "FakeValve".into();
        b.quests.get_mut("camp").unwrap().nodes[2].uses.push(n.uses.remove(1));
        assert!(wrong(&b, &f).iter().any(|p| p.contains("stands at this point already")));
    }

    #[test]
    fn a_simple_quest_is_drawn_with_its_topics() {
        for kind in Kind::ALL.into_iter().filter(|k| *k != Kind::Dungeon) {
            let mut q = Quest { kind, receiver: "pete".into(), item: "GeckoHide".into(), count: 3, caps: 10, offer_bye: true, perks: vec!["Toughness".into()], ..Quest::new("hides", "sunny") };
            if matches!(kind, Kind::Fetch | Kind::Kill) {
                q.receiver.clear();
            }
            q.settle();
            let was: BTreeSet<String> = q.topics().iter().map(|t| t.edid.to_string()).collect();
            q.to_graph();
            assert_eq!(q.topics().iter().map(|t| t.edid.to_string()).collect::<BTreeSet<_>>(), was, "{kind:?}");
            let last = q.nodes.last().unwrap();
            assert_eq!((last.kind, last.caps, q.giver.as_str()), (Step::End, 10, "sunny"));
            assert_eq!(last.perks, ["Toughness"], "{kind:?}");
            assert!(q.nodes[0].answers[0].bye && !q.nodes[q.nodes.len() - 2].answers[0].bye, "{kind:?}");
            assert!(q.reached("n1").contains(last.id.as_str()), "{kind:?}");
        }
    }
}
