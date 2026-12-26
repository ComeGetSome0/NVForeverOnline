//! What is wrong with the quests, before the server says so: an error keeps them from being
//! saved, a warning does not.

use crate::data::{Game, What};
use crate::folder::Folder;
use crate::model::{Book, Kind, Lang, Quest, Words};
use crate::plugin;

/// Topics one package may gate (engine/nvf-lua/src/api.rs, `TOPICS_MAX`).
const TOPICS_MAX: usize = 128;
/// Quests done once that a character may keep: each takes one of its 64 variables
/// (`VARS_MAX`) for good, and those under way take two.
const ONCE_MAX: usize = 40;
/// The longest line that is read easily: a choice in the list, a subtitle [design].
const SAY_LONG: usize = 80;
const ANSWER_LONG: usize = 150;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The quest it is of; none: of them all.
    pub quest: Option<String>,
    pub error: bool,
    /// In English and in Russian.
    pub text: Words,
}

struct Out {
    quest: Option<String>,
    list: Vec<Problem>,
    /// This computer lacks a plugin the server has: a record not found may be in it.
    unsure: bool,
}

impl Out {
    fn add(&mut self, error: bool, en: String, ru: String) {
        self.list.push(Problem { quest: self.quest.clone(), error, text: Words { en, ru } });
    }
    fn error(&mut self, en: impl Into<String>, ru: impl Into<String>) {
        self.add(true, en.into(), ru.into());
    }
    fn warn(&mut self, en: impl Into<String>, ru: impl Into<String>) {
        self.add(false, en.into(), ru.into());
    }

    /// The game's data has no such thing.
    fn unknown(&mut self, en: impl Into<String>, ru: impl Into<String>) {
        self.add(!self.unsure, en.into(), ru.into());
    }

    /// A text players read: there, in the server's language, and writable in the plugin.
    fn text(&mut self, w: &Words, lang: Lang, en: &str, ru: &str) {
        if w.is_empty() {
            return self.error(format!("{en}: no text"), format!("{ru}: нет текста"));
        }
        if w.of(lang).trim().is_empty() {
            let l = lang.code();
            self.warn(format!("{en}: no text in the server's language ({l}), the other one is shown"), format!("{ru}: нет текста на языке сервера ({l}), покажем другой"));
        }
        if let Some(c) = w.shown(lang).chars().find(|c| *c != '\n' && !plugin::page(lang).encodable(&c.to_string())) {
            self.error(format!("{en}: the game cannot show {c:?}"), format!("{ru}: игра не покажет символ {c:?}"));
        }
    }
}

/// Everything wrong in `book`; `game`: the records there are, once they are read.
pub fn check(book: &Book, folder: &Folder, lang: Lang, game: Option<&Game>) -> Vec<Problem> {
    // A server's plugins that are not on this author's computer.
    let ours = |n: &&String| !n.eq_ignore_ascii_case(plugin::NAME);
    let lacks: Vec<&String> = match (&folder.place.remote, &folder.place.plugins, game) {
        (Some(_), Some(named), Some(g)) => named.iter().filter(ours).filter(|n| !g.order.iter().any(|o| o.eq_ignore_ascii_case(n))).collect(),
        _ => Vec::new(),
    };
    let mut out = Out { quest: None, list: Vec::new(), unsure: !lacks.is_empty() };
    if !lacks.is_empty() {
        let l = lacks.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ");
        out.warn(format!("The server has plugins that are not on this computer, so their NPCs and items cannot be picked or checked here: {l}. The game fetches them when it joins the server"), format!("На сервере есть плагины, которых нет на этом компьютере, их NPC и предметы здесь не выбрать и не проверить: {l}. Игра скачает их, когда зайдёт на сервер"));
    }
    for q in book.quests.values() {
        out.quest = Some(q.id.clone());
        let first = out.list.len();
        quest(&mut out, q, book, lang, game);
        // A draft goes nowhere: what it lacks stops nothing.
        if q.off {
            for p in &mut out.list[first..] {
                p.error = false;
            }
        }
    }
    out.quest = None;
    for n in book.npcs.values() {
        let gives = book.live().any(|q| q.giver == n.key);
        if !book.live().any(|q| q.topics().iter().any(|t| t.2 == n.key)) {
            continue;
        }
        let who = if n.name.is_empty() { &n.npc } else { n.name.shown(lang) };
        out.text(&n.greeting, lang, &format!("{who}, greeting"), &format!("{who}, приветствие"));
        if gives && !n.status.is_empty() {
            out.text(&n.status_say, lang, &format!("{who}, the question about the jobs"), &format!("{who}, вопрос о поручениях"));
            out.text(&n.status_answer, lang, &format!("{who}, the answer about the jobs"), &format!("{who}, ответ о поручениях"));
        }
        if let Some(g) = game {
            match g.npc(&n.plugin, n.npc_form) {
                None => out.unknown(format!("{who}: {} has no such NPC, or that plugin is not on the server", n.plugin), format!("{who}: в {} нет такого NPC, или этого плагина нет на сервере", n.plugin)),
                Some(e) if !e.placed => out.warn(format!("{who} is not placed in the world by hand: players may not meet this one"), format!("{who} не стоит в мире: игроки могут его не встретить")),
                _ => {}
            }
        }
    }
    let rows: usize = folder.package.rows.iter().filter(|(id, _)| !book.quests.contains_key(*id)).map(|(_, n)| n).sum();
    let topics = rows + book.live().map(|q| q.topics().len()).sum::<usize>() + book.npcs.values().filter(|n| !n.status.is_empty()).count();
    if topics > TOPICS_MAX {
        out.error(format!("{topics} dialogue topics: the server takes {TOPICS_MAX}"), format!("Тем диалога {topics}, а сервер принимает не больше {TOPICS_MAX}"));
    }
    let once = book.live().filter(|q| q.cooldown == 0).count();
    if once > ONCE_MAX {
        out.warn(format!("{once} quests are done once: a character keeps each for good and has room for about {ONCE_MAX}"), format!("Разовых квестов {once}: персонаж помнит каждый навсегда, а места примерно на {ONCE_MAX}"));
    }
    if folder.place.server || folder.place.remote.is_some() {
        let p = &folder.package;
        if !p.there {
            // A server at an address says nothing of itself until it has answered once.
            if folder.place.remote.is_none() {
                out.error("The server has no scripts\\quests package: install the server's build first", "На сервере нет пакета scripts\\quests: сначала поставь сборку сервера");
            }
        } else if !p.reads_files {
            out.error("The server's scripts\\quests is an older one, which does not read a file a quest: update it from the build", "На сервере старый scripts\\quests, он не читает квесты по файлам: обнови его из сборки");
        } else if !p.on {
            out.warn("The quests package is turned off (package.toml): players see none of this", "Пакет квестов выключен (package.toml): игроки ничего из этого не увидят");
        }
        if folder.place.server && !folder.place.scripts {
            out.warn("server.toml names no scripts folder (scripts = 'scripts'): the server runs no quests", "В server.toml не указана папка scripts (scripts = 'scripts'): сервер не запустит квесты");
        }
        if let Some(named) = &folder.place.plugins {
            // The server loads its own list and nothing else lying in `mods`.
            let has = |n: &str| named.iter().any(|p| p.eq_ignore_ascii_case(n));
            if !has(plugin::NAME) && has("OnlineQuestsSample.esp") {
                out.warn("server.toml, `plugins`: write 'OnlineQuests.esp' in place of 'OnlineQuestsSample.esp', or the server does not load the dialogue", "server.toml, строка plugins: впиши 'OnlineQuests.esp' вместо 'OnlineQuestsSample.esp', иначе сервер не загрузит диалоги");
            } else if !has(plugin::NAME) {
                out.warn("server.toml, `plugins`: add 'OnlineQuests.esp' at the end of the list, or the server does not load the dialogue", "server.toml, строка plugins: добавь 'OnlineQuests.esp' в конец списка, иначе сервер не загрузит диалоги");
            }
        }
        if folder.place.mods.join("OnlineQuestsSample.esp").exists() {
            out.error("home-server\\mods has OnlineQuestsSample.esp, whose topics are these quests' too: remove it", "В home-server\\mods лежит OnlineQuestsSample.esp с темами этих же квестов: убери его");
        }
    }
    out.list
}

fn quest(out: &mut Out, q: &Quest, book: &Book, lang: Lang, game: Option<&Game>) {
    out.text(&q.name, lang, "Name", "Название");
    let person = |k: &str| book.npcs.contains_key(k);
    if !person(&q.giver) {
        out.error("Nobody gives the quest", "Не выбрано, кто даёт квест");
    }
    match q.kind {
        Kind::Deliver | Kind::Talk if q.receiver.is_empty() || q.receiver == q.giver => out.error("Choose another NPC to go to", "Выбери другого NPC, к которому идти"),
        _ if !q.receiver.is_empty() && !person(&q.receiver) => out.error("Who takes it in is not among the NPCs", "Получателя нет среди NPC"),
        _ => {}
    }
    let known = |edid: &str| game.is_none_or(|g| g.find(edid).is_some_and(|e| e.what == What::Item));
    match q.kind {
        Kind::Fetch | Kind::Deliver => {
            if q.item.is_empty() {
                out.error("No item chosen", "Не выбран предмет");
            } else if !known(&q.item) {
                out.unknown(format!("No item {} in the game", q.item), format!("В игре нет предмета {}", q.item));
            }
        }
        Kind::Kill => {
            if q.target.is_empty() && q.part.is_empty() && q.names.is_empty() {
                out.error("Nobody to kill is chosen", "Не выбрано, кого убивать");
            } else if q.part.iter().any(|p| p.len() < 3) {
                out.error("A part of an Editor ID has three letters at least", "Часть Editor ID должна быть не короче трёх букв");
            } else if game.is_some_and(|g| g.targets(&q.target, &q.part, &q.names).is_empty()) {
                out.unknown("Nobody in the game fits the goal", "Под цель не подходит никто в игре");
            }
            if q.target_name.is_empty() {
                out.warn("No words for the goal: the Pip-Boy shows an Editor ID", "Нет слов для цели: в Pip-Boy будет Editor ID");
            }
        }
        Kind::Talk => {}
    }
    for (item, n) in &q.items {
        if !known(item) || item.is_empty() {
            out.unknown(format!("Reward: no item {item:?} in the game"), format!("Награда: в игре нет предмета {item:?}"));
        }
        if *n < 1 {
            out.error("Reward: a count of 1 at least", "Награда: количество не меньше 1");
        }
    }
    if q.caps == 0 && q.xp == 0 && q.items.is_empty() {
        out.warn("No reward", "Нет награды");
    }
    if !q.after.is_empty() {
        match book.quests.get(&q.after) {
            None => out.error(format!("It comes after {}, which is no quest here", q.after), format!("Идёт после {}, а такого квеста нет", q.after)),
            Some(a) if a.off => out.error(format!("It comes after {}, which is a draft", q.after), format!("Идёт после {}, а это черновик", q.after)),
            Some(a) if a.cooldown > 0 => out.error(format!("It comes after {}, which can be taken again: only one done once is remembered", q.after), format!("Идёт после {}, а тот повторяется: сервер помнит только разовые", q.after)),
            Some(_) => {
                let mut at = &q.after;
                for _ in 0..book.quests.len() {
                    if *at == q.id {
                        out.error("It comes after itself", "Квест идёт после самого себя");
                        break;
                    }
                    match book.quests.get(at) {
                        Some(next) if !next.after.is_empty() => at = &next.after,
                        _ => break,
                    }
                }
            }
        }
    }
    for (part, _, _, say, answer) in q.topics() {
        let (en, ru) = match part {
            crate::model::Part::Offer => ("Taking it", "Взять квест"),
            crate::model::Part::To => ("The talk", "Разговор"),
            crate::model::Part::Done => ("Turning it in", "Сдать квест"),
        };
        out.text(say, lang, &format!("{en}, the player's line"), &format!("{ru}, реплика игрока"));
        out.text(answer, lang, &format!("{en}, the answer"), &format!("{ru}, ответ NPC"));
        if say.shown(lang).lines().count() > 1 {
            out.error(format!("{en}: the player's line is one line"), format!("{ru}: реплика игрока должна быть в одну строку"));
        }
        if say.shown(lang).chars().count() > SAY_LONG {
            out.warn(format!("{en}: the player's line is long for the list"), format!("{ru}: реплика игрока длинная для списка"));
        }
        if plugin::responses(answer.shown(lang)).iter().any(|l| l.chars().count() > ANSWER_LONG) {
            out.warn(format!("{en}: a long subtitle, over {ANSWER_LONG} letters: break the answer into lines"), format!("{ru}: длинный субтитр, больше {ANSWER_LONG} букв: разбей ответ на строки"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Entry;

    #[test]
    fn what_is_wrong_is_said() {
        let mut b = Book::default();
        let k = b.npc_for("Sunny", "FalloutNV.esm", 1, Words::default());
        let mut q = Quest::new("hides", &k);
        q.off = false;
        q.after = "hides".into();
        q.cooldown = 0;
        q.name = Words::new("", "日");
        b.quests.insert("hides".into(), q.clone());
        let game = Game { entries: vec![Entry { what: What::Item, edid: "Hide".into(), name: String::new(), plugin: "FalloutNV.esm".into(), form: 2, placed: false }], ..Default::default() };
        let errors = |b: &Book| check(b, &Folder::default(), Lang::Ru, Some(&game)).into_iter().filter(|p| p.error).map(|p| p.text.en).collect::<Vec<_>>();
        let e = errors(&b);
        for want in ["Name: the game cannot show '日'", "No item chosen", "It comes after itself", "Taking it, the player's line: no text", "Turning it in, the answer: no text", "Sunny: FalloutNV.esm has no such NPC, or that plugin is not on the server"] {
            assert!(e.iter().any(|t| t == want), "{want}: {e:#?}");
        }
        // A draft stops nothing.
        b.quests.get_mut("hides").unwrap().off = true;
        assert!(errors(&b).is_empty());
        // Others: a kill of nobody, a delivery to its giver, a wait for one that repeats.
        q.kind = Kind::Kill;
        q.names = vec!["Gecko".into()];
        q.after = "other".into();
        b.quests.insert("hides".into(), q.clone());
        let mut other = Quest::new("other", &k);
        other.off = false;
        other.kind = Kind::Deliver;
        other.item = "hide".into();
        b.quests.insert("other".into(), other);
        let e = errors(&b);
        for want in ["Nobody in the game fits the goal", "Choose another NPC to go to", "It comes after other, which can be taken again: only one done once is remembered"] {
            assert!(e.iter().any(|t| t == want), "{want}: {e:#?}");
        }
        assert!(!e.iter().any(|t| t.starts_with("No item")), "{e:#?}");
        // A server that names its own load order has to name the dialogue's plugin.
        let told = |plugins: Option<&[&str]>| {
            let place = crate::folder::Place { server: true, plugins: plugins.map(|p| p.iter().map(|n| n.to_string()).collect()), ..Default::default() };
            check(&b, &Folder::read(place), Lang::Ru, None).into_iter().map(|p| p.text.en).filter(|t| t.contains("`plugins`")).collect::<Vec<_>>()
        };
        assert!(told(None).is_empty() && told(Some(&["FalloutNV.esm", "onlinequests.esp"])).is_empty());
        assert!(told(Some(&["FalloutNV.esm"]))[0].contains("at the end"));
        assert!(told(Some(&["FalloutNV.esm", "OnlineQuestsSample.esp"]))[0].contains("in place of"));
    }
}
