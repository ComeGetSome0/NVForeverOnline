//! What the quests' people say: the topics and lines of the [`Book`], for the server that
//! says them (docs/design/online-server.md §26.276). No plugin holds them: the server puts
//! them on its running game and sends each player the words of the talk it is in.
//!
//! What a topic does is not here: the server's Lua gates each topic and hears of its choice
//! by its Editor ID (§26.203, §26.205). So a topic has one line with no condition. Each NPC
//! with topics has one greeting that offers them all, and each line offers them again, so a
//! player turns in one quest and takes the next in one conversation. While a diagram's talk
//! goes on, its line offers the node's answers alone.

use crate::model::{Book, Lang, Npc, Part, Words};

/// The subtitle of an answer in a diagram that the NPC says nothing to.
const SILENCE: &str = "...";

/// A line: its number, what is said, a subtitle each, and what comes after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub form: u32,
    /// Whose: its place among the [`Talk::people`].
    pub who: usize,
    pub says: Vec<String>,
    /// The topics offered after it, by their numbers.
    pub offers: Vec<u32>,
    /// It ends the conversation.
    pub leaves: bool,
    /// It does so and moves the quest or a thing: Tab never says it.
    pub acts: bool,
}

/// A topic: its number, the name the Lua knows it by, what the player says, and its line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Topic {
    pub form: u32,
    pub edid: String,
    pub say: String,
    pub line: Line,
}

/// Everything the quests' people say. The numbers are the book's own ([`crate::model`]).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Talk {
    /// Who speaks: the plugin the NPC is of, and its number there.
    pub people: Vec<(String, u32)>,
    pub greetings: Vec<Line>,
    pub topics: Vec<Topic>,
}

/// The lines of a text box: each is one subtitle of the answer.
pub fn responses(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

impl Talk {
    /// What the people of `book` say in `lang`. An error names what has no text, or a letter
    /// the game's font for `lang` does not have.
    pub fn of(book: &Book, lang: Lang) -> Result<Talk, String> {
        let page = crate::plugin::page(lang);
        let writable = |s: &str| match page.encode(s) {
            Some(_) => Ok(()),
            None => Err(format!("{s:?} has a letter that the game's text in {:?} cannot hold", lang.code())),
        };
        let said = |w: &Words, what: &dyn Fn() -> String| match w.shown(lang) {
            "" => Err(format!("{} has no text", what())),
            t => writable(t).map(|()| t.trim().to_string()),
        };
        let says = |t: &str| responses(t).into_iter().map(str::to_string).collect::<Vec<_>>();
        // Who speaks: the topics each NPC has, in the quests' order.
        let mut people: Vec<(&Npc, Vec<u32>)> = Vec::new();
        let mut topics = Vec::new();
        for q in book.live() {
            for t in q.topics() {
                let npc = book.npcs.get(t.who).ok_or_else(|| format!("the quest {} has an NPC that is not here: {:?}", q.id, t.who))?;
                let who = people.iter().position(|(n, _)| n.key == npc.key).unwrap_or_else(|| {
                    people.push((npc, Vec::new()));
                    people.len() - 1
                });
                people[who].1.push(t.form);
                let answer = t.answer.iter().map(|w| w.shown(lang)).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("\n");
                writable(&answer)?;
                let answer = match (t.part, says(&answer)) {
                    // Every line has a subtitle: the NPC only looks.
                    (Part::Answer(..), a) if a.is_empty() => vec![SILENCE.to_string()],
                    (_, a) if a.is_empty() => return Err(format!("the quest {}: the answer has no text", q.id)),
                    (_, a) => a,
                };
                let say = said(t.say, &|| format!("the quest {}: what the player says", q.id))?;
                topics.push(Topic { form: t.form, edid: t.edid.to_string(), say, line: Line { form: t.form + 1, who, says: answer, offers: t.then, leaves: t.leaves, acts: t.acts } });
            }
        }
        // Those made here greet with no quest too, and that is all.
        for n in book.npcs.values().filter(|n| n.own()) {
            if !people.iter().any(|(p, _)| p.key == n.key) {
                people.push((n, Vec::new()));
            }
        }
        // Whoever gives quests also tells how they stand.
        let mut choices: Vec<Vec<u32>> = Vec::new();
        for (who, (n, own)) in people.iter().enumerate() {
            let mut all = own.clone();
            if !n.status.is_empty() && book.live().any(|q| q.giver == n.key) {
                all.push(n.form + 1);
                let say = said(&n.status_say, &|| format!("{}'s topic on how the quests stand", n.npc))?;
                let answer = said(&n.status_answer, &|| format!("{}'s answer on how the quests stand", n.npc))?;
                topics.push(Topic { form: n.form + 1, edid: n.status.clone(), say, line: Line { form: n.form + 2, who, says: says(&answer), offers: Vec::new(), leaves: false, acts: false } });
            }
            choices.push(all);
        }
        // After a line that ends the conversation nothing is offered; in the middle of a
        // diagram's talk, its answers alone; else all the NPC has.
        for t in &mut topics {
            if t.line.leaves {
                t.line.offers.clear();
            } else if t.line.offers.is_empty() {
                t.line.offers.clone_from(&choices[t.line.who]);
            }
        }
        let mut greetings = Vec::new();
        for (who, (n, _)) in people.iter().enumerate() {
            let hello = said(&n.greeting, &|| format!("{}'s greeting", n.npc))?;
            greetings.push(Line { form: n.form, who, says: says(&hello), offers: choices[who].clone(), leaves: choices[who].is_empty(), acts: false });
        }
        Ok(Talk { people: people.iter().map(|(n, _)| (n.plugin.clone(), n.npc_form)).collect(), greetings, topics })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Quest, Record};

    fn words(q: &mut Quest) {
        for (w, t) in [(&mut q.offer_say, "Work?"), (&mut q.offer_answer, "Yes.\n\n Ten hides."), (&mut q.to_say, "Word"), (&mut q.to_answer, "Thanks"), (&mut q.done_say, "Here"), (&mut q.done_answer, "Good")] {
            *w = Words::new(t, "");
        }
        q.off = false;
    }

    fn book() -> Book {
        let mut b = Book::default();
        let sunny = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::default());
        let trader = b.npc_for("MPTrader", "MPTown.esp", 0x801, Words::default());
        let mut q = Quest::new("hides", &sunny);
        q.receiver = trader;
        words(&mut q);
        q.offer_say.ru = "Есть работа?".into();
        b.quests.insert("hides".into(), q);
        let mut q = Quest::new("talk", &sunny);
        q.kind = Kind::Talk;
        q.set_back(false);
        q.settle();
        words(&mut q);
        b.quests.insert("talk".into(), q);
        let mut draft = Quest::new("draft", "nobody");
        draft.off = true;
        b.quests.insert("draft".into(), draft);
        b.settle_forms();
        b
    }

    #[test]
    fn each_topic_and_a_greeting() {
        let b = book();
        let t = Talk::of(&b, Lang::Ru).unwrap();
        // `talk` has one NPC for both parts; the draft has nothing; the trader gives none, so no status.
        assert_eq!(t.topics.iter().map(|t| t.edid.as_str()).collect::<Vec<_>>(), ["MPE_hides_Offer", "MPE_hides_Done", "MPE_talk_Offer", "MPE_talk_To", "MPE_gssunnysmiles_Status"]);
        assert_eq!(t.people, [("FalloutNV.esm".to_string(), 0x104E84), ("MPTown.esp".to_string(), 0x801)]);
        let offer = &t.topics[0];
        assert_eq!((offer.say.as_str(), offer.form, offer.line.form), ("Есть работа?", b.quests["hides"].form, b.quests["hides"].form + 1));
        assert_eq!(offer.line.says, ["Yes.", "Ten hides."], "a line of the box is a subtitle");
        assert_eq!((offer.line.who, t.topics[1].line.who), (0, 1));
        // Her two offers, the talk's end and the status, after each of her lines.
        assert_eq!(offer.line.offers.len(), 4);
        assert_eq!((&t.greetings[0].offers, &t.topics[4].line.offers), (&offer.line.offers, &offer.line.offers));
        assert_eq!(t.greetings[1].offers, [t.topics[1].form]);
        // No number twice.
        let mut forms: Vec<u32> = t.greetings.iter().map(|l| l.form).chain(t.topics.iter().flat_map(|t| [t.form, t.line.form])).collect();
        let n = forms.len();
        forms.sort();
        forms.dedup();
        assert_eq!(forms.len(), n);
    }

    #[test]
    fn a_simple_quest_s_answer_ends_the_talk_when_told_to() {
        let mut b = book();
        b.quests.get_mut("hides").unwrap().offer_bye = true;
        let t = Talk::of(&b, Lang::En).unwrap();
        assert_eq!(t.topics.iter().map(|t| t.line.leaves).collect::<Vec<_>>(), [true, false, false, false, false]);
        assert!(t.topics.iter().all(|t| t.line.acts == t.line.leaves), "it takes the quest: no plain leaving");
        assert!(t.topics[0].line.offers.is_empty() && !t.topics[1].line.offers.is_empty());
    }

    #[test]
    fn one_with_no_quest_greets_and_leaves() {
        let mut b = Book::default();
        let ivan = b.new_npc(Record { edid: "Like".into(), plugin: "FalloutNV.esm".into(), form: 0x104C7F }, Words::new("Ivan", "Иван"));
        let t = Talk::of(&b, Lang::En).unwrap();
        assert_eq!((t.greetings.len(), t.topics.len(), t.people[0].1), (1, 0, b.npcs[&ivan].npc_form));
        assert!(t.greetings[0].leaves && !t.greetings[0].says.is_empty());
    }

    #[test]
    fn what_cannot_be_said_is_told() {
        let mut b = book();
        b.quests.get_mut("talk").unwrap().to_answer = Words::default();
        assert!(Talk::of(&b, Lang::En).unwrap_err().contains("the quest talk: the answer has no text"));
        b.quests.get_mut("talk").unwrap().to_answer = Words::new("日本", "");
        assert!(Talk::of(&b, Lang::En).unwrap_err().contains("cannot hold"));
        b.quests.clear();
        assert_eq!(Talk::of(&b, Lang::En), Ok(Talk::default()));
    }
}
