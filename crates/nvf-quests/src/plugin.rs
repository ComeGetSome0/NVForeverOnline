//! `OnlineQuests.esp`: the quests' topics and lines, written from the [`Book`].
//!
//! What a topic does is not in the plugin: the server's Lua gates each topic and hears of
//! its choice by its Editor ID (docs/design/online-server.md §26.203, §26.205). So a topic
//! has one line with no condition and no result script. Each NPC with topics gets one
//! greeting that offers them all, of a quest of this plugin's whose priority (100) puts it
//! before the masters' own; each line offers them again, so a player turns in one quest and
//! takes the next in one conversation. While a diagram's talk goes on, its line offers the
//! node's answers alone. The records' layouts are docs/spec-notes/dialogue.md's
//! (§1.1, §2.1) and esm.md's; only names and numbers of the game's own records are written,
//! none of its content.

use crate::model::{Book, Lang, Npc, Part, Words};

/// The subtitle of an answer in a diagram that the NPC says nothing to.
const SILENCE: &str = "...";
use fnv_util::text::CodePage;

pub const NAME: &str = "OnlineQuests.esp";
/// FalloutNV.esm's topic GREETING [observed: `fnvtool esm inventory FalloutNV.esm`].
const GREETING: u32 = 0x0000_00C8;
const GAME: &str = "FalloutNV.esm";
/// The plugin's own quest, whose lines all of them are.
const TALK: u32 = 0x800;
/// Records' form version, as most of FalloutNV.esm's have [observed: esm.md].
const FORM_VERSION: u16 = 15;

/// The code page a plugin's text in `l` is written in.
pub fn page(l: Lang) -> CodePage {
    match l {
        Lang::En => CodePage::Windows1252,
        Lang::Ru => CodePage::Windows1251,
    }
}

/// The lines of a text box: each is one subtitle of the answer.
pub fn responses(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

fn sub(out: &mut Vec<u8>, sig: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(sig);
    out.extend_from_slice(&(data.len() as u16).to_le_bytes());
    out.extend_from_slice(data);
}

/// What follows a line: a choice of topics, or the conversation's end.
enum Says<'a> {
    Offers(&'a [u32]),
    Leaves,
}

/// A topic to write: whose (its place among the people), its number and its lines.
struct Line<'a> {
    at: usize,
    form: u32,
    edid: &'a str,
    say: String,
    answer: String,
    leaves: bool,
    then: Vec<u32>,
}

/// The plugin's bytes as they are put together, with the count of records and groups.
struct Writer {
    page: CodePage,
    lang: Lang,
    /// The plugin's own index in its FormIDs: how many masters it has.
    own: u32,
    count: i32,
}

impl Writer {
    fn text(&self, s: &str) -> Result<Vec<u8>, String> {
        let mut b = self.page.encode(s).ok_or_else(|| format!("{s:?} has a letter that the game's text in {:?} cannot hold", self.lang.code()))?;
        b.push(0);
        if b.len() > u16::MAX as usize {
            return Err(format!("a line is too long: {} letters", b.len()));
        }
        Ok(b)
    }

    fn record(&mut self, sig: &[u8; 4], form: u32, body: &[u8]) -> Vec<u8> {
        self.count += 1;
        let mut out = sig.to_vec();
        for n in [body.len() as u32, 0, form, 0] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&FORM_VERSION.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(body);
        out
    }

    fn group(&mut self, label: [u8; 4], kind: i32, body: &[u8]) -> Vec<u8> {
        self.count += 1;
        let mut out = b"GRUP".to_vec();
        out.extend_from_slice(&(24 + body.len() as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(body);
        out
    }

    /// A line of `speaker` and what comes after it. A topic's line is also
    /// linked from GREETING (Link From): it is offered after another plugin's greeting of
    /// that NPC too, which may be the one said.
    fn info(&mut self, form: u32, speaker: u32, text: &str, says: Says<'_>, topic: bool) -> Result<Vec<u8>, String> {
        let mut b = Vec::new();
        // Its third byte: Goodbye, the actor leaves the dialogue after the line.
        let (goodbye, choices) = match says {
            Says::Offers(choices) => (0, choices),
            Says::Leaves => (1, &[][..]),
        };
        sub(&mut b, b"DATA", &[0, 0, goodbye, 0]);
        sub(&mut b, b"QSTI", &(self.own << 24 | TALK).to_le_bytes());
        for (i, line) in responses(text).into_iter().enumerate() {
            // Emotion neutral at 50, the response's number, no sound.
            let mut trdt = [0u8; 24];
            trdt[4] = 50;
            trdt[12] = i as u8 + 1;
            sub(&mut b, b"TRDT", &trdt);
            sub(&mut b, b"NAM1", &self.text(line)?);
            sub(&mut b, b"NAM2", &[0]);
            sub(&mut b, b"NAM3", &[0]);
        }
        for t in choices {
            sub(&mut b, b"TCLT", &t.to_le_bytes());
        }
        if topic {
            sub(&mut b, b"TCLF", &GREETING.to_le_bytes());
        }
        // Its two result scripts, empty.
        let mut script = [0u8; 20];
        script[18] = 1;
        sub(&mut b, b"SCHR", &script);
        sub(&mut b, b"NEXT", &[]);
        sub(&mut b, b"SCHR", &script);
        sub(&mut b, b"ANAM", &speaker.to_le_bytes());
        Ok(self.record(b"INFO", form, &b))
    }

    /// A topic, `say` as the player's choice, with its one line.
    fn topic(&mut self, form: u32, edid: &str, say: &str, line: &[u8]) -> Result<Vec<u8>, String> {
        let mut b = Vec::new();
        sub(&mut b, b"EDID", &self.text(edid)?);
        sub(&mut b, b"FULL", &self.text(say.trim())?);
        sub(&mut b, b"PNAM", &50f32.to_le_bytes());
        sub(&mut b, b"DATA", &[0, 0]);
        let mut out = self.record(b"DIAL", form, &b);
        out.extend(self.group(form.to_le_bytes(), 7, line));
        Ok(out)
    }
}

/// The plugin of `book`'s quests in `lang`; `None`: it has none that is on. `order` is the
/// load order's plugins, by which its masters are put.
pub fn write(book: &Book, lang: Lang, order: &[String]) -> Result<Option<Vec<u8>>, String> {
    let said = |w: &Words, what: String| match w.shown(lang) {
        "" => Err(format!("{what} has no text")),
        t => Ok(t.to_string()),
    };
    // Who speaks: the topics each NPC has, in the quests' order.
    let mut people: Vec<(&Npc, Vec<u32>)> = Vec::new();
    let mut lines = Vec::new();
    for q in book.live() {
        for t in q.topics() {
            let npc = book.npcs.get(t.who).ok_or_else(|| format!("the quest {} has an NPC that is not here: {:?}", q.id, t.who))?;
            let at = people.iter().position(|(n, _)| n.key == npc.key).unwrap_or_else(|| {
                people.push((npc, Vec::new()));
                people.len() - 1
            });
            people[at].1.push(t.form);
            let answer = t.answer.iter().map(|w| w.shown(lang)).filter(|w| !w.is_empty()).collect::<Vec<_>>().join("\n");
            let answer = match (t.part, answer.is_empty()) {
                (_, false) => answer,
                // Every line has a subtitle: the NPC only looks.
                (Part::Answer(..), true) => SILENCE.to_string(),
                _ => return Err(format!("the quest {}: the answer has no text", q.id)),
            };
            lines.push(Line { at, form: t.form, edid: t.edid, say: said(t.say, format!("the quest {}: what the player says", q.id))?, answer, leaves: t.leaves, then: t.then });
        }
    }
    if people.is_empty() {
        return Ok(None);
    }
    let gives: Vec<bool> = people.iter().map(|(n, _)| !n.status.is_empty() && book.live().any(|q| q.giver == n.key)).collect();
    // The masters: the game, and the plugins its people are of, in the load order.
    let mut masters = vec![GAME.to_string()];
    let place = |m: &String| order.iter().position(|o| o.eq_ignore_ascii_case(m)).unwrap_or(usize::MAX);
    let mut others: Vec<String> = Vec::new();
    for (n, _) in &people {
        if !n.plugin.eq_ignore_ascii_case(GAME) && !others.iter().any(|o| o.eq_ignore_ascii_case(&n.plugin)) {
            others.push(n.plugin.clone());
        }
    }
    others.sort_by_key(|m| (place(m), m.to_lowercase()));
    masters.extend(others);
    let mut w = Writer { page: page(lang), lang, own: masters.len() as u32, count: 0 };
    let own = w.own << 24;
    let speaker = |n: &Npc| {
        let index = masters.iter().position(|m| m.eq_ignore_ascii_case(&n.plugin)).expect("put above") as u32;
        index << 24 | (n.npc_form & 0xFF_FFFF)
    };
    let choices: Vec<Vec<u32>> = people
        .iter()
        .zip(&gives)
        .map(|((n, topics), status)| topics.iter().copied().chain(status.then_some(n.form + 1)).map(|t| own | t).collect())
        .collect();

    let mut topics = Vec::new();
    for l in &lines {
        // After a line that ends the conversation nothing is offered; in the middle of a
        // diagram's talk, its answers alone.
        let then: Vec<u32> = l.then.iter().map(|t| own | t).collect();
        let after = match (l.leaves, then.is_empty()) {
            (true, _) => Says::Leaves,
            (false, true) => Says::Offers(&choices[l.at]),
            (false, false) => Says::Offers(&then),
        };
        let line = w.info(own | (l.form + 1), speaker(people[l.at].0), &l.answer, after, true)?;
        topics.extend(w.topic(own | l.form, l.edid, &l.say, &line)?);
    }
    let mut hellos = Vec::new();
    for (at, (n, _)) in people.iter().enumerate() {
        let hello = said(&n.greeting, format!("{}'s greeting", n.npc))?;
        hellos.extend(w.info(own | n.form, speaker(n), &hello, Says::Offers(&choices[at]), false)?);
        if gives[at] {
            let say = said(&n.status_say, format!("{}'s topic on how the quests stand", n.npc))?;
            let answer = said(&n.status_answer, format!("{}'s answer on how the quests stand", n.npc))?;
            let line = w.info(own | (n.form + 2), speaker(n), &answer, Says::Offers(&choices[at]), true)?;
            topics.extend(w.topic(own | (n.form + 1), &n.status, &say, &line)?);
        }
    }
    let mut b = Vec::new();
    sub(&mut b, b"EDID", b"OnlineQuestsTalk\0");
    // Start game enabled, priority 100, its script's delay (it has none) 5 s.
    let mut data = vec![1, 100, 0, 0];
    data.extend_from_slice(&5f32.to_le_bytes());
    sub(&mut b, b"DATA", &data);
    let talk = w.record(b"QUST", own | TALK, &b);
    let mut body = w.group(*b"QUST", 0, &talk);
    let mut dial = w.group(GREETING.to_le_bytes(), 7, &hellos);
    dial.extend(topics);
    body.extend(w.group(*b"DIAL", 0, &dial));

    // HEDR counts the records and groups after it [observed: esm.md].
    let next = book.live().map(|q| q.form).chain(lines.iter().map(|l| l.form)).chain(people.iter().map(|(n, _)| n.form)).max().unwrap_or(TALK) + 8;
    let mut h = Vec::new();
    let mut hedr = 1.34f32.to_le_bytes().to_vec();
    hedr.extend_from_slice(&w.count.to_le_bytes());
    hedr.extend_from_slice(&next.to_le_bytes());
    sub(&mut h, b"HEDR", &hedr);
    for m in &masters {
        sub(&mut h, b"MAST", &w.text(m)?);
        sub(&mut h, b"DATA", &[0; 8]);
    }
    let mut out = w.record(b"TES4", 0, &h);
    out.extend(body);
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Kind, Quest};
    use fnv_esm::plugin::Plugin;
    use fnv_esm::raw::{visit_records, Record};

    fn records(p: &Plugin) -> Vec<&Record> {
        let mut out = Vec::new();
        visit_records(&p.nodes[1..], &mut |r, _| out.push(r));
        out
    }

    fn texts(r: &Record, sig: &[u8; 4], page: CodePage) -> Vec<String> {
        r.subrecords().unwrap().iter().filter(|s| &s.sig == sig).map(|s| page.decode_z(&s.data)).collect()
    }

    fn words(q: &mut Quest) {
        for (w, t) in [(&mut q.offer_say, "Work?"), (&mut q.offer_answer, "Yes.\nTen hides."), (&mut q.to_say, "Word"), (&mut q.to_answer, "Thanks"), (&mut q.done_say, "Here"), (&mut q.done_answer, "Good")] {
            *w = Words::new(t, "");
        }
        q.off = false;
    }

    fn book() -> Book {
        let mut b = Book::default();
        let sunny = b.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::default());
        let own = b.npc_for("MPTrader", "MPTown.esp", 0x801, Words::default());
        let mut q = Quest::new("hides", &sunny);
        q.receiver = own;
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
    fn the_plugin_has_each_topic_and_a_greeting() {
        let b = book();
        let bytes = write(&b, Lang::Ru, &["FalloutNV.esm".into(), "MPTown.esp".into()]).unwrap().unwrap();
        let p = Plugin::parse(&bytes, NAME.into()).unwrap();
        assert_eq!(p.to_bytes(), bytes);
        assert_eq!(p.header.masters.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["FalloutNV.esm", "MPTown.esp"]);
        let stats = fnv_esm::inventory::stats_json(&p);
        assert_eq!(stats["hedr_matches_records_plus_groups_minus_one"], true, "{stats}");
        let all = records(&p);
        let page = page(Lang::Ru);
        let topics: Vec<String> = all.iter().filter(|r| r.sig_str() == "DIAL").flat_map(|r| texts(r, b"EDID", page)).collect();
        // `talk` has one NPC for both parts; the draft has nothing; the trader gives none, so no status.
        assert_eq!(topics, ["MPE_hides_Offer", "MPE_hides_Done", "MPE_talk_Offer", "MPE_talk_To", "MPE_gssunnysmiles_Status"]);
        assert_eq!(texts(all.iter().find(|r| r.sig_str() == "DIAL").unwrap(), b"FULL", page), ["Есть работа?"]);
        let offer = all.iter().find(|r| r.header.form_id == 2 << 24 | (b.quests["hides"].form + 1)).unwrap();
        assert_eq!(texts(offer, b"NAM1", page), ["Yes.", "Ten hides."], "a line of the box is a subtitle");
        let subs = offer.subrecords().unwrap();
        assert_eq!(subs.iter().filter(|s| &s.sig == b"TRDT").map(|s| s.data[12]).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(subs.iter().filter(|s| &s.sig == b"TCLT").count(), 4, "her two offers, the talk and the status");
        let after = |r: &Record| r.subrecords().unwrap().iter().filter(|s| &s.sig == b"TCLF").count();
        assert_eq!(all.iter().filter(|r| r.sig_str() == "INFO").map(|r| after(r)).sum::<usize>(), 5, "each topic, no greeting");
        let done = all.iter().find(|r| r.header.form_id == 2 << 24 | (b.quests["hides"].form + 3)).unwrap();
        let anam = |r: &Record| r.subrecords().unwrap().iter().find(|s| &s.sig == b"ANAM").map(|s| u32::from_le_bytes(s.data[..4].try_into().unwrap()));
        assert_eq!((anam(offer), anam(done)), (Some(0x0010_4E84), Some(0x0100_0801)), "each by its own master");
        // No number twice.
        let mut forms: Vec<u32> = all.iter().map(|r| r.header.form_id).collect();
        let n = forms.len();
        forms.sort();
        forms.dedup();
        assert_eq!(forms.len(), n);
    }

    #[test]
    fn what_cannot_be_written_is_said() {
        let mut b = book();
        b.quests.get_mut("talk").unwrap().to_answer = Words::default();
        assert!(write(&b, Lang::En, &[]).unwrap_err().contains("the quest talk: the answer has no text"));
        b.quests.get_mut("talk").unwrap().to_answer = Words::new("日本", "");
        assert!(write(&b, Lang::En, &[]).unwrap_err().contains("cannot hold"));
        b.quests.clear();
        assert_eq!(write(&b, Lang::En, &[]).unwrap(), None);
    }
}
