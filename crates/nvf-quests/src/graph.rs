//! A quest drawn as a diagram (docs/design/online-server.md §26.266): **nodes** joined by
//! wires. An NPC's line with the player's answers, a goal (bring, kill, go to a point), an
//! ending with its reward. Where a character is in it is one node; an answer or a goal met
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
//!   node.
//!
//! The server's Lua runs it (`tools/online/server/scripts/quests/lib/graph.luau`) and reads
//! the same fields.

use crate::model::{Quest, Words};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const NODES_MAX: usize = 64;
/// Lines of a list that fit without scrolling [design].
pub const ANSWERS_MAX: usize = 8;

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
    End,
}

impl Step {
    pub const ALL: [Step; 5] = [Step::Talk, Step::Fetch, Step::Kill, Step::Go, Step::End];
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
    pub fn pays(&self) -> bool {
        self.caps != 0 || self.xp != 0 || !self.give.is_empty()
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

    /// End: the reward.
    #[serde(skip_serializing_if = "is_zero")]
    pub caps: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub xp: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<(String, i64)>,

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
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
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
        if k != Step::End {
            (self.caps, self.xp) = (0, 0);
            self.items.clear();
        }
    }

    /// Every text of it.
    pub fn texts(&self) -> impl Iterator<Item = &Words> {
        [&self.text, &self.item_name, &self.target_name, &self.ask, &self.line].into_iter().chain(self.answers.iter().flat_map(|a| [&a.say, &a.reply]))
    }

    pub fn texts_mut(&mut self) -> impl Iterator<Item = &mut Words> {
        [&mut self.text, &mut self.item_name, &mut self.target_name, &mut self.ask, &mut self.line].into_iter().chain(self.answers.iter_mut().flat_map(|a| [&mut a.say, &mut a.reply]))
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
            if n.leads().any(|l| l == id) {
                if self.goes_on(n, id) {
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
        if self.kind == Kind::Graph {
            return;
        }
        let taker = if self.receiver.is_empty() { self.giver.clone() } else { self.receiver.clone() };
        // Each talk of a simple quest is one line of the player's: a node with one answer.
        let talk = |id: &str, x: i32, npc: &str, topic: &str, say: &Words, reply: &Words, next: &str| {
            let mut n = Node::new(id, Step::Talk, x, 0);
            n.npc = npc.into();
            n.answers[0] = Answer { topic: topic.into(), next: next.into(), say: say.clone(), reply: reply.clone(), ..Default::default() };
            n
        };
        let mut nodes = vec![talk("n1", 0, &self.giver, &self.offer, &self.offer_say, &self.offer_answer, "n2")];
        let end = Node { caps: self.caps, xp: self.xp, items: self.items.clone(), ..Node::new("n4", Step::End, 960, 0) };
        match self.kind {
            Kind::Fetch | Kind::Kill | Kind::Deliver => {
                let mut done = talk("n3", 640, &taker, &self.done, &self.done_say, &self.done_answer, "n4");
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
                nodes.push(talk("n2", 320, &taker, &self.to, &self.to_say, &self.to_answer, if back { "n3" } else { "n4" }));
                if back {
                    nodes.push(talk("n3", 640, &self.giver, &self.done, &self.done_say, &self.done_answer, "n4"));
                }
            }
            Kind::Graph => {}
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
    use fnv_esm::plugin::Plugin;
    use fnv_esm::raw::{visit_records, Record};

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
        let mut q = Quest { id: "camp".into(), kind: Kind::Graph, name: w("The camp"), cooldown: 60, ..Default::default() };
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
        let mut f = Folder::default();
        f.package.points.insert("camp".into(), Point { id: "camp".into(), name: "Camp".into(), cell: "WastelandNV".into(), ..Default::default() });
        (b, f)
    }

    fn wrong(b: &Book, f: &Folder) -> Vec<String> {
        check(b, f, Lang::En, None).into_iter().filter(|p| p.error).map(|p| format!("{}: {}", p.node.unwrap_or_default(), p.text.en)).collect()
    }

    #[test]
    fn a_diagram_s_lines_are_in_the_plugin() {
        let (b, f) = drawn();
        assert_eq!(wrong(&b, &f), Vec::<String>::new());
        let bytes = crate::plugin::write(&b, Lang::En, &[]).unwrap().unwrap();
        let p = Plugin::parse(&bytes, crate::plugin::NAME.into()).unwrap();
        let mut all: Vec<&Record> = Vec::new();
        visit_records(&p.nodes[1..], &mut |r, _| all.push(r));
        let page = crate::plugin::page(Lang::En);
        let q = &b.quests["camp"];
        let line = |form: u32| {
            let r = all.iter().find(|r| r.header.form_id & 0x00FF_FFFF == form + 1).expect("its line");
            let subs = r.subrecords().unwrap();
            let said: Vec<String> = subs.iter().filter(|s| &s.sig == b"NAM1").map(|s| page.decode_z(&s.data)).collect();
            (said, subs.iter().find(|s| &s.sig == b"DATA").unwrap().data[2])
        };
        let n = &q.nodes;
        assert_eq!(line(n[0].form), (vec!["Maybe.".into()], 0));
        // What the next node of hers says is the answer's own line; what ends the talk ends it.
        assert_eq!(line(n[0].answers[0].form), (vec!["There is a camp.".into(), "Go there.".into()], 0));
        assert_eq!(line(n[0].answers[1].form), (vec!["Too bad.".into()], 1));
        assert_eq!(line(n[0].answers[2].form), (vec!["...".into()], 1), "every line has a subtitle");
        // It leads to a goal: his words wait for him.
        assert_eq!(line(n[1].answers[0].form), (vec!["Good.".into()], 0));
        assert!(!all.iter().any(|r| r.header.form_id & 0x00FF_FFFF == n[1].form), "nobody opens the second node");
        // While the talk goes on its answers are listed and nothing else of hers.
        let lists = |form: u32| {
            let r = all.iter().find(|r| r.header.form_id & 0x00FF_FFFF == form + 1).expect("its line");
            let of = |s: &[u8]| u32::from_le_bytes(s.try_into().unwrap()) & 0x00FF_FFFF;
            r.subrecords().unwrap().iter().filter(|s| &s.sig == b"TCLT").map(|s| of(&s.data)).collect::<Vec<u32>>()
        };
        assert_eq!(lists(n[0].form), n[0].answers.iter().map(|a| a.form).collect::<Vec<_>>());
        assert_eq!(lists(n[0].answers[0].form), [n[1].answers[0].form]);
        assert!(lists(n[1].answers[0].form).contains(&n[0].form), "the quest taken, all that she has");
    }

    #[test]
    fn a_diagram_is_the_same_after_its_file() {
        let (b, _) = drawn();
        let q = &b.quests["camp"];
        let text = toml::to_string(q).unwrap();
        assert_eq!(toml::from_str::<Quest>(&text).unwrap(), *q, "{text}");
        assert!(q.before().into_iter().eq(["n1", "n2"]) && !q.is_dialogue());
        assert_eq!((q.comes("n2"), q.comes("n4"), q.comes("n1")), ((true, false), (false, true), (false, true)));
    }

    #[test]
    fn a_node_s_faults_are_told_by_its_name() {
        let (mut b, mut f) = drawn();
        f.package.points.clear();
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

    #[test]
    fn a_simple_quest_is_drawn_with_its_topics() {
        for kind in Kind::ALL {
            let mut q = Quest { kind, receiver: "pete".into(), item: "GeckoHide".into(), count: 3, caps: 10, ..Quest::new("hides", "sunny") };
            if matches!(kind, Kind::Fetch | Kind::Kill) {
                q.receiver.clear();
            }
            q.settle();
            let was: BTreeSet<String> = q.topics().iter().map(|t| t.edid.to_string()).collect();
            q.to_graph();
            assert_eq!(q.topics().iter().map(|t| t.edid.to_string()).collect::<BTreeSet<_>>(), was, "{kind:?}");
            let last = q.nodes.last().unwrap();
            assert_eq!((last.kind, last.caps, q.giver.as_str()), (Step::End, 10, "sunny"));
            assert!(q.reached("n1").contains(last.id.as_str()), "{kind:?}");
        }
    }
}
