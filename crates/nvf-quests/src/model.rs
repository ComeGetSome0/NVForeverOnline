//! What the editor edits: quests and the NPCs who give and take them, a TOML file each in
//! the server's `quests` package (tools/online/server/scripts/README.md, "Quests and
//! farms"; docs/design/online-server.md §26.255). The server's Lua reads the same files, so
//! the fields' names are its own.
//!
//! **FormIDs.** Each quest and each NPC keeps eight numbers in a row of the plugin for its
//! topics and lines (`form` is the first), and an item of the authors' own one of them for
//! its record. They are picked once, from the thing's name
//! ([`Book::free_form`]), and stay in its file, so taking a quest out moves no other's, and
//! two people who write quests apart seldom pick the same ones.

use crate::dungeon::Dungeon;
use crate::graph::{Node, Step};
use crate::items::{self, Item};
use crate::points::Point;
use crate::rows::{self, Row, Sort};
use crate::chests::Chest;
use crate::sites::Site;
use crate::terms::Terms;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The languages a text is kept in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    En,
    #[default]
    Ru,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Ru => "ru",
        }
    }
    pub fn from_code(s: &str) -> Option<Lang> {
        [Lang::En, Lang::Ru].into_iter().find(|l| l.code().eq_ignore_ascii_case(s.trim()))
    }
}

/// A text in both languages; one of them may be empty.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Words {
    pub en: String,
    pub ru: String,
}

impl Words {
    pub fn new(en: &str, ru: &str) -> Words {
        Words { en: en.into(), ru: ru.into() }
    }
    pub fn is_empty(&self) -> bool {
        self.en.trim().is_empty() && self.ru.trim().is_empty()
    }
    pub fn of(&self, l: Lang) -> &str {
        match l {
            Lang::En => &self.en,
            Lang::Ru => &self.ru,
        }
    }
    pub fn of_mut(&mut self, l: Lang) -> &mut String {
        match l {
            Lang::En => &mut self.en,
            Lang::Ru => &mut self.ru,
        }
    }
    /// Take the spaces around it away.
    pub fn trim(&mut self) {
        for t in [&mut self.en, &mut self.ru] {
            if t.trim().len() != t.len() {
                *t = t.trim().to_string();
            }
        }
    }
    /// The text shown in `l`: the other language's when it has none, as the server does.
    pub fn shown(&self, l: Lang) -> &str {
        [self.of(l), &self.en, &self.ru].into_iter().map(str::trim).find(|s| !s.is_empty()).unwrap_or("")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Fetch,
    Deliver,
    Kill,
    Talk,
    /// A closed place to clear (`dungeon`).
    Dungeon,
    /// Drawn as a diagram (`graph`).
    Graph,
}

impl Kind {
    /// Those a form tells whole.
    pub const ALL: [Kind; 5] = [Kind::Fetch, Kind::Deliver, Kind::Kill, Kind::Talk, Kind::Dungeon];
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}
fn is_false(b: &bool) -> bool {
    !*b
}

/// Who gives or takes quests: a file of `npcs/`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Npc {
    /// The name its quests call it by.
    pub key: String,
    /// The NPC_ record: its Editor ID (for people), its plugin and its number there.
    pub npc: String,
    pub plugin: String,
    pub npc_form: u32,
    /// The Editor ID of its topic on how its quests stand; empty: it has none.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub status: String,
    pub form: u32,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub name: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub greeting: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub status_say: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub status_answer: Words,
    /// One made here ([`Body`]): its record is in this plugin, and the server puts it in the
    /// world. None: the game's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<Body>,
}

/// A record of the game's data: its Editor ID (for people), its plugin and its number there.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub edid: String,
    pub plugin: String,
    pub form: u32,
}

/// So many of a record. An item of the authors' own is known by its Editor ID alone
/// (`crate::items`): its number is the plugin's to give, and is 0 here.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Carried {
    pub edid: String,
    pub plugin: String,
    pub form: u32,
    pub count: i64,
}

/// An NPC of the editor's own (docs/design/online-server.md §26.269).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Body {
    /// The point it stands at (`points`); empty: nowhere.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub point: String,
    /// How far from there it walks; 0: it stands.
    #[serde(skip_serializing_if = "is_zero")]
    pub wander: i64,
    /// It can be killed, and is back after so many seconds.
    #[serde(skip_serializing_if = "is_false")]
    pub mortal: bool,
    #[serde(skip_serializing_if = "is_zero")]
    pub respawn: i64,
    /// It runs from who attacks it, and does not fight back.
    #[serde(skip_serializing_if = "is_false")]
    pub coward: bool,
    /// The NPC of the game whose race, sex, face, voice, skills and health it has.
    pub like: Record,
    /// What it wears and carries; none: as `like` does.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<Carried>,
    /// Its level and its full health; 0: as `like` has (docs/design/online-server.md
    /// §26.280).
    #[serde(skip_serializing_if = "is_zero")]
    pub level: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub health: i64,
    /// The points it goes to after `point`, one after another and back to it, with `wait`
    /// seconds at each; none: it stays.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub route: Vec<String>,
    #[serde(skip_serializing_if = "is_zero")]
    pub wait: i64,
    /// Who kills it may take what it has, every time.
    #[serde(skip_serializing_if = "is_false")]
    pub loot: bool,
}

impl Body {
    /// The points it goes by.
    pub fn points(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.point).chain(&self.route).filter(|p| !p.is_empty())
    }

    pub fn points_mut(&mut self) -> impl Iterator<Item = &mut String> {
        std::iter::once(&mut self.point).chain(&mut self.route)
    }
}

/// The most points of an NPC's route, but for the one it stands at; its highest level and
/// the most health [design].
pub const ROUTE_MAX: usize = 32;
pub const LEVEL_MAX: i64 = 100;
pub const HEALTH_MAX: i64 = 100_000;

/// The things an NPC of the editor's own carries, at most [design].
pub const CARRIED_MAX: usize = 32;

impl Npc {
    pub fn own(&self) -> bool {
        self.body.is_some()
    }

    /// Its record's number, plugin and Editor ID follow from the rest when it is an own one.
    pub fn settle(&mut self) {
        if self.own() {
            self.npc = format!("MPE_{}", self.key);
            self.plugin = crate::plugin::NAME.into();
            self.npc_form = self.form + crate::plugin::BODY;
        }
    }

    /// The plugins its records are of, but for this one.
    pub fn plugins(&self) -> Vec<&str> {
        match &self.body {
            None => vec![&self.plugin],
            Some(b) => std::iter::once(&b.like.plugin).chain(b.items.iter().filter(|i| items::own(&i.edid).is_none()).map(|i| &i.plugin)).map(String::as_str).collect(),
        }
    }

    /// Whether both are of one record: an own one is known by its name, for its number is
    /// each plugin's to give.
    pub fn same_record(&self, other: &Npc) -> bool {
        match (self.own(), other.own()) {
            (true, true) => self.key == other.key,
            (false, false) => self.npc_form == other.npc_form && self.plugin.eq_ignore_ascii_case(&other.plugin),
            _ => false,
        }
    }

    /// The same but for its numbers.
    pub fn same_as(&self, other: &Npc) -> bool {
        let bare = |n: &Npc| Npc { form: 0, npc_form: if n.own() { 0 } else { n.npc_form }, ..n.clone() };
        bare(self) == bare(other)
    }

    /// Take the spaces around its texts away.
    pub fn trim(&mut self) {
        for w in [&mut self.name, &mut self.greeting, &mut self.status_say, &mut self.status_answer] {
            w.trim();
        }
    }
}

/// A quest: a file of `quests/`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Quest {
    pub id: String,
    /// A draft: on no server and in no plugin.
    #[serde(skip_serializing_if = "is_false")]
    pub off: bool,
    pub kind: Kind,
    /// Who gives it, and who takes it in when that is another (`talk`: who is talked to).
    pub giver: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub receiver: String,
    /// The goal: an item, or what is killed (an Editor ID, a part of one, or a shown name).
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
    /// Who may take it, and when again: fields of its own file.
    #[serde(flatten)]
    pub terms: Terms,
    #[serde(skip_serializing_if = "is_zero")]
    pub caps: i64,
    #[serde(skip_serializing_if = "is_zero")]
    pub xp: i64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<(String, i64)>,
    /// Perks given at the end, by Editor ID: one rank more of each.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub perks: Vec<String>,
    /// Its topics' Editor IDs.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub offer: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub to: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub done: String,
    /// The conversation ends with the answer at that topic; else all that the NPC has is
    /// listed again.
    #[serde(skip_serializing_if = "is_false")]
    pub offer_bye: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub to_bye: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub done_bye: bool,
    pub form: u32,
    /// Who changed it last, and when (UTC, `2026-12-23 18:05`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub author: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub edited: String,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub name: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub item_name: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub target_name: Words,
    /// The lines: what the player says and what is answered, at each topic.
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub offer_say: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub offer_answer: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub to_say: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub to_answer: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub done_say: Words,
    #[serde(skip_serializing_if = "Words::is_empty")]
    pub done_answer: Words,
    /// A diagram's: the node it begins at, and all of them.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub nodes: Vec<Node>,
    /// A closed dungeon's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dungeon: Option<Dungeon>,
}

/// A topic of a quest, by what choosing it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Offer,
    To,
    Done,
    /// A diagram's: opening a talk (its node's place in the list), and one of its answers.
    Ask(usize),
    Answer(usize, usize),
}

/// One thing the player may say, and what is answered.
#[derive(Debug, Clone, PartialEq)]
pub struct Topic<'a> {
    pub part: Part,
    /// Its number in the plugin; its line's is the next one.
    pub form: u32,
    pub edid: &'a str,
    /// The key of the NPC who answers.
    pub who: &'a str,
    pub say: &'a Words,
    /// Said one after the other.
    pub answer: Vec<&'a Words>,
    /// The conversation ends with the answer.
    pub leaves: bool,
    /// It does so and moves the quest or a thing: never what a plain leaving (Tab) says.
    pub acts: bool,
    /// The topics listed after it, and no other: a diagram's answers where its talk goes on.
    /// None: all that the NPC has.
    pub then: Vec<u32>,
}

/// The longest id: a character keeps `q.<id>.n`, and the topics' Editor IDs hold it.
pub const ID_MAX: usize = 32;

/// Names Windows keeps for its devices: no file can have one, with any extension.
fn device(id: &str) -> bool {
    matches!(id, "con" | "prn" | "aux" | "nul") || id.strip_prefix("com").or_else(|| id.strip_prefix("lpt")).is_some_and(|n| n.len() == 1 && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `id` can name a quest or an NPC, and its file.
pub fn good_id(id: &str) -> bool {
    !device(id) && (1..=ID_MAX).contains(&id.len()) && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && !id.starts_with('_')
}

/// An id made of any text: `GSSunnySmiles` is `gssunnysmiles`, `Ten hides!` is `ten_hides`.
pub fn id_of(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let latin = latin(c);
        if latin.is_empty() && !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        out.push_str(&latin);
    }
    out.truncate(ID_MAX);
    out.trim_matches('_').to_string()
}

/// `c` in the letters of an id; a Cyrillic letter by its usual Latin ones.
fn latin(c: char) -> String {
    const CYRILLIC: [(char, &str); 37] = [
        ('а', "a"), ('б', "b"), ('в', "v"), ('г', "g"), ('д', "d"), ('е', "e"), ('ё', "e"), ('ж', "zh"), ('з', "z"), ('и', "i"),
        ('й', "y"), ('к', "k"), ('л', "l"), ('м', "m"), ('н', "n"), ('о', "o"), ('п', "p"), ('р', "r"), ('с', "s"), ('т', "t"),
        ('у', "u"), ('ф', "f"), ('х', "h"), ('ц', "c"), ('ч', "ch"), ('ш', "sh"), ('щ', "sch"), ('ы', "y"), ('э', "e"), ('ю', "yu"),
        ('я', "ya"), ('ъ', ""), ('ь', ""), ('і', "i"), ('ї', "yi"), ('є', "ye"), ('ґ', "g"),
    ];
    let c = c.to_lowercase().next().unwrap_or(c);
    if c.is_ascii_alphanumeric() {
        return c.to_string();
    }
    CYRILLIC.iter().find(|(k, _)| *k == c).map(|(_, v)| v.to_string()).unwrap_or_default()
}

impl Quest {
    /// A new quest `id` of `giver`, with the topics' Editor IDs it keeps for good.
    pub fn new(id: &str, giver: &str) -> Quest {
        let mut q = Quest { id: id.into(), giver: giver.into(), off: true, count: 1, terms: Terms { cooldown: 3600, ..Default::default() }, ..Default::default() };
        q.settle();
        q
    }

    /// Put in order what follows from the rest: a topic for each part the kind has and none
    /// for the others, no goal of another kind's.
    pub fn settle(&mut self) {
        self.terms.settle();
        if self.kind == Kind::Graph {
            // Only what a diagram has: the rest is in its nodes.
            let whole = std::mem::take(self);
            *self = Quest {
                id: whole.id,
                off: whole.off,
                kind: Kind::Graph,
                terms: whole.terms,
                form: whole.form,
                author: whole.author,
                edited: whole.edited,
                name: whole.name,
                start: whole.start,
                nodes: whole.nodes,
                ..Default::default()
            };
            return self.settle_graph();
        }
        self.start.clear();
        self.nodes.clear();
        if self.kind == Kind::Dungeon {
            self.dungeon.get_or_insert_with(Dungeon::new).settle();
            // Its difficulties pay.
            (self.caps, self.xp) = (0, 0);
            self.receiver.clear();
        } else {
            self.dungeon = None;
        }
        for part in [Part::Offer, Part::To, Part::Done] {
            let has = match part {
                // The notice board alone may give a dungeon.
                Part::Offer => self.kind != Kind::Dungeon || !self.giver.is_empty(),
                Part::To => self.kind == Kind::Talk,
                // A talk ends at the talk, and a dungeon as it is cleared, unless the giver is
                // to hear of it (`done` set).
                _ => match self.kind {
                    Kind::Talk => !self.done.is_empty(),
                    Kind::Dungeon => !self.done.is_empty() && !self.giver.is_empty(),
                    _ => true,
                },
            };
            let made = format!("MPE_{}_{}", self.id, match part { Part::Offer => "Offer", Part::To => "To", _ => "Done" });
            let topic = match part {
                Part::Offer => &mut self.offer,
                Part::To => &mut self.to,
                _ => &mut self.done,
            };
            if !has {
                topic.clear();
            } else if topic.is_empty() {
                *topic = made;
            }
        }
        if !matches!(self.kind, Kind::Fetch | Kind::Deliver) {
            self.item.clear();
            self.item_name = Words::default();
        }
        if self.kind != Kind::Kill {
            self.target.clear();
            self.part.clear();
            self.names.clear();
            self.party = false;
        }
        if matches!(self.kind, Kind::Talk | Kind::Dungeon) {
            self.count = 0;
        } else {
            self.count = self.count.max(1);
        }
    }

    /// Take the spaces around its texts away.
    pub fn trim(&mut self) {
        for w in [
            &mut self.name,
            &mut self.item_name,
            &mut self.target_name,
            &mut self.offer_say,
            &mut self.offer_answer,
            &mut self.to_say,
            &mut self.to_answer,
            &mut self.done_say,
            &mut self.done_answer,
        ]
        .into_iter()
        .chain(self.nodes.iter_mut().flat_map(Node::texts_mut))
        .chain(self.dungeon.iter_mut().flat_map(Dungeon::texts_mut))
        {
            w.trim();
        }
    }

    /// For a talk and a dungeon: whether its giver hears of it at the end.
    pub fn set_back(&mut self, back: bool) {
        self.done = if back { format!("MPE_{}_Done", self.id) } else { String::new() };
    }

    /// Its topics, with the two sides' lines.
    pub fn topics(&self) -> Vec<Topic<'_>> {
        let mut out = Vec::new();
        if self.kind == Kind::Graph {
            let answers = |n: &Node| n.answers.iter().map(|a| a.form).collect::<Vec<_>>();
            for (i, n) in self.nodes.iter().enumerate().filter(|(_, n)| n.kind == Step::Talk) {
                if !n.ask.is_empty() {
                    out.push(Topic { part: Part::Ask(i), form: n.form, edid: &n.topic, who: &n.npc, say: &n.ask, answer: vec![&n.line], leaves: false, acts: false, then: answers(n) });
                }
                for (k, a) in n.answers.iter().enumerate() {
                    let next = self.node(&a.next).filter(|_| !a.bye && self.goes_on(n, &a.next));
                    let answer = [Some(&a.reply), next.map(|t| &t.line)].into_iter().flatten().filter(|w| !w.is_empty()).collect();
                    out.push(Topic { part: Part::Answer(i, k), form: a.form, edid: &a.topic, who: &n.npc, say: &a.say, answer, leaves: a.leaves(), acts: a.leaves() && a.acts(), then: next.map(answers).unwrap_or_default() });
                }
            }
            return out;
        }
        let taker = if self.receiver.is_empty() { &self.giver } else { &self.receiver };
        let done_by = if self.kind == Kind::Talk { &self.giver } else { taker };
        for (part, edid, who, say, answer, leaves) in [
            (Part::Offer, &self.offer, &self.giver, &self.offer_say, &self.offer_answer, self.offer_bye),
            (Part::To, &self.to, taker, &self.to_say, &self.to_answer, self.to_bye),
            (Part::Done, &self.done, done_by, &self.done_say, &self.done_answer, self.done_bye),
        ] {
            if !edid.is_empty() {
                out.push(Topic { part, form: self.topic_form(part), edid, who, say, answer: vec![answer], leaves, acts: leaves, then: Vec::new() });
            }
        }
        out
    }

    /// Who is in it.
    pub fn people(&self) -> impl Iterator<Item = &str> {
        [&self.giver, &self.receiver].into_iter().chain(self.nodes.iter().map(|n| &n.npc)).map(String::as_str).filter(|k| !k.is_empty())
    }

    pub fn people_mut(&mut self) -> impl Iterator<Item = &mut String> {
        [&mut self.giver, &mut self.receiver].into_iter().chain(self.nodes.iter_mut().map(|n| &mut n.npc)).filter(|k| !k.is_empty())
    }

    /// The Editor IDs of the items it asks for, takes and gives.
    pub fn things(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.item).chain(self.items.iter().map(|i| &i.0)).filter(|e| !e.is_empty()).chain(self.nodes.iter().flat_map(Node::things))
    }

    pub fn things_mut(&mut self) -> impl Iterator<Item = &mut String> {
        std::iter::once(&mut self.item).chain(self.items.iter_mut().map(|i| &mut i.0)).chain(self.nodes.iter_mut().flat_map(Node::things_mut))
    }

    /// The numbers it keeps, each the first of [`STEP`] in a row.
    fn forms_mut(&mut self) -> impl Iterator<Item = &mut u32> {
        std::iter::once(&mut self.form).chain(self.nodes.iter_mut().filter(|n| n.kind == Step::Talk).flat_map(|n| std::iter::once(&mut n.form).chain(n.answers.iter_mut().map(|a| &mut a.form))))
    }

    fn forms(&self) -> impl Iterator<Item = u32> + '_ {
        std::iter::once(self.form).chain(self.nodes.iter().filter(|n| n.kind == Step::Talk).flat_map(|n| std::iter::once(n.form).chain(n.answers.iter().map(|a| a.form))))
    }

    /// Give its numbers up: it gets others ([`Book::settle_forms`]).
    pub fn drop_forms(&mut self) {
        self.forms_mut().for_each(|f| *f = 0);
    }

    /// Be the quest `id`, not in any file yet: with topics and numbers of its own.
    pub fn become_new(&mut self, id: &str) {
        let back = matches!(self.kind, Kind::Talk | Kind::Dungeon) && !self.done.is_empty();
        self.drop_forms();
        self.id = id.into();
        (self.offer, self.to, self.done) = Default::default();
        for n in &mut self.nodes {
            n.topic.clear();
            n.answers.iter_mut().for_each(|a| a.topic.clear());
        }
        if back {
            self.set_back(true);
        }
        self.settle();
    }

    /// The number of a simple quest's topic in the plugin; its line's is the next one.
    pub(crate) fn topic_form(&self, part: Part) -> u32 {
        self.form
            + match part {
                Part::Done => 2,
                Part::To => 4,
                _ => 0,
            }
    }

    /// The same but for who changed it and when.
    pub fn same_as(&self, other: &Quest) -> bool {
        let bare = |q: &Quest| {
            let mut q = Quest { author: String::new(), edited: String::new(), ..q.clone() };
            q.drop_forms();
            q
        };
        bare(self) == bare(other)
    }
}

/// A key for an NPC of the editor's own called `name`: none that a record of the game's gives
/// ([`Book::npc_for`]), for it is known by it.
pub fn own_key(name: &str) -> String {
    let id = id_of(&format!("own {name}"));
    if id == "own" { "own_npc".into() } else { id }
}

/// The numbers a plugin gives out here: above those an editor of the game's own gives a new
/// plugin first, in steps of eight.
const FORMS: std::ops::Range<u32> = 0x1000..0xFF_FFF0;
const STEP: u32 = 8;

fn fnv1a(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// The first number of a free row for `what`, by its name.
fn free_form(taken: &BTreeSet<u32>, what: &str) -> u32 {
    let places = (FORMS.end - FORMS.start) / STEP;
    let first = fnv1a(what) % places;
    (0..places).map(|i| FORMS.start + (first + i) % places * STEP).find(|f| !taken.contains(f)).unwrap_or(FORMS.start)
}

/// `id`, or `or` when it can name nothing, with a number when that is `taken`.
fn free_name(id: &str, or: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = if good_id(id) { id } else { or };
    if !taken(base) {
        return base.into();
    }
    let short: String = base.chars().take(ID_MAX - 4).collect();
    (2..).map(|n| format!("{short}_{n}")).find(|i| !taken(i)).expect("a number is free")
}

/// Who goes by a point ([`Book::by_point`]).
#[derive(Debug, Clone, Copy)]
pub enum By<'a> {
    Quest(&'a Quest),
    Npc(&'a Npc),
    Row(&'a rows::Id),
    Site(&'a Site),
    Chest(&'a Chest),
}

/// All the quests, NPCs and points of a package.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Book {
    pub npcs: BTreeMap<String, Npc>,
    pub quests: BTreeMap<String, Quest>,
    /// Places of the world (`points`).
    pub points: BTreeMap<String, Point>,
    /// The closed dungeons' places (`sites`).
    pub sites: BTreeMap<String, Site>,
    /// The containers put into the world (`chests`).
    pub chests: BTreeMap<String, Chest>,
    /// The items of the authors' own (`items`).
    pub items: BTreeMap<String, Item>,
    /// The folder of `quests/` each quest is in; one that is in none is not named.
    pub folders: BTreeMap<String, String>,
    /// Ids of quests taken out: characters may still have them, so none is given again.
    pub retired: BTreeSet<String>,
    /// The server's rules: loot, merchants, events, safe zones, respawn points (`rows`).
    pub rows: BTreeMap<rows::Id, Row>,
}

impl Book {
    /// The numbers for `what` (`quest:<id>`, `npc:<key>`, `item:<id>`): picked by its name, the next free
    /// ones when they are another's.
    pub fn free_form(&self, what: &str) -> u32 {
        let taken: BTreeSet<u32> = self.quests.values().flat_map(Quest::forms).chain(self.npcs.values().map(|n| n.form)).chain(self.items.values().map(|i| i.form)).collect();
        free_form(&taken, what)
    }

    /// Give numbers to whatever has none or another's (two people's files put together).
    /// The names of those that changed.
    pub fn settle_forms(&mut self) -> Vec<String> {
        let good = |f: u32| FORMS.contains(&f) && f.is_multiple_of(STEP);
        let mut seen = BTreeSet::new();
        let mut changed = Vec::new();
        // First those that keep theirs, so that a new number is nobody's.
        let mut lost: Vec<(String, String, &mut u32)> = Vec::new();
        for (key, n) in &mut self.npcs {
            if !good(n.form) || !seen.insert(n.form) {
                lost.push((key.clone(), format!("npc:{key}"), &mut n.form));
            }
        }
        for (id, q) in &mut self.quests {
            for (i, f) in q.forms_mut().enumerate() {
                if !good(*f) || !seen.insert(*f) {
                    // A quest's own is by its name alone, as it was before there were diagrams.
                    lost.push((id.clone(), if i == 0 { format!("quest:{id}") } else { format!("quest:{id}:{i}") }, f));
                }
            }
        }
        for (id, i) in &mut self.items {
            if !good(i.form) || !seen.insert(i.form) {
                lost.push((id.clone(), format!("item:{id}"), &mut i.form));
            }
        }
        for (name, what, form) in lost {
            *form = free_form(&seen, &what);
            seen.insert(*form);
            if changed.last() != Some(&name) {
                changed.push(name);
            }
        }
        self.npcs.values_mut().for_each(Npc::settle);
        changed
    }

    /// A free id like `id`: itself, or with a number.
    pub fn free_id(&self, id: &str) -> String {
        let taken = |i: &str| self.quests.contains_key(i) || self.retired.contains(i);
        if good_id(id) && !taken(id) {
            return id.into();
        }
        let base: String = if id.is_empty() { "quest".into() } else { id.chars().take(ID_MAX - 4).collect() };
        (2..).map(|n| format!("{base}_{n}")).find(|i| !taken(i)).expect("a number is free")
    }

    /// Who goes by the point `id`: the quests with a node there, then the own NPCs who
    /// stand there, then the server's rules, the dungeons' places and the containers.
    pub fn by_point<'a>(&'a self, id: &'a str) -> impl Iterator<Item = By<'a>> {
        let quests = self.quests.values().filter(move |q| q.nodes.iter().flat_map(Node::points).any(|p| p == id)).map(By::Quest);
        let npcs = self.npcs.values().filter(move |n| n.body.as_ref().is_some_and(|b| b.points().any(|p| p == id))).map(By::Npc);
        quests.chain(npcs).chain(self.rows.iter().filter(move |(_, r)| r.points().any(|p| p == id)).map(|(i, _)| By::Row(i))).chain(self.sites.values().filter(move |s| s.points().any(|p| p == id)).map(By::Site)).chain(self.chests.values().filter(move |c| c.point == id).map(By::Chest))
    }

    /// The dungeons in the place `id`.
    pub fn by_site<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Quest> {
        self.quests.values().filter(move |q| q.dungeon.as_ref().is_some_and(|d| d.places.iter().any(|p| p == id)))
    }

    /// A free id for a place called `name`.
    pub fn free_site(&self, name: &str) -> String {
        free_name(&id_of(name), "place", |i| self.sites.contains_key(i))
    }

    /// Give the place `from` an id like `to`, for its dungeons too; its new id.
    pub fn rename_site(&mut self, from: &str, to: &str) -> String {
        let Some(mut s) = self.sites.remove(from) else { return from.into() };
        let id = self.free_site(to);
        for p in self.quests.values_mut().filter_map(|q| q.dungeon.as_mut()).flat_map(|d| &mut d.places).filter(|p| *p == from) {
            p.clone_from(&id);
        }
        s.id.clone_from(&id);
        self.sites.insert(id.clone(), s);
        id
    }

    /// A free id for a container called `name`.
    pub fn free_chest(&self, name: &str) -> String {
        free_name(&id_of(name), "chest", |i| self.chests.contains_key(i))
    }

    /// Give the container `from` an id like `to`; its new id.
    pub fn rename_chest(&mut self, from: &str, to: &str) -> String {
        let Some(mut c) = self.chests.remove(from) else { return from.into() };
        let id = self.free_chest(to);
        c.id.clone_from(&id);
        self.chests.insert(id.clone(), c);
        id
    }

    /// The containers the loot preset `name` fills.
    pub fn by_loot<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Chest> {
        self.chests.values().filter(move |c| c.loot.trim().eq_ignore_ascii_case(name))
    }

    /// Who asks for the item `id` of the authors' own, takes it, gives it or has it: quests,
    /// NPCs of the editor's own and loot presets.
    pub fn by_item<'a>(&'a self, id: &'a str) -> impl Iterator<Item = By<'a>> {
        let is = move |e: &str| items::own(e).is_some_and(|i| i.eq_ignore_ascii_case(id));
        let quests = self.quests.values().filter(move |q| q.things().any(|e| is(e))).map(By::Quest);
        let npcs = self.npcs.values().filter(move |n| n.body.as_ref().is_some_and(|b| b.items.iter().any(|i| is(&i.edid)))).map(By::Npc);
        let rows = self.rows.iter().filter(move |((s, _), r)| *s == Sort::Loot && r.list("items").iter().any(|l| l.split_whitespace().next().is_some_and(is))).map(|(i, _)| By::Row(i));
        quests.chain(npcs).chain(rows)
    }

    /// A free id for an item called `name`.
    pub fn free_item(&self, name: &str) -> String {
        free_name(&id_of(name), "item", |i| self.items.contains_key(i))
    }

    /// An item of the authors' own called `name`: its id.
    pub fn new_item(&mut self, name: Words) -> String {
        let id = self.free_item(name.shown(Lang::En));
        let form = self.free_form(&format!("item:{id}"));
        self.items.insert(id.clone(), Item { id: id.clone(), name, form, ..Default::default() });
        id
    }

    /// Give the item `from` an id like `to`, for all who go by it too; its new id. Its Editor
    /// ID is another then: only for one that is on no server yet.
    pub fn rename_item(&mut self, from: &str, to: &str) -> String {
        let Some(mut i) = self.items.remove(from) else { return from.into() };
        let id = self.free_item(to);
        let (new, is) = (Item::edid_of(&id), |e: &str| items::own(e).is_some_and(|i| i.eq_ignore_ascii_case(from)));
        for e in self.quests.values_mut().flat_map(Quest::things_mut).chain(self.npcs.values_mut().filter_map(|n| n.body.as_mut()).flat_map(|b| &mut b.items).map(|i| &mut i.edid)).filter(|e| is(e)) {
            e.clone_from(&new);
        }
        for (_, r) in self.rows.iter_mut().filter(|((s, _), _)| *s == Sort::Loot) {
            let called = |l: &String| l.split_whitespace().next().filter(|e| is(e)).map(|e| l.replacen(e, &new, 1));
            if r.list("items").iter().any(|l| called(l).is_some()) {
                let list = r.list("items").iter().map(|l| called(l).unwrap_or_else(|| l.clone())).collect();
                r.set_list("items", list);
            }
        }
        i.id.clone_from(&id);
        self.items.insert(id.clone(), i);
        id
    }

    /// A free id for a point called `name`.
    pub fn free_point(&self, name: &str) -> String {
        free_name(&id_of(name), "point", |i| self.points.contains_key(i))
    }

    /// Give the point `from` an id like `to`, for all who go by it too; its new id.
    pub fn rename_point(&mut self, from: &str, to: &str) -> String {
        let Some(mut p) = self.points.remove(from) else { return from.into() };
        let id = self.free_point(to);
        let nodes = self.quests.values_mut().flat_map(|q| &mut q.nodes).flat_map(Node::points_mut);
        for at in nodes.chain(self.npcs.values_mut().filter_map(|n| n.body.as_mut()).flat_map(Body::points_mut)).filter(|p| *p == from) {
            at.clone_from(&id);
        }
        self.rows.values_mut().for_each(|r| r.rename_point(from, &id));
        for s in self.sites.values_mut().flat_map(Site::spots_mut).filter(|s| *s == from) {
            s.clone_from(&id);
        }
        for c in self.chests.values_mut().filter(|c| c.point == from) {
            c.point.clone_from(&id);
        }
        p.id.clone_from(&id);
        self.points.insert(id.clone(), p);
        id
    }

    /// A free name for a row of `sort` called about `name`.
    pub fn free_row(&self, sort: Sort, name: &str) -> String {
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(70).collect();
        let base = if sort.one_word() { name.split_whitespace().collect::<Vec<_>>().join("-") } else { name };
        let base = if base.is_empty() { sort.word().to_string() } else { base };
        // The server takes two names that differ in case for one.
        let taken = |n: &str| rows::of(&self.rows, sort).any(|(t, _)| t.eq_ignore_ascii_case(n));
        if !taken(&base) {
            return base;
        }
        (2..).map(|n| if sort.one_word() { format!("{base}-{n}") } else { format!("{base} {n}") }).find(|n| !taken(n)).expect("a number is free")
    }

    /// Call the row `from` by another name, in the rows that go by it too; its new name.
    pub fn rename_row(&mut self, from: &rows::Id, to: &str) -> String {
        let Some(mut row) = self.rows.remove(from) else { return from.1.clone() };
        let (sort, old) = from;
        let name = self.free_row(*sort, to);
        match sort {
            Sort::Loot => {
                let is = |g: &str| g.trim().eq_ignore_ascii_case(old);
                for (_, r) in self.rows.iter_mut().filter(|((s, _), _)| *s == Sort::Vendor) {
                    if r.list("goods").iter().any(|g| is(g)) {
                        let new = r.list("goods").iter().map(|g| if is(g) { name.clone() } else { g.clone() }).collect();
                        r.set_list("goods", new);
                    }
                }
                for (_, r) in self.rows.iter_mut().filter(|((s, _), _)| *s == Sort::Event) {
                    if r.list("loot").iter().any(|l| l.rsplit_once(':').is_some_and(|(_, p)| is(p))) {
                        let new = r.list("loot").iter().map(|l| l.rsplit_once(':').filter(|(_, p)| is(p)).map_or_else(|| l.clone(), |(c, _)| format!("{c}: {name}"))).collect();
                        r.set_list("loot", new);
                    }
                }
                for (_, r) in self.rows.iter_mut().filter(|((s, _), r)| *s == Sort::Capture && is(r.text("loot"))) {
                    r.set("loot", &name);
                }
                for t in self.quests.values_mut().filter_map(|q| q.dungeon.as_mut()).flat_map(|d| &mut d.tiers).filter(|t| is(&t.loot)) {
                    t.loot.clone_from(&name);
                }
                for c in self.chests.values_mut().filter(|c| is(&c.loot)) {
                    c.loot.clone_from(&name);
                }
            }
            Sort::Event => {
                let is = |g: &str| g.trim().eq_ignore_ascii_case(old);
                for (_, r) in self.rows.iter_mut().filter(|((s, _), _)| *s == Sort::Event) {
                    if r.list("needs").iter().any(|l| l.rsplit_once(':').is_some_and(|(e, _)| is(e))) {
                        let new = r.list("needs").iter().map(|l| l.rsplit_once(':').filter(|(e, _)| is(e)).map_or_else(|| l.clone(), |(_, w)| format!("{name}:{w}"))).collect();
                        r.set_list("needs", new);
                    }
                }
            }
            // Its name is what players read.
            Sort::Zone | Sort::Respawn => row.set("name", &name),
            Sort::Vendor | Sort::Capture => {}
        }
        self.rows.insert((*sort, name.clone()), row);
        name
    }

    /// The NPC for a record, made when there is none: its key.
    pub fn npc_for(&mut self, edid: &str, plugin: &str, form: u32, name: Words) -> String {
        if let Some(n) = self.npcs.values().find(|n| !n.own() && n.npc_form == form && n.plugin.eq_ignore_ascii_case(plugin)) {
            return n.key.clone();
        }
        let key = self.free_key(&id_of(if edid.is_empty() { &name.en } else { edid }));
        self.add_npc(key, Npc { npc: edid.into(), plugin: plugin.into(), npc_form: form, name, ..Default::default() })
    }

    /// An NPC of the editor's own who looks as `like` does: its key.
    pub fn new_npc(&mut self, like: Record, name: Words) -> String {
        let key = self.free_key(&own_key(name.shown(Lang::En)));
        self.add_npc(key, Npc { name, body: Some(Body { like, respawn: 600, ..Default::default() }), ..Default::default() })
    }

    /// Call the NPC `from` by another name, in its quests too; its new key.
    pub fn rename_npc(&mut self, from: &str, to: &str) -> String {
        let Some(mut n) = self.npcs.remove(from) else { return from.into() };
        let key = self.free_key(to);
        for k in self.quests.values_mut().flat_map(Quest::people_mut).filter(|k| *k == from) {
            k.clone_from(&key);
        }
        n.key.clone_from(&key);
        if !n.status.is_empty() {
            n.status = format!("MPE_{key}_Status");
        }
        n.settle();
        self.npcs.insert(key.clone(), n);
        key
    }

    /// A free key like `id`: itself, or with a number.
    pub fn free_key(&self, id: &str) -> String {
        free_name(id, "npc", |k| self.npcs.contains_key(k))
    }

    fn add_npc(&mut self, key: String, npc: Npc) -> String {
        let mut npc = Npc {
            status: format!("MPE_{key}_Status"),
            form: self.free_form(&format!("npc:{key}")),
            greeting: Words::new("Hello there. Something you need?", "Здравствуй. Что-то нужно?"),
            status_say: Words::new("How do your jobs stand?", "Как там твои поручения?"),
            status_answer: Words::new("Let me remind you.", "Давай напомню."),
            key: key.clone(),
            ..npc
        };
        npc.settle();
        self.npcs.insert(key.clone(), npc);
        key
    }

    /// The quests that are on (not drafts).
    pub fn live(&self) -> impl Iterator<Item = &Quest> {
        self.quests.values().filter(|q| !q.off)
    }

    /// Take a quest out for good.
    pub fn remove(&mut self, id: &str) {
        if self.quests.remove(id).is_some() {
            self.folders.remove(id);
            self.retired.insert(id.into());
        }
    }
}

/// The time now as a quest's `edited` has it, in UTC.
pub fn now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    stamp(secs)
}

fn stamp(secs: u64) -> String {
    // The day's civil date (days from 1970, eras of 400 years from March).
    let z = secs / 86_400 + 719_468;
    let (era, doe) = (z / 146_097, z % 146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + u64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", secs / 3600 % 24, secs / 60 % 60)
}

/// Quests sent to another author in one file, with their NPCs and points.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Bundle {
    /// The file says what it is, for a reader that finds another.
    pub nvf_quests: u32,
    pub folders: BTreeMap<String, String>,
    pub npcs: Vec<Npc>,
    pub quests: Vec<Quest>,
    pub points: Vec<Point>,
    pub sites: Vec<Site>,
    pub items: Vec<Item>,
}

/// 2: diagrams (`graph`), which an editor of 1 cannot read. 3: NPCs of the editor's own.
/// 4: their level, health and route. 5: a quest's terms (`terms`) and perks as a reward.
/// 6: closed dungeons and their places (`dungeon`, `sites`). 7: things to use (`use`).
/// 8: items of the authors' own (`items`).
pub const BUNDLE_VERSION: u32 = 8;

/// What putting in a quest of a bundle would do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Incoming {
    New,
    Same,
    /// The quest is here and says something else.
    Differs,
    /// A quest of that id was taken out here.
    Retired,
}

impl Bundle {
    /// The quests `ids` of `book`, and who gives and takes them.
    pub fn of<'a>(book: &Book, ids: impl IntoIterator<Item = &'a str>) -> Bundle {
        let quests: Vec<Quest> = ids.into_iter().filter_map(|id| book.quests.get(id).cloned()).collect();
        let people: BTreeSet<&str> = quests.iter().flat_map(Quest::people).collect();
        let npcs: Vec<Npc> = people.iter().filter_map(|k| book.npcs.get(*k).cloned()).collect();
        let places: BTreeSet<&String> = quests.iter().filter_map(|q| q.dungeon.as_ref()).flat_map(|d| &d.places).collect();
        let sites: Vec<Site> = places.into_iter().filter_map(|s| book.sites.get(s).cloned()).collect();
        let stands = npcs.iter().filter_map(|n| n.body.as_ref()).flat_map(Body::points).map(String::as_str);
        let points: BTreeSet<&str> = quests.iter().flat_map(|q| &q.nodes).flat_map(Node::points).map(String::as_str).chain(stands).chain(sites.iter().flat_map(Site::points)).collect();
        let things: BTreeSet<&str> = quests.iter().flat_map(Quest::things).chain(npcs.iter().filter_map(|n| n.body.as_ref()).flat_map(|b| &b.items).map(|i| &i.edid)).filter_map(|e| items::own(e)).collect();
        Bundle {
            nvf_quests: BUNDLE_VERSION,
            items: things.into_iter().filter_map(|i| book.items.get(i).cloned()).collect(),
            points: points.into_iter().filter_map(|p| book.points.get(p).cloned()).collect(),
            folders: quests.iter().filter_map(|q| Some((q.id.clone(), book.folders.get(&q.id)?.clone()))).collect(),
            npcs,
            quests,
            sites,
        }
    }

    pub fn read(text: &str) -> Result<Bundle, String> {
        let b: Bundle = toml::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())?;
        match b.nvf_quests {
            0 => Err("not a file of quests saved by this editor".into()),
            v if v > BUNDLE_VERSION => Err(format!("made by a newer editor (its form is {v}, this one reads {BUNDLE_VERSION})")),
            _ => match b.quests.iter().map(|q| &q.id).chain(b.npcs.iter().map(|n| &n.key)).chain(b.points.iter().map(|p| &p.id)).chain(b.sites.iter().map(|s| &s.id)).chain(b.items.iter().map(|i| &i.id)).find(|i| !good_id(i)) {
                Some(bad) => Err(format!("a name in it cannot be a file's: {bad:?}")),
                None => Ok(b),
            },
        }
    }

    pub fn look(&self, book: &Book, quest: &Quest) -> Incoming {
        match book.quests.get(&quest.id) {
            None if book.retired.contains(&quest.id) => Incoming::Retired,
            None => Incoming::New,
            Some(mine) if mine.same_as(&self.renamed(book, quest)) => Incoming::Same,
            Some(_) => Incoming::Differs,
        }
    }

    /// `quest` with its people called as `book` calls the same records.
    fn renamed(&self, book: &Book, quest: &Quest) -> Quest {
        let key = |k: &str| {
            let theirs = self.npcs.iter().find(|n| n.key == k)?;
            book.npcs.values().find(|n| n.same_record(theirs)).map(|n| n.key.clone())
        };
        let mut q = quest.clone();
        for k in q.people_mut() {
            if let Some(mine) = key(k) {
                *k = mine;
            }
        }
        q
    }

    /// Put quest `id` into `book`, in place of the one there. An NPC the book has keeps its
    /// own words; one it lacks comes with the quest.
    pub fn put(&self, book: &mut Book, id: &str) {
        let Some(quest) = self.quests.iter().find(|q| q.id == id) else { return };
        for k in quest.people() {
            let Some(theirs) = self.npcs.iter().find(|n| n.key == k) else { continue };
            if book.npcs.values().any(|n| n.same_record(theirs)) {
                continue;
            }
            if book.npcs.contains_key(&theirs.key) {
                // Another record under the same name: this one takes a name of its own.
                let key = book.free_key(&id_of(&theirs.npc));
                book.add_npc(key.clone(), theirs.clone());
                let made = book.npcs.get_mut(&key).expect("made above");
                *made = Npc { key: made.key.clone(), status: made.status.clone(), form: made.form, ..theirs.clone() };
            } else {
                book.npcs.insert(theirs.key.clone(), theirs.clone());
            }
        }
        let mut q = self.renamed(book, quest);
        q.settle();
        if let Some(mine) = book.quests.get(id) {
            q.form = mine.form;
        }
        if let Some(f) = self.folders.get(id).filter(|f| good_folder(f)) {
            book.folders.insert(id.into(), f.clone());
        }
        book.retired.remove(id);
        // Its places and the points it goes by, where this book has none of that name.
        let places: Vec<Site> = q.dungeon.iter().flat_map(|d| &d.places).filter(|s| !book.sites.contains_key(*s)).filter_map(|s| self.sites.iter().find(|t| t.id == *s)).cloned().collect();
        let stands = q.people().filter_map(|k| book.npcs.get(k)?.body.as_ref()).flat_map(Body::points);
        let wanted: BTreeSet<String> = q.nodes.iter().flat_map(Node::points).chain(stands).cloned().chain(places.iter().flat_map(Site::points).map(str::to_string)).collect();
        for p in self.points.iter().filter(|p| p.fits() && wanted.contains(&p.id)) {
            book.points.entry(p.id.clone()).or_insert_with(|| p.clone());
        }
        // The same for the items of the authors' own.
        let carried = q.people().filter_map(|k| book.npcs.get(k)?.body.as_ref()).flat_map(|b| &b.items).map(|i| &i.edid);
        let things: BTreeSet<String> = q.things().chain(carried).filter_map(|e| items::own(e)).map(str::to_string).collect();
        for i in self.items.iter().filter(|i| things.contains(&i.id)) {
            book.items.entry(i.id.clone()).or_insert_with(|| i.clone());
        }
        book.sites.extend(places.into_iter().map(|s| (s.id.clone(), s)));
        book.quests.insert(id.into(), q);
        book.settle_forms();
    }
}

/// Whether `f` can be a folder of `quests/` (one level; empty: none).
pub fn good_folder(f: &str) -> bool {
    f.is_empty() || good_id(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book() -> Book {
        let mut b = Book::default();
        let k = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::new("Sunny", ""));
        assert_eq!(k, "gssunnysmiles");
        let mut q = Quest::new("hides", &k);
        q.item = "GeckoHide".into();
        q.name = Words::new("Hides", "Шкуры");
        q.items = vec![("Stimpak".into(), 2)];
        q.perks = vec!["Toughness".into()];
        q.form = b.free_form("quest:hides");
        b.quests.insert("hides".into(), q);
        b
    }

    #[test]
    fn a_time_in_words() {
        assert_eq!(stamp(0), "1970-01-01 00:00");
        assert_eq!(stamp(1_709_210_096), "2024-02-29 12:34");
        assert_eq!(stamp(1_798_051_935), "2026-12-23 18:52");
    }

    #[test]
    fn ids_are_made_of_names() {
        assert_eq!(id_of("Десять шкур гекко!"), "desyat_shkur_gekko");
        assert_eq!(id_of("  Ten -- hides "), "ten_hides");
        assert_eq!(id_of("???"), "");
        assert!(id_of(&"щ".repeat(40)).len() <= ID_MAX);
        assert!(good_id("a_1") && !good_id("A") && !good_id("_a") && !good_id("a/b") && !good_id(""));
        let mut b = book();
        assert_eq!(b.free_id("hides"), "hides_2");
        b.remove("hides");
        assert_eq!(b.free_id("hides"), "hides_2", "an id taken out is not given again");
    }

    #[test]
    fn a_quest_is_the_same_after_its_file() {
        let b = book();
        let text = toml::to_string(&b.quests["hides"]).unwrap();
        assert!(text.contains("items = [[\"Stimpak\", 2]]") && text.contains("perks = [\"Toughness\"]"), "{text}");
        assert!(!text.contains("match") && !text.contains("offer_say"), "nothing empty is written: {text}");
        assert_eq!(toml::from_str::<Quest>(&text).unwrap(), b.quests["hides"]);
        // Its terms are fields of its own, each on a line of the file.
        let mut q = b.quests["hides"].clone();
        q.terms = Terms { level: 3, after: "word".into(), faction: "*".into(), cooldown: 60, cooldown_shared: true, group: true, group_min: 3 };
        let text = toml::to_string(&q).unwrap();
        for line in ["level = 3", "after = \"word\"", "faction = \"*\"", "cooldown = 60", "cooldown_shared = true", "group = true", "group_min = 3"] {
            assert!(text.lines().any(|l| l == line), "{line}: {text}");
        }
        assert_eq!(toml::from_str::<Quest>(&text).unwrap(), q);
        assert_eq!(serde_json::from_str::<Quest>(&serde_json::to_string(&q).unwrap()).unwrap(), q);
        let npc = &b.npcs["gssunnysmiles"];
        assert_eq!(&toml::from_str::<Npc>(&toml::to_string(npc).unwrap()).unwrap(), npc);
    }

    #[test]
    fn a_kind_has_its_topics() {
        let mut q = book().quests["hides"].clone();
        assert_eq!((q.offer.as_str(), q.to.as_str(), q.done.as_str()), ("MPE_hides_Offer", "", "MPE_hides_Done"));
        q.kind = Kind::Talk;
        q.receiver = "doc".into();
        q.set_back(false);
        q.settle();
        assert_eq!((q.to.as_str(), q.done.as_str(), q.item.as_str(), q.count), ("MPE_hides_To", "", "", 0));
        q.set_back(true);
        let who: Vec<_> = q.topics().iter().map(|t| (t.part, t.who.to_string())).collect();
        assert_eq!(who, [(Part::Offer, "gssunnysmiles".into()), (Part::To, "doc".into()), (Part::Done, "gssunnysmiles".into())]);
        q.kind = Kind::Deliver;
        q.settle();
        assert_eq!(q.topics().last().unwrap().who, "doc", "a delivery is turned in at its receiver");
    }

    #[test]
    fn numbers_stay_and_never_meet() {
        let mut b = book();
        let first = b.quests["hides"].form;
        assert_eq!(b.free_form("npc:other"), Book::default().free_form("npc:other"), "by the name alone");
        // Another author's quest that came with the same numbers.
        let mut q = Quest::new("other", "gssunnysmiles");
        q.form = first;
        b.quests.insert("other".into(), q);
        assert_eq!(b.settle_forms(), ["other"]);
        assert_eq!(b.quests["hides"].form, first);
        assert_ne!(b.quests["other"].form, first);
        assert!(b.settle_forms().is_empty());
    }

    #[test]
    fn quests_go_to_another_author_and_back() {
        let mine = book();
        let text = toml::to_string(&Bundle::of(&mine, ["hides"])).unwrap();
        let sent = Bundle::read(&text).unwrap();
        assert!(Bundle::read("a = 1").is_err());
        // The other has the same NPC under another name and one of its own under this one.
        let mut theirs = Book::default();
        let mut sunny = mine.npcs["gssunnysmiles"].clone();
        sunny.key = "sunny".into();
        theirs.npcs.insert("sunny".into(), sunny);
        assert_eq!(sent.look(&theirs, &sent.quests[0]), Incoming::New);
        sent.put(&mut theirs, "hides");
        assert_eq!(theirs.quests["hides"].giver, "sunny");
        assert_eq!(theirs.npcs.len(), 1);
        assert_eq!(sent.look(&theirs, &sent.quests[0]), Incoming::Same);
        theirs.quests.get_mut("hides").unwrap().caps = 5;
        assert_eq!(sent.look(&theirs, &sent.quests[0]), Incoming::Differs);
        theirs.remove("hides");
        assert_eq!(sent.look(&theirs, &sent.quests[0]), Incoming::Retired);
        // An NPC of the same name that is another record.
        let mut third = Book::default();
        third.npcs.insert("gssunnysmiles".into(), Npc { key: "gssunnysmiles".into(), plugin: "Mod.esp".into(), npc_form: 7, form: 0x2000, ..Default::default() });
        sent.put(&mut third, "hides");
        assert_eq!(third.quests["hides"].giver, "gssunnysmiles_2");
        assert_eq!(third.npcs["gssunnysmiles_2"].status, "MPE_gssunnysmiles_2_Status");
    }
}
