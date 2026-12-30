//! What is wrong with the quests, before the server says so: an error keeps them from being
//! saved, a warning does not.

use crate::data::{Game, What};
use crate::dungeon::{Dungeon, FOES_MAX, LIMIT, PACKS_MAX, PLACES_MAX, TIERS_MAX};
use crate::folder::Folder;
use crate::items::{self, Item, VALUE_MAX, WEIGHT_MAX};
use crate::graph::{Answer, Node, Step, ANSWERS_MAX, NODES_MAX, SKILLS, USES_MAX};
use crate::model::{Body, Book, Kind, Lang, Npc, Part, Quest, Words, CARRIED_MAX, HEALTH_MAX, LEVEL_MAX, ROUTE_MAX};
use crate::rows::{self, Row, Sort};
use crate::chests::{Chest, REFILL_MAX};
use crate::sites::{spot, Site, Spot, SPAWNS_MAX};
use crate::terms::{Terms, GROUP_MAX};
use crate::{plugin, talk};
use std::collections::BTreeSet;

/// Topics one package may gate (engine/nvf-lua/src/api.rs, `TOPICS_MAX`).
const TOPICS_MAX: usize = 1024;
/// Quests done once that a character may keep: each takes one of its 64 variables
/// (`VARS_MAX`) for good, and those under way take two.
const ONCE_MAX: usize = 40;
/// Enemies that appear for one player's goal.
const SPAWN_MAX: i64 = 20;
/// The longest line that is read easily: a choice in the list, a subtitle [design].
const SAY_LONG: usize = 80;
const ANSWER_LONG: usize = 150;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// The quest it is of; none: of them all.
    pub quest: Option<String>,
    /// The node of its diagram.
    pub node: Option<String>,
    /// The NPC of the editor's own it is of.
    pub npc: Option<String>,
    /// The server's rule it is of.
    pub row: Option<rows::Id>,
    /// The closed dungeons' place it is of.
    pub site: Option<String>,
    /// The container put into the world it is of.
    pub chest: Option<String>,
    /// The item of the authors' own it is of.
    pub item: Option<String>,
    pub error: bool,
    /// In English and in Russian.
    pub text: Words,
}

struct Out {
    quest: Option<String>,
    node: Option<String>,
    npc: Option<String>,
    row: Option<rows::Id>,
    site: Option<String>,
    chest: Option<String>,
    item: Option<String>,
    list: Vec<Problem>,
    /// This computer lacks a plugin the server has: a record not found may be in it.
    unsure: bool,
}

impl Out {
    fn add(&mut self, error: bool, en: String, ru: String) {
        self.list.push(Problem { quest: self.quest.clone(), node: self.node.clone(), npc: self.npc.clone(), row: self.row.clone(), site: self.site.clone(), chest: self.chest.clone(), item: self.item.clone(), error, text: Words { en, ru } });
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

    /// Whether there is the item `edid`: one of the authors' own is in `book`, any other in
    /// the game's data, once they are read.
    fn item(&mut self, edid: &str, book: &Book, game: Option<&Game>, en: &str, ru: &str) {
        match items::own(edid) {
            Some(id) if book.items.contains_key(id) => {}
            Some(id) => self.error(format!("{en}: there is no item {id} of your own any more"), format!("{ru}: своего предмета {id} больше нет")),
            None if game.is_some_and(|g| g.find(edid).is_none_or(|e| e.what != What::Item)) => self.unknown(format!("{en}: no item {edid} in the game"), format!("{ru}: в игре нет предмета {edid}")),
            None => {}
        }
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
    let mut out = Out { quest: None, node: None, npc: None, row: None, site: None, chest: None, item: None, list: Vec::new(), unsure: !lacks.is_empty() };
    if !lacks.is_empty() {
        let l = lacks.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", ");
        out.warn(format!("The server has plugins that are not on this computer, so their NPCs and items cannot be picked or checked here: {l}. The game fetches them when it joins the server"), format!("На сервере есть плагины, которых нет на этом компьютере, их NPC и предметы здесь не выбрать и не проверить: {l}. Игра скачает их, когда зайдёт на сервер"));
    }
    for q in book.quests.values() {
        out.quest = Some(q.id.clone());
        let first = out.list.len();
        quest(&mut out, q, book, lang, game);
        out.node = None;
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
        if !n.own() && !book.live().any(|q| q.topics().iter().any(|t| t.who == n.key)) {
            continue;
        }
        out.npc = n.own().then(|| n.key.clone());
        let who = if n.name.is_empty() { &n.npc } else { n.name.shown(lang) };
        out.text(&n.greeting, lang, &format!("{who}, greeting"), &format!("{who}, приветствие"));
        if gives && !n.status.is_empty() {
            out.text(&n.status_say, lang, &format!("{who}, the question about the jobs"), &format!("{who}, вопрос о поручениях"));
            out.text(&n.status_answer, lang, &format!("{who}, the answer about the jobs"), &format!("{who}, ответ о поручениях"));
        }
        if let Some(b) = &n.body {
            own(&mut out, n, b, who, book, lang, game);
        } else if let Some(g) = game {
            match g.npc(&n.plugin, n.npc_form) {
                None => out.unknown(format!("{who}: {} has no such NPC, or that plugin is not on the server", n.plugin), format!("{who}: в {} нет такого NPC, или этого плагина нет на сервере", n.plugin)),
                Some(e) if !e.placed => out.warn(format!("{who} is not placed in the world by hand: players may not meet this one"), format!("{who} не стоит в мире: игроки могут его не встретить")),
                _ => {}
            }
        }
    }
    out.npc = None;
    rules(&mut out, book, game);
    for s in book.sites.values() {
        out.site = Some(s.id.clone());
        let first = out.list.len();
        site(&mut out, s, book);
        // No dungeon in it is on: it is nobody's yet.
        if !book.by_site(&s.id).any(|q| !q.off) {
            for p in &mut out.list[first..] {
                p.error = false;
            }
        }
    }
    out.site = None;
    for c in book.chests.values() {
        out.chest = Some(c.id.clone());
        chest(&mut out, c, book, game);
    }
    out.chest = None;
    for i in book.items.values() {
        out.item = Some(i.id.clone());
        thing(&mut out, i, book, lang, game);
    }
    out.item = None;
    let rows: usize = folder.package.rows.iter().filter(|(id, _)| !book.quests.contains_key(*id)).map(|(_, n)| n).sum();
    let topics = rows + book.live().map(|q| q.topics().len()).sum::<usize>() + book.npcs.values().filter(|n| !n.status.is_empty()).count();
    if topics > TOPICS_MAX {
        out.error(format!("{topics} dialogue topics: the server takes {TOPICS_MAX}"), format!("Тем диалога {topics}, а сервер принимает не больше {TOPICS_MAX}"));
    }
    let once = book.live().filter(|q| q.terms.cooldown == 0 && !q.is_dialogue()).count();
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
        if let Some(named) = folder.place.plugins.as_ref().filter(|_| !book.items.is_empty() || book.npcs.values().any(|n| n.own())) {
            // The server loads its own list and nothing else lying in `mods`.
            let has = |n: &str| named.iter().any(|p| p.eq_ignore_ascii_case(n));
            if !has(plugin::NAME) && has("OnlineQuestsSample.esp") {
                out.warn("server.toml, `plugins`: write 'OnlineQuests.esp' in place of 'OnlineQuestsSample.esp', or the server does not load the NPCs and items of your own", "server.toml, строка plugins: впиши 'OnlineQuests.esp' вместо 'OnlineQuestsSample.esp', иначе сервер не загрузит своих NPC и свои предметы");
            } else if !has(plugin::NAME) {
                out.warn("server.toml, `plugins`: add 'OnlineQuests.esp' at the end of the list, or the server does not load the NPCs and items of your own", "server.toml, строка plugins: добавь 'OnlineQuests.esp' в конец списка, иначе сервер не загрузит своих NPC и свои предметы");
            }
        }
        if folder.place.mods.join("OnlineQuestsSample.esp").exists() {
            out.error("home-server\\mods has OnlineQuestsSample.esp, whose topics are these quests' too: remove it", "В home-server\\mods лежит OnlineQuestsSample.esp с темами этих же квестов: убери его");
        }
    }
    out.list
}

/// An NPC of the editor's own: what its record needs, and where it stands.
fn own(out: &mut Out, n: &Npc, b: &Body, who: &str, book: &Book, lang: Lang, game: Option<&Game>) {
    out.text(&n.name, lang, &format!("{who}, name"), &format!("{who}, имя"));
    if b.like.plugin.is_empty() {
        out.error(format!("{who}: choose whom it looks like"), format!("{who}: выбери, на кого похож"));
    } else if game.is_some_and(|g| g.npc(&b.like.plugin, b.like.form).is_none()) {
        out.unknown(format!("{who} looks like {}, whom {} does not have", b.like.edid, b.like.plugin), format!("{who} похож на {}, а в {} такого NPC нет", b.like.edid, b.like.plugin));
    }
    if b.items.len() > CARRIED_MAX {
        out.error(format!("{who} carries {} kinds of things: {CARRIED_MAX} at most", b.items.len()), format!("{who} несёт {} видов предметов, а можно не больше {CARRIED_MAX}", b.items.len()));
    }
    for i in &b.items {
        if items::own(&i.edid).is_some() {
            out.item(&i.edid, book, game, who, who);
        } else if game.is_some_and(|g| g.carried(i).is_none()) {
            out.unknown(format!("{who}: {} has no item {}", i.plugin, i.edid), format!("{who}: в {} нет предмета {}", i.plugin, i.edid));
        }
        if i.count < 1 {
            out.error(format!("{who}: a count of 1 at least"), format!("{who}: количество не меньше 1"));
        }
    }
    if b.point.is_empty() {
        out.warn(format!("{who} stands nowhere yet: put it into the world (the World tab), or choose a point"), format!("{who} пока нигде не стоит: поставь его на вкладке «Мир» или выбери точку"));
    }
    for p in b.points().filter(|p| !book.points.contains_key(*p)) {
        out.error(format!("{who}: there is no point {p}"), format!("{who}: нет точки {p}"));
    }
    if b.route.iter().any(String::is_empty) {
        out.error(format!("{who}: choose each point of its route"), format!("{who}: выбери каждую точку маршрута"));
    }
    if b.route.len() > ROUTE_MAX {
        out.error(format!("{who}: {ROUTE_MAX} points of a route at most"), format!("{who}: в маршруте не больше {ROUTE_MAX} точек"));
    }
    // The game's own packages take one through a door of the world, but not every place has a way.
    let cell = |p: &String| book.points.get(p).map(|p| p.cell.to_lowercase());
    if b.route.iter().filter_map(cell).any(|c| Some(c) != cell(&b.point)) {
        out.warn(format!("{who}: its route leads into another cell: see in the game that it finds the door"), format!("{who}: маршрут ведёт в другую ячейку, проверь в игре, что он находит дверь"));
    }
    if !(0..=LEVEL_MAX).contains(&b.level) || !(0..=HEALTH_MAX).contains(&b.health) {
        out.error(format!("{who}: a level up to {LEVEL_MAX}, health up to {HEALTH_MAX}"), format!("{who}: уровень до {LEVEL_MAX}, здоровье до {HEALTH_MAX}"));
    }
}

fn quest(out: &mut Out, q: &Quest, book: &Book, lang: Lang, game: Option<&Game>) {
    out.text(&q.name, lang, "Name", "Название");
    terms(out, &q.terms);
    if q.kind == Kind::Graph {
        graph(out, q, book, lang, game);
        after(out, q, &q.terms.after, book);
        return;
    }
    let person = |k: &str| book.npcs.contains_key(k);
    if let Some(d) = &q.dungeon {
        if q.giver.is_empty() && !d.board {
            out.error("Nobody gives the dungeon: choose an NPC, or list it at the notice board", "Данж неоткуда взять: выбери NPC или включи доску объявлений");
        } else if !q.giver.is_empty() && !person(&q.giver) {
            out.error("Who gives it is not among the NPCs", "Того, кто даёт данж, нет среди NPC");
        }
        dungeon(out, q, d, book, lang, game);
        things(out, &q.items, book, game, "Reward", "Награда");
        perks(out, &q.perks, q.terms.cooldown > 0, game);
        after(out, q, &q.terms.after, book);
        lines(out, q, lang);
        return;
    }
    if !person(&q.giver) {
        out.error("Nobody gives the quest", "Не выбрано, кто даёт квест");
    }
    match q.kind {
        Kind::Deliver | Kind::Talk if q.receiver.is_empty() || q.receiver == q.giver => out.error("Choose another NPC to go to", "Выбери другого NPC, к которому идти"),
        _ if !q.receiver.is_empty() && !person(&q.receiver) => out.error("Who takes it in is not among the NPCs", "Получателя нет среди NPC"),
        _ => {}
    }
    match q.kind {
        Kind::Fetch | Kind::Deliver => {
            if q.item.is_empty() {
                out.error("No item chosen", "Не выбран предмет");
            } else {
                out.item(&q.item, book, game, "Goal", "Цель");
            }
        }
        Kind::Kill => {
            victims(out, &q.target, &q.part, &q.names, game);
            if q.target_name.is_empty() {
                out.warn("No words for the goal: the Pip-Boy shows an Editor ID", "Нет слов для цели: в Pip-Boy будет Editor ID");
            }
        }
        Kind::Talk | Kind::Graph | Kind::Dungeon => {}
    }
    things(out, &q.items, book, game, "Reward", "Награда");
    perks(out, &q.perks, q.terms.cooldown > 0, game);
    if q.caps == 0 && q.xp == 0 && q.items.is_empty() && q.perks.is_empty() {
        out.warn("No reward", "Нет награды");
    }
    after(out, q, &q.terms.after, book);
    lines(out, q, lang);
}

/// What a closed dungeon has besides the rest of a quest.
fn dungeon(out: &mut Out, q: &Quest, d: &Dungeon, book: &Book, lang: Lang, game: Option<&Game>) {
    if d.places.is_empty() {
        out.error("No place chosen: make one on the World tab", "Не выбрано место: создай его на вкладке «Мир»");
    } else if d.places.len() > PLACES_MAX {
        out.error(format!("{} places: {PLACES_MAX} at most", d.places.len()), format!("Мест {}, а можно не больше {PLACES_MAX}", d.places.len()));
    }
    for p in d.places.iter().filter(|p| !book.sites.contains_key(*p)) {
        out.error(format!("There is no place {p}"), format!("Нет места {p}"));
    }
    if !LIMIT.contains(&d.limit) || !LIMIT.contains(&d.offline) {
        out.error("The time to clear it in, and the time it waits for those who left the game, are a minute to a day", "Время на зачистку и ожидание вышедших из игры: от минуты до суток");
    }
    if q.terms.group && !(1..=GROUP_MAX).contains(&d.party) {
        out.error(format!("A party of 1 to {GROUP_MAX} goes in"), format!("Внутрь идёт группа от 1 до {GROUP_MAX} игроков"));
    } else if q.terms.group && q.terms.group_min > d.party {
        out.error(format!("The party needs {} players and only {} go in", q.terms.group_min, d.party), format!("Группе нужно игроков не меньше {}, а внутрь пустят только {}", q.terms.group_min, d.party));
    }
    if d.tiers.is_empty() {
        out.error("No difficulty", "Нет ни одной сложности");
    } else if d.tiers.len() > TIERS_MAX {
        out.error(format!("{} difficulties: {TIERS_MAX} at most", d.tiers.len()), format!("Сложностей {}, а можно не больше {TIERS_MAX}", d.tiers.len()));
    }
    // A server that keeps its loot file to itself sends no presets.
    let presets = book.rows.keys().any(|k| k.0 == Sort::Loot);
    for (i, t) in d.tiers.iter().enumerate() {
        let (en, ru) = match t.name.shown(lang) {
            "" => (format!("Difficulty {}", i + 1), format!("Сложность {}", i + 1)),
            n => (format!("Difficulty \"{n}\""), format!("Сложность «{n}»")),
        };
        if d.choose && d.tiers.len() > 1 {
            out.text(&t.name, lang, &format!("{en}, name"), &format!("{ru}, название"));
        }
        if t.packs.is_empty() || t.packs.iter().any(Vec::is_empty) {
            out.error(format!("{en}: a group of enemies with nobody in it"), format!("{ru}: есть пустая группа врагов"));
        } else if t.packs.len() > PACKS_MAX {
            out.error(format!("{en}: {PACKS_MAX} groups of enemies at most"), format!("{ru}: групп врагов не больше {PACKS_MAX}"));
        }
        for who in t.packs.iter().flatten() {
            if game.is_some_and(|g| g.find(who).is_none_or(|e| !matches!(e.what, What::Npc | What::Creature))) {
                out.unknown(format!("{en}: nobody called {who} in the game"), format!("{ru}: в игре нет никого с Editor ID {who}"));
            }
        }
        if t.min < 1 || t.max < t.min || t.max > FOES_MAX {
            out.error(format!("{en}: 1 to {FOES_MAX} enemies, no fewer at most than at least"), format!("{ru}: врагов от 1 до {FOES_MAX}, и «до» не меньше «от»"));
        }
        if !t.loot.is_empty() && presets && !rows::of(&book.rows, Sort::Loot).any(|(n, _)| n.eq_ignore_ascii_case(t.loot.trim())) {
            out.error(format!("{en}: there is no loot preset {}", t.loot), format!("{ru}: нет пресета лута {}", t.loot));
        }
        if t.caps == 0 && t.xp == 0 && q.items.is_empty() {
            out.warn(format!("{en}: no reward"), format!("{ru}: нет награды"));
        }
    }
}

/// A container put into the world.
fn chest(out: &mut Out, c: &Chest, book: &Book, game: Option<&Game>) {
    let who = if c.name.is_empty() { &c.id } else { &c.name };
    if c.like.plugin.is_empty() {
        out.error(format!("{who}: choose which container it is"), format!("{who}: выбери вид контейнера"));
    } else if game.is_some_and(|g| g.container(&c.like.plugin, c.like.form).is_none()) {
        out.unknown(format!("{who}: {} has no container {}", c.like.plugin, c.like.edid), format!("{who}: в {} нет контейнера {}", c.like.plugin, c.like.edid));
    }
    if c.point.is_empty() {
        out.warn(format!("{who} stands nowhere: put it into the world again"), format!("{who} нигде не стоит: поставь его в мир заново"));
    } else if !book.points.contains_key(&c.point) {
        out.error(format!("{who}: there is no point {}", c.point), format!("{who}: нет точки {}", c.point));
    }
    let loot = c.loot.trim();
    if loot.is_empty() {
        out.warn(format!("{who}: no loot preset is chosen, so it has what the game puts in such a container, once"), format!("{who}: loot preset не выбран, внутри будет то, что кладёт сама игра, и только один раз"));
    } else if book.rows.keys().any(|k| k.0 == Sort::Loot) && !rows::of(&book.rows, Sort::Loot).any(|(n, _)| n.eq_ignore_ascii_case(loot)) {
        // A server that keeps its loot file to itself sends no presets.
        out.error(format!("{who}: there is no loot preset {loot}"), format!("{who}: нет пресета лута {loot}"));
    }
    if !(0..=REFILL_MAX).contains(&c.refill) {
        out.error(format!("{who}: filled again after 0 to {REFILL_MAX} minutes"), format!("{who}: пополнение через 0–{REFILL_MAX} минут"));
    }
}

/// An item of the authors' own.
fn thing(out: &mut Out, i: &Item, book: &Book, lang: Lang, game: Option<&Game>) {
    let who = i.called(lang).to_string();
    out.text(&i.name, lang, &format!("{who}, name"), &format!("{who}, название"));
    if i.name.shown(lang).lines().count() > 1 {
        out.error(format!("{who}: its name is one line"), format!("{who}: название должно быть в одну строку"));
    }
    if i.like.plugin.is_empty() || i.mesh.is_empty() {
        out.error(format!("{who}: choose what it looks like"), format!("{who}: выбери, как предмет выглядит"));
    } else if game.is_some_and(|g| g.item(&i.like.plugin, i.like.form).is_none()) {
        out.unknown(format!("{who} looks like {}, which {} does not have", i.like.edid, i.like.plugin), format!("{who} похож на {}, а в {} такого предмета нет", i.like.edid, i.like.plugin));
    }
    if !(0..=VALUE_MAX).contains(&i.value) || !(0.0..=WEIGHT_MAX).contains(&i.weight) {
        out.error(format!("{who}: a value up to {VALUE_MAX}, a weight up to {WEIGHT_MAX}"), format!("{who}: цена до {VALUE_MAX}, вес до {WEIGHT_MAX}"));
    }
    // Nothing else takes a quest item from a player.
    let edid = i.edid();
    let is = |e: &String| e.eq_ignore_ascii_case(&edid);
    let taken = |q: &Quest| is(&q.item) || q.nodes.iter().any(|n| is(&n.item) || n.take.iter().chain(n.answers.iter().flat_map(|a| &a.take)).any(|t| is(&t.0)));
    if i.quest && book.by_item(&i.id).next().is_some() && !book.live().any(taken) {
        out.warn(format!("{who} is a quest item that no quest takes: who has it cannot get rid of it"), format!("{who}: квестовый предмет, который не забирает ни один квест, игрок не сможет от него избавиться"));
    }
}

/// A place of the closed dungeons.
fn site(out: &mut Out, s: &Site, book: &Book) {
    let who = if s.name.is_empty() { &s.id } else { &s.name };
    if s.cell.is_empty() {
        out.error(format!("{who}: no cell"), format!("{who}: не указана ячейка"));
    } else if s.cell.eq_ignore_ascii_case(crate::sites::MOJAVE) {
        out.error(format!("{who}: the whole Mojave cannot be closed"), format!("{who}: всю Пустошь закрыть нельзя"));
    }
    let mut at = |text: &str, inside: bool, en: &str, ru: &str| {
        let Some(Spot::Point(p)) = spot(text) else { return };
        match book.points.get(p) {
            None => out.error(format!("{who}: {en}: there is no point {p}"), format!("{who}: {ru}: нет точки {p}")),
            Some(p) if p.cell.eq_ignore_ascii_case(&s.cell) != inside => {
                if inside {
                    out.error(format!("{who}: {en} is in another cell"), format!("{who}: {ru} в другой ячейке"));
                } else {
                    out.error(format!("{who}: {en} is inside the place"), format!("{who}: {ru} внутри самого места"));
                }
            }
            Some(_) => {}
        }
    };
    at(&s.enter, true, "the entrance", "вход");
    at(&s.leave, true, "the way out", "выход изнутри");
    at(&s.exit, false, "the spot outside", "точка снаружи");
    for p in &s.spawns {
        at(p, true, "a spot of enemies", "точка врагов");
    }
    if s.enter.is_empty() {
        out.error(format!("{who}: no entrance"), format!("{who}: нет входа"));
    }
    if s.spawns.is_empty() {
        out.error(format!("{who}: no spot for enemies to appear at"), format!("{who}: нет ни одной точки врагов"));
    } else if s.spawns.len() > SPAWNS_MAX {
        out.error(format!("{who}: {SPAWNS_MAX} spots of enemies at most"), format!("{who}: точек врагов не больше {SPAWNS_MAX}"));
    }
}

/// The terms that are its own to get wrong (`after` is told of with the other quests).
fn terms(out: &mut Out, t: &Terms) {
    if !t.good_faction() {
        out.error(format!("No faction can be called {:?}: 3 to 24 Latin letters, digits and spaces", t.faction), format!("Фракция не может называться {:?}: нужно от 3 до 24 латинских букв, цифр и пробелов", t.faction));
    }
    if t.group && !(0..=GROUP_MAX).contains(&t.group_min) {
        out.error(format!("A party's quest asks for {} players: a party has {GROUP_MAX} at most", t.group_min), format!("Групповой квест просит игроков: {}, а в группе их не больше {GROUP_MAX}", t.group_min));
    }
}

/// Whether `q` can wait for the quest `name`.
fn after(out: &mut Out, q: &Quest, name: &str, book: &Book) {
    if name.is_empty() {
        return;
    }
    match book.quests.get(name) {
        None => out.error(format!("It comes after {name}, which is no quest here"), format!("Идёт после {name}, а такого квеста нет")),
        Some(a) if a.off => out.error(format!("It comes after {name}, which is a draft"), format!("Идёт после {name}, а это черновик")),
        Some(a) if a.is_dialogue() => out.error(format!("It comes after {name}, which is only a dialogue: it is never done"), format!("Идёт после {name}, а это просто диалог, его нельзя выполнить")),
        Some(a) if a.terms.cooldown > 0 => out.error(format!("It comes after {name}, which can be taken again: only one done once is remembered"), format!("Идёт после {name}, а тот повторяется: сервер помнит только разовые")),
        Some(_) => {
            let mut at = name;
            for _ in 0..book.quests.len() {
                if at == q.id {
                    out.error("It comes after itself", "Квест идёт после самого себя");
                    break;
                }
                match book.quests.get(at) {
                    Some(next) if !next.terms.after.is_empty() => at = &next.terms.after,
                    _ => break,
                }
            }
        }
    }
}

/// The lines of its topics.
fn lines(out: &mut Out, q: &Quest, lang: Lang) {
    for t in q.topics() {
        let n;
        let (en, ru) = match t.part {
            Part::Offer => ("Taking it", "Взять квест"),
            Part::To => ("The talk", "Разговор"),
            Part::Done => ("Turning it in", "Сдать квест"),
            Part::Ask(_) => ("Opening the talk", "Начало разговора"),
            Part::Answer(_, k) => {
                n = (format!("Answer {}", k + 1), format!("Ответ {}", k + 1));
                (n.0.as_str(), n.1.as_str())
            }
        };
        out.node = match t.part {
            Part::Ask(i) | Part::Answer(i, _) => Some(q.nodes[i].id.clone()),
            _ => None,
        };
        out.text(t.say, lang, &format!("{en}, the player's line"), &format!("{ru}, реплика игрока"));
        for w in &t.answer {
            out.text(w, lang, &format!("{en}, the answer"), &format!("{ru}, ответ NPC"));
        }
        let say = t.say.shown(lang);
        if say.lines().count() > 1 {
            out.error(format!("{en}: the player's line is one line"), format!("{ru}: реплика игрока должна быть в одну строку"));
        }
        if say.chars().count() > SAY_LONG {
            out.warn(format!("{en}: the player's line is long for the list"), format!("{ru}: реплика игрока длинная для списка"));
        }
        if t.answer.iter().flat_map(|w| talk::responses(w.shown(lang))).any(|l| l.chars().count() > ANSWER_LONG) {
            out.warn(format!("{en}: a long subtitle, over {ANSWER_LONG} letters: break the answer into lines"), format!("{ru}: длинный субтитр, больше {ANSWER_LONG} букв: разбей ответ на строки"));
        }
    }
    out.node = None;
}

/// Things with their counts: each known and at least one.
fn things(out: &mut Out, list: &[(String, i64)], book: &Book, game: Option<&Game>, en: &str, ru: &str) {
    for (item, n) in list {
        if item.is_empty() {
            out.error(format!("{en}: no item chosen"), format!("{ru}: не выбран предмет"));
        } else {
            out.item(item, book, game, en, ru);
        }
        if *n < 1 {
            out.error(format!("{en}: a count of 1 at least"), format!("{ru}: количество не меньше 1"));
        }
    }
}

/// The perks of a reward; `again`: the quest can be taken again.
fn perks(out: &mut Out, list: &[String], again: bool, game: Option<&Game>) {
    for (i, p) in list.iter().enumerate() {
        if p.trim().is_empty() {
            out.error("Reward: no perk chosen", "Награда: не выбран перк");
            continue;
        }
        if game.is_some_and(|g| g.perk(p).is_none()) {
            out.unknown(format!("Reward: no perk {p} in the game"), format!("Награда: в игре нет перка {p}"));
        }
        if list[..i].iter().any(|o| o.eq_ignore_ascii_case(p)) {
            out.warn(format!("Reward: the perk {p} is there twice: two ranks at once"), format!("Награда: перк {p} указан дважды, игрок получит сразу два ранга"));
        }
        if game.is_some_and(|g| g.stage_perks.contains(&p.to_lowercase())) {
            out.warn(format!("Reward: the perk {p} works through a quest of the game: given here, it may be in the list and do nothing"), format!("Награда: перк {p} работает через квест самой игры: он появится в списке, но может не дать эффекта"));
        }
    }
    if again && !list.is_empty() {
        out.warn("The quest can be taken again: each time gives a rank more of its perk, up to the perk's most", "Квест повторяется: каждый раз он даёт ещё один ранг перка, пока ранги не кончатся");
    }
}

fn graph(out: &mut Out, q: &Quest, book: &Book, lang: Lang, game: Option<&Game>) {
    if q.nodes.len() > NODES_MAX {
        out.error(format!("{} nodes: {NODES_MAX} at most", q.nodes.len()), format!("Нод {}, а можно не больше {NODES_MAX}", q.nodes.len()));
    }
    let Some(start) = q.node(&q.start) else {
        return out.error("The diagram is empty", "Схема пуста");
    };
    out.node = Some(start.id.clone());
    if start.kind != Step::Talk {
        out.error("It begins with a talk", "Начинаться должно с разговора");
    }
    let before = q.before();
    let mut reached = q.reached(&q.start);
    reached.insert(&q.start);
    for n in &q.nodes {
        out.node = Some(n.id.clone());
        if !reached.contains(n.id.as_str()) {
            out.warn("Nothing leads here", "Сюда ничего не ведёт");
        }
        if q.nodes.iter().filter(|o| o.id == n.id).count() > 1 {
            out.error("Another node has the same id", "У другой ноды такой же id");
        }
        node(out, q, n, book, game);
        let (warm, _) = q.comes(&n.id);
        if n.kind == Step::Talk {
            if !book.npcs.contains_key(&n.npc) {
                out.error("No NPC chosen", "Не выбран NPC");
            }
            if !n.line.is_empty() && !warm && n.ask.is_empty() {
                out.warn("Nobody hears the NPC's line: write what the player opens the talk with", "Реплику NPC никто не услышит: напиши, с чего игрок начинает разговор");
            }
        }
        after(out, q, &n.after, book);
        for (k, a) in n.answers.iter().enumerate() {
            let (en, ru) = (format!("Answer {}", k + 1), format!("Ответ {}", k + 1));
            things(out, &a.has, book, game, &en, &ru);
            things(out, &a.take, book, game, &en, &ru);
            things(out, &a.give, book, game, &en, &ru);
            skill(out, &a.skill, &en, &ru);
            after(out, q, &a.after, book);
            if !a.next.is_empty() && q.node(&a.next).is_none() {
                out.error(format!("{en}: there is no node {}", a.next), format!("{ru}: нет ноды {}", a.next));
            }
            if a.bye && before.contains(n.id.as_str()) && q.goes_on(n, &a.next) {
                out.warn(
                    format!("{en}: the talk ends here, and while the quest is not taken the next one begins anew, not at {}", a.next),
                    format!("{ru}: разговор на нём окончен, и пока квест не взят, следующий начнётся сначала, а не с {}", a.next),
                );
            }
            if a.pays() {
                let stays = a.next.is_empty() || (before.contains(a.next.as_str()) && q.goes_on(n, &a.next));
                if before.contains(n.id.as_str()) && stays {
                    out.error(format!("{en}: gives something before the quest is taken, so it could be had without end. Lead it to a goal or an ending"), format!("{ru}: даёт награду, когда квест ещё не взят, её можно получать бесконечно. Веди ответ к цели или финалу"));
                } else if a.next.is_empty() || a.next == n.id || q.reached(&a.next).contains(n.id.as_str()) {
                    out.warn(format!("{en}: gives something, and the player can come back to it and have it again"), format!("{ru}: даёт награду, а игрок может вернуться сюда и получить её снова"));
                }
            }
        }
    }
    out.node = None;
    if !q.is_dialogue() && !q.nodes.iter().any(|n| n.kind == Step::End && reached.contains(n.id.as_str())) {
        out.error("The quest has no ending to come to", "У квеста нет финала, к которому можно прийти");
    }
    lines(out, q, lang);
}

fn skill(out: &mut Out, name: &str, en: &str, ru: &str) {
    if !name.is_empty() && !SKILLS.iter().any(|s| s.0 == name) {
        out.error(format!("{en}: no skill {name}"), format!("{ru}: нет навыка {name}"));
    }
}

/// The things of a `use`, and what it asks for.
fn uses(out: &mut Out, q: &Quest, n: &Node, book: &Book, game: Option<&Game>) {
    if n.uses.is_empty() {
        out.error("Nothing to use is chosen", "Не выбрано, что активировать");
    } else if n.uses.len() > USES_MAX {
        out.error(format!("{} things: {USES_MAX} at most", n.uses.len()), format!("Предметов {}, а можно не больше {USES_MAX}", n.uses.len()));
    }
    for (k, u) in n.uses.iter().enumerate() {
        let (en, ru, called) = (format!("Thing {}", k + 1), format!("Предмет {}", k + 1), u.called());
        if u.put() {
            if u.point.is_empty() {
                out.error(format!("{en}: no point chosen"), format!("{ru}: не выбрана точка"));
            } else if !book.points.contains_key(&u.point) {
                out.error(format!("{en}: there is no point {}", u.point), format!("{ru}: нет точки {}", u.point));
            }
            match game.map(|g| g.used(&u.like.plugin, u.like.form)) {
                Some(None) => out.unknown(format!("{en}: {} has no {called}", u.like.plugin), format!("{ru}: в {} нет {called}", u.like.plugin)),
                // The game shows no prompt on one with neither a name nor a prompt of its
                // own (engine/nvf-play/src/activate.rs, `describe`).
                Some(Some(e)) if e.name.is_empty() => out.warn(format!("{en}: {called} has no name in the game, players may not be offered to use it"), format!("{ru}: у {called} нет имени в игре, игроку могут не предложить его активировать")),
                _ => {}
            }
            // One thing at a point, whoever's quest it is of.
            let other = book.live().flat_map(|o| o.nodes.iter().map(move |m| (o, m))).flat_map(|(o, m)| m.uses.iter().map(move |v| (o, v))).find(|(_, v)| v.put() && v.point == u.point && !v.like.edid.eq_ignore_ascii_case(&u.like.edid));
            if let Some((o, v)) = other.filter(|_| !u.point.is_empty()) {
                out.error(format!("{en}: {} stands at this point already (quest {})", v.called(), o.id), format!("{ru}: в этой точке уже стоит {} (квест {})", v.called(), o.id));
            }
        } else if called.is_empty() {
            out.error(format!("{en}: not chosen"), format!("{ru}: не выбран"));
        } else if !u.thing.plugin.is_empty() && game.is_some_and(|g| !g.order.iter().any(|p| p.eq_ignore_ascii_case(&u.thing.plugin))) {
            out.unknown(format!("{en}: there is no plugin {}", u.thing.plugin), format!("{ru}: нет плагина {}", u.thing.plugin));
        }
        if n.uses[..k].iter().any(|v| v.called().eq_ignore_ascii_case(&called) && v.point == u.point) && !called.is_empty() {
            out.error(format!("{en}: it is in the list twice"), format!("{ru}: указан дважды"));
        }
        if u.name.is_empty() && n.text.is_empty() {
            out.warn(format!("{en} has no name: the Pip-Boy shows {called}"), format!("{ru} без названия: в Pip-Boy будет {called}"));
        }
    }
    for l in [&n.has, &n.take, &n.give] {
        things(out, l, book, game, "Conditions", "Условия");
    }
    skill(out, &n.skill, "Conditions", "Условия");
    if n.asks().asks() && n.refuse.is_empty() {
        out.warn("It has conditions and no words for who does not meet them", "Есть условия, но не написано, что увидит тот, кто под них не подходит");
    }
    if !n.give.is_empty() && q.reached(&n.id).contains(n.id.as_str()) {
        out.warn("It gives something, and the player can come back to it and have it again", "Даёт предметы, а игрок может вернуться сюда и получить их снова");
    }
}

/// What a node asks for or gives.
fn node(out: &mut Out, q: &Quest, n: &Node, book: &Book, game: Option<&Game>) {
    let points = &book.points;
    let point = |out: &mut Out| {
        if n.point.is_empty() {
            out.error("No point chosen", "Не выбрана точка");
        } else if !points.contains_key(&n.point) {
            out.error(format!("There is no point {}: put it on the World tab", n.point), format!("Нет точки {}: поставь её на вкладке «Мир»", n.point));
        }
    };
    if matches!(n.kind, Step::Fetch | Step::Kill | Step::Go | Step::Use) && q.node(&n.next).is_none() {
        out.error("It leads nowhere once it is done", "После выполнения идти некуда: протяни связь дальше");
    }
    match n.kind {
        Step::Talk => {
            if n.answers.is_empty() {
                out.error("The player has nothing to answer", "Игроку нечего ответить");
            } else if n.answers.len() > ANSWERS_MAX {
                out.error(format!("{} answers: {ANSWERS_MAX} at most", n.answers.len()), format!("Ответов {}, а можно не больше {ANSWERS_MAX}", n.answers.len()));
            } else if (!n.ask.is_empty() || q.comes(&n.id).0) && n.answers.iter().all(Answer::asks) {
                out.warn("Every answer has a condition: a player who meets none has nothing to say", "У каждого ответа есть условие: игроку, который не подходит ни под одно, нечего ответить");
            }
        }
        Step::Fetch => things(out, &[(n.item.clone(), n.count)], book, game, "The goal", "Цель"),
        Step::Kill if !n.spawn.is_empty() => {
            point(out);
            for (who, k) in &n.spawn {
                if who.is_empty() {
                    out.error("Nobody chosen to appear", "Не выбрано, кто появится");
                } else if game.is_some_and(|g| g.find(who).is_none_or(|e| !matches!(e.what, What::Npc | What::Creature))) {
                    out.unknown(format!("Nobody called {who} in the game"), format!("В игре нет никого с Editor ID {who}"));
                }
                if *k < 1 {
                    out.error("Who appears: a count of 1 at least", "Кто появится: количество не меньше 1");
                }
            }
            if n.count > SPAWN_MAX {
                out.error(format!("{} enemies: {SPAWN_MAX} at most", n.count), format!("Врагов {}, а можно не больше {SPAWN_MAX}", n.count));
            }
        }
        Step::Kill => victims(out, &n.target, &n.part, &n.names, game),
        Step::Go => point(out),
        Step::Use => uses(out, q, n, book, game),
        Step::End => {
            things(out, &n.items, book, game, "Reward", "Награда");
            perks(out, &n.perks, q.terms.cooldown > 0, game);
            if n.caps == 0 && n.xp == 0 && n.items.is_empty() && n.perks.is_empty() {
                out.warn("This ending has no reward", "У этого финала нет награды");
            }
        }
    }
    if n.kind == Step::Kill && n.target_name.is_empty() && n.text.is_empty() {
        out.warn("No words for the goal: the Pip-Boy shows an Editor ID", "Нет слов для цели: в Pip-Boy будет Editor ID");
    }
}

/// The least and the most of a count: `5`, `2-10`.
pub fn span(text: &str) -> Option<(u32, u32)> {
    let (a, b) = text.split_once('-').unwrap_or((text, text));
    let (a, b) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    (a <= b && b <= 10_000).then_some((a, b))
}

/// A record named by its number and not by an Editor ID: nothing here can be said of it.
fn by_number(form: &str) -> bool {
    form.contains(':') || form.strip_prefix("0x").unwrap_or(form).len() == 8 && form.strip_prefix("0x").unwrap_or(form).chars().all(|c| c.is_ascii_hexdigit())
}

/// The server's rules (`rows`): what its own reading would refuse, and what goes nowhere.
fn rules(out: &mut Out, book: &Book, game: Option<&Game>) {
    let known: Option<BTreeSet<String>> = game.filter(|_| book.rows.keys().any(|k| k.0 == Sort::Loot)).map(|g| g.entries.iter().filter(|e| matches!(e.what, What::Item | What::List)).map(|e| e.edid.to_lowercase()).collect());
    let has = |sort: Sort, name: &str| rows::of(&book.rows, sort).any(|(n, _)| n.eq_ignore_ascii_case(name.trim()));
    for (id, r) in &book.rows {
        out.row = Some(id.clone());
        match id.0 {
            Sort::Loot => loot(out, r, book, known.as_ref()),
            Sort::Vendor => {
                let default = id.1.eq_ignore_ascii_case("default");
                let who = !r.list("merchant").is_empty() || !r.list("merchants").is_empty();
                if !default && !who {
                    out.error("No merchant is chosen", "Не выбран торговец");
                } else if default && who {
                    out.error("The rule \"default\" is for all the others: it names no merchant", "Правило default действует на всех остальных, торговец в нём не указывается");
                }
                for g in r.list("goods").iter().filter(|g| !has(Sort::Loot, g)) {
                    out.error(format!("There is no loot preset {g}"), format!("Нет пресета лута {g}"));
                }
                if !r.text("caps").is_empty() && span(r.text("caps")).is_none() {
                    out.error("Caps are a number or a-b, 10000 at most", "Крышки: число или a-b, не больше 10000");
                }
            }
            Sort::Event => event(out, &id.1, r, &has),
            Sort::Zone | Sort::Respawn => {
                let on = ["cell", "place", "point"].iter().filter(|k| !r.text(k).is_empty()).count();
                if on == 0 {
                    out.error("No place is chosen", "Не выбрано место");
                } else if on > 1 {
                    out.error("It stands on one thing: a cell, a reference or a point", "Место должно быть одно: ячейка, ссылка или точка");
                }
                for k in ["cell", "place"] {
                    if r.text(k).contains(char::is_whitespace) {
                        out.error("An Editor ID is one word", "Editor ID пишется одним словом");
                    }
                }
                let p = r.text("point");
                if !p.is_empty() && !book.points.contains_key(p) {
                    out.error(format!("There is no point {p}: put it on the World tab"), format!("Нет точки {p}: поставь её на вкладке «Мир»"));
                }
                if r.has("radius") && r.text("radius").parse::<i64>().map_or(true, |n| n < 1) {
                    out.error("The radius is a whole number above 0", "Радиус: целое число больше 0");
                }
                if id.0 == Sort::Zone && !r.has("radius") && !r.has("cell") && r.text("name").split_whitespace().next().is_some_and(|w| w.parse::<f32>().is_ok()) {
                    out.error("A name that begins with a number needs a radius", "Если название начинается с числа, нужен радиус");
                }
            }
            Sort::Capture => capture(out, r, book, &has),
        }
    }
    out.row = None;
}

/// A point factions capture (§26.294): the server leaves out one that is not whole.
fn capture(out: &mut Out, r: &Row, book: &Book, has: &dyn Fn(Sort, &str) -> bool) {
    for (key, en, ru) in [("terminal", "the terminal", "терминал"), ("chest", "the chest", "ящик"), ("zone", "the zone", "зона")] {
        if r.text(key).is_empty() {
            out.error(format!("{en} has no place"), format!("Не выбрано место: {ru}"));
        }
    }
    for key in rows::PLACES {
        let Some((p, rest)) = r.point_in(key) else {
            // `cell:<Editor ID>` and `<reference> <radius>` are a zone's, `x y` the map's.
            if matches!(key, "terminal" | "chest") && r.text(key).contains(char::is_whitespace) {
                out.error("An Editor ID is one word", "Editor ID пишется одним словом");
            }
            continue;
        };
        if !book.points.contains_key(p) {
            out.error(format!("There is no point {p}: put it on the World tab"), format!("Нет точки {p}: поставь её на вкладке «Мир»"));
        }
        if key == "zone" && rest.parse::<f32>().map_or(true, |n| !(1.0..=100_000.0).contains(&n)) {
            out.error("The zone's radius is a number above 0", "Радиус зоны: число больше 0");
        }
    }
    let l = r.text("loot");
    if l.is_empty() {
        out.error("No loot preset is chosen", "Не выбран пресет лута");
    } else if !has(Sort::Loot, l) {
        out.error(format!("There is no loot preset {l}"), format!("Нет пресета лута {l}"));
    }
    for (key, or, least, most, en, ru) in [("players", 5.0, 1.0, 64.0, "The players needed are 1 to 64", "Сколько нужно игроков: от 1 до 64"), ("open-seconds", 60.0, 5.0, 3600.0, "The chest stays open 5 to 3600 seconds", "Ящик открыт от 5 до 3600 секунд")] {
        let n: f64 = if r.has(key) { r.text(key).parse().unwrap_or(0.0) } else { or };
        if n.fract() != 0.0 || !(least..=most).contains(&n) {
            out.error(en, ru);
        }
    }
    for key in ["minutes", "hold-minutes"] {
        if r.has(key) && r.text(key).parse::<f64>().map_or(true, |n| !(0.1..=43200.0).contains(&n)) {
            out.error("The times are minutes, 0.1 at least", "Время пишется в минутах, не меньше 0,1");
        }
    }
}

fn loot(out: &mut Out, r: &Row, book: &Book, known: Option<&BTreeSet<String>>) {
    if r.list("items").is_empty() {
        out.error("There is nothing in it: add an item", "Пусто: добавь предмет");
    }
    if !r.text("picks").is_empty() && span(r.text("picks")).is_none_or(|s| s.1 == 0) {
        out.error("How many lines are drawn: a number or a-b", "Сколько строк выпадает: число или a-b");
    }
    for line in r.list("items") {
        let mut w = line.split_whitespace();
        let Some(form) = w.next() else {
            out.error("A line with no item", "Строка без предмета");
            continue;
        };
        let good = w.all(|w| match w.strip_suffix('%') {
            Some(c) => c.parse::<f32>().is_ok_and(|c| (0.0..=100.0).contains(&c)),
            None => span(w).is_some_and(|s| s.1 > 0),
        });
        if !good {
            out.error(format!("{line}: a count is a number or a-b, a chance is 0% to 100%"), format!("{line}: количество пишется числом или a-b, шанс от 0% до 100%"));
        }
        if items::own(form).is_some() {
            out.item(form, book, None, "Loot", "Лут");
        } else if known.is_some_and(|k| !k.contains(&form.to_lowercase())) && !by_number(form) {
            out.warn(format!("{form}: no such item in the game's data"), format!("{form}: нет такого предмета в данных игры"));
        }
    }
}

fn event(out: &mut Out, name: &str, r: &Row, has: &dyn Fn(Sort, &str) -> bool) {
    let minutes = |k: &str, or: f32| if r.has(k) { r.text(k).parse::<f32>().ok() } else { Some(or) };
    if r.text("door").is_empty() && (!r.text("cell").is_empty() || !r.list("loot").is_empty()) {
        out.error("A dungeon or loot needs a door", "Для подземелья или лута нужна дверь");
    }
    match (minutes("every", 120.0), minutes("first", 5.0), minutes("open", 30.0)) {
        (Some(every), Some(_), Some(open)) => {
            if r.list("needs").is_empty() && open >= every {
                out.error("It is open for less time than from one opening to the next", "Открыто должно быть меньше, чем проходит от открытия до открытия");
            }
        }
        _ => out.error("The times are minutes", "Время пишется в минутах"),
    }
    for n in r.list("needs") {
        let (other, _) = n.rsplit_once(':').unwrap_or((n, ""));
        if other.trim().eq_ignore_ascii_case(name) {
            out.error("It cannot wait for itself", "Событие не может ждать само себя");
        } else if !has(Sort::Event, other) {
            out.error(format!("There is no event {other}"), format!("Нет события {other}"));
        }
    }
    for l in r.list("loot") {
        let (_, preset) = l.rsplit_once(':').unwrap_or(("", l));
        if !has(Sort::Loot, preset) {
            out.warn(format!("There is no loot preset {}: that container stays as it is", preset.trim()), format!("Нет пресета лута {}: контейнер останется как есть", preset.trim()));
        }
    }
}

fn victims(out: &mut Out, target: &[String], part: &[String], names: &[String], game: Option<&Game>) {
    if target.is_empty() && part.is_empty() && names.is_empty() {
        out.error("Nobody to kill is chosen", "Не выбрано, кого убивать");
    } else if part.iter().any(|p| p.len() < 3) {
        out.error("A part of an Editor ID has three letters at least", "Часть Editor ID должна быть не короче трёх букв");
    } else if game.is_some_and(|g| g.targets(target, part, names).is_empty()) {
        out.unknown("Nobody in the game fits the goal", "Под цель не подходит никто в игре");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::Entry;

    #[test]
    fn what_a_container_lacks() {
        let mut b = Book::default();
        b.chests.insert("crate".into(), Chest { id: "crate".into(), name: "Crate".into(), point: "yard".into(), loot: "Supplies".into(), ..Default::default() });
        let told = |b: &Book| check(b, &Folder::default(), Lang::En, None).into_iter().filter(|p| p.chest.as_deref() == Some("crate")).map(|p| (p.error, p.text.en)).collect::<Vec<_>>();
        // A server that sends no presets is not asked about one.
        assert_eq!(told(&b).iter().map(|t| t.0).collect::<Vec<_>>(), [true, true], "{:?}", told(&b));
        b.points.insert("yard".into(), crate::points::Point { id: "yard".into(), ..Default::default() });
        b.chests.get_mut("crate").unwrap().like = crate::model::Record { edid: "FakeCrate".into(), plugin: "Fake.esm".into(), form: 9 };
        assert_eq!(told(&b), []);
        b.rows.insert((Sort::Loot, "Food".into()), Row::default());
        assert!(told(&b)[0].1.contains("no loot preset Supplies"));
        // The preset is called by its name, in whatever letters.
        b.chests.get_mut("crate").unwrap().loot = "food".into();
        assert_eq!((told(&b), b.by_loot("Food").count()), (vec![], 1));
        assert_eq!(b.rename_row(&(Sort::Loot, "Food".into()), "Meals"), "Meals");
        assert_eq!(b.chests["crate"].loot, "Meals");
        b.rename_point("yard", "Back yard");
        assert_eq!(b.rename_chest("crate", "Old crate"), "old_crate");
        assert_eq!(b.chests["old_crate"].point, "back_yard");
        b.chests.get_mut("old_crate").unwrap().loot.clear();
        let last: Vec<bool> = check(&b, &Folder::default(), Lang::En, None).into_iter().filter(|p| p.chest.is_some()).map(|p| p.error).collect();
        assert_eq!(last, [false], "without a preset it is only told of");
    }

    #[test]
    fn what_an_item_of_its_own_lacks() {
        let mut b = Book::default();
        let id = b.new_item(Words::new("Letter", ""));
        let told = |b: &Book| check(b, &Folder::default(), Lang::En, None).into_iter().filter(|p| p.item.is_some()).map(|p| (p.error, p.text.en)).collect::<Vec<_>>();
        assert!(matches!(&told(&b)[..], [(true, t)] if t.contains("looks like")), "{:?}", told(&b));
        let i = b.items.get_mut(&id).unwrap();
        (i.like, i.mesh) = (crate::model::Record { edid: "FakeNote".into(), plugin: "Fake.esm".into(), form: 9 }, "a.nif".into());
        assert_eq!(told(&b), []);
        i_is_given(&mut b, &id);
        // Given and never taken: it stays with the player for good.
        assert!(matches!(&told(&b)[..], [(false, t)] if t.contains("no quest takes")), "{:?}", told(&b));
        b.quests.get_mut("q").unwrap().item = Item::edid_of(&id);
        assert_eq!(told(&b), []);
        // Gone, whoever asks for it is told.
        b.items.clear();
        let gone: Vec<String> = check(&b, &Folder::default(), Lang::En, None).into_iter().filter(|p| p.error && p.text.en.contains("no item letter")).filter_map(|p| p.quest).collect();
        assert_eq!(gone, ["q", "q"], "the goal and the reward");
    }

    fn i_is_given(b: &mut Book, id: &str) {
        let k = b.npc_for("Sunny", "FalloutNV.esm", 1, Words::default());
        let mut q = Quest::new("q", &k);
        q.off = false;
        q.items = vec![(Item::edid_of(id), 1)];
        b.quests.insert("q".into(), q);
    }

    #[test]
    fn a_rule_the_server_would_refuse_is_told_here_first() {
        let mut b = Book::default();
        let mut put = |s: Sort, n: &str, r: Row| b.rows.insert((s, n.to_string()), r);
        put(Sort::Loot, "box", Row::with(&[("items", &["Caps001 5-10 20%", "0x0000000F 1"]), ("picks", &["1-2"])]));
        put(Sort::Vendor, "chet", Row::with(&[("merchant", &["GSChet"]), ("goods", &["BOX"])]));
        put(Sort::Event, "a", Row::with(&[("door", &["D"]), ("loot", &["Box: box"])]));
        put(Sort::Zone, "Saloon", Row::with(&[("cell", &["GSSaloon"])]));
        assert!(!check(&b, &Folder::default(), Lang::En, None).iter().any(|p| p.row.is_some()));
        // The server's own templates have nothing wrong in them.
        let mut b = Book::default();
        for s in rows::SORTS {
            let t = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/online/server").join(s.template())).unwrap();
            b.rows.extend(rows::read(s, &t).unwrap().into_iter().map(|(n, r)| ((s, n), r)));
        }
        assert_eq!(check(&b, &Folder::default(), Lang::En, None).iter().find(|p| p.row.is_some()), None);
        let mut b = Book::default();
        for (s, r) in [
            (Sort::Loot, Row::default()),
            (Sort::Loot, Row::with(&[("items", &["A 5-1"])])),
            (Sort::Vendor, Row::with(&[("merchant", &["X"]), ("goods", &["none"])])),
            (Sort::Event, Row::with(&[("every", &["5"]), ("open", &["5"])])),
            (Sort::Event, Row::with(&[("needs", &["none: passed"])])),
            (Sort::Zone, Row::with(&[("point", &["none"])])),
            (Sort::Respawn, Row::with(&[("name", &["A"])])),
            (Sort::Capture, Row::with(&[("terminal", &["T"]), ("chest", &["C"]), ("zone", &["Z"]), ("loot", &["none"])])),
        ] {
            b.rows = [((s, "x".to_string()), r)].into();
            let p = check(&b, &Folder::default(), Lang::En, None);
            assert_eq!(p.iter().filter(|p| p.error && p.row.is_some()).count(), 1, "{:?}: {p:?}", b.rows);
        }
    }

    #[test]
    fn what_is_wrong_is_said() {
        let mut b = Book::default();
        let k = b.npc_for("Sunny", "FalloutNV.esm", 1, Words::default());
        let mut q = Quest::new("hides", &k);
        q.off = false;
        q.terms.after = "hides".into();
        q.terms.cooldown = 0;
        q.name = Words::new("", "日");
        b.quests.insert("hides".into(), q.clone());
        let game = Game { entries: vec![Entry { what: What::Item, sig: *b"MISC", edid: "Hide".into(), name: String::new(), plugin: "FalloutNV.esm".into(), form: 2, placed: false }], ..Default::default() };
        let errors = |b: &Book| check(b, &Folder::default(), Lang::Ru, Some(&game)).into_iter().filter(|p| p.error).map(|p| p.text.en).collect::<Vec<_>>();
        let e = errors(&b);
        for want in ["Name: the game cannot show '日'", "No item chosen", "It comes after itself", "Taking it, the player's line: no text", "Turning it in, the answer: no text", "Sunny: FalloutNV.esm has no such NPC, or that plugin is not on the server"] {
            assert!(e.iter().any(|t| t == want), "{want}: {e:#?}");
        }
        // A faction the server would not found.
        let mut f = b.clone();
        f.quests.get_mut("hides").unwrap().terms.faction = "Волки".into();
        assert!(errors(&f).iter().any(|t| t.starts_with("No faction can be called")));
        // A draft stops nothing.
        b.quests.get_mut("hides").unwrap().off = true;
        assert!(errors(&b).is_empty());
        // Others: a kill of nobody, a delivery to its giver, a wait for one that repeats.
        q.kind = Kind::Kill;
        q.names = vec!["Gecko".into()];
        q.terms.after = "other".into();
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
        assert!(!e.iter().any(|t| t.to_lowercase().contains("no item")), "{e:#?}");
        // Perks: none chosen, one the game has not, one that repeats and works by a stage.
        let perk = |edid: &str| Entry { what: What::Perk, sig: *b"PERK", edid: edid.into(), name: String::new(), plugin: "FalloutNV.esm".into(), form: 3, placed: false };
        let game = Game { entries: vec![perk("Tough"), perk("Trained")], stage_perks: ["trained".to_string()].into(), ..Default::default() };
        let told = |list: &[&str], again: bool| {
            let mut out = Out { quest: None, node: None, npc: None, row: None, site: None, chest: None, item: None, list: Vec::new(), unsure: false };
            perks(&mut out, &list.iter().map(|p| p.to_string()).collect::<Vec<_>>(), again, Some(&game));
            out.list.into_iter().map(|p| p.error).collect::<Vec<bool>>()
        };
        assert_eq!(told(&["Tough"], false), Vec::<bool>::new());
        assert_eq!(told(&["", "Hide"], false), [true, true]);
        assert_eq!(told(&["trained"], true), [false, false]);
        // A server that names its own load order has to name the plugin of the NPCs made here.
        let plain = b.clone();
        b.new_npc(crate::model::Record { edid: "Like".into(), plugin: "FalloutNV.esm".into(), form: 9 }, Words::new("Ivan", ""));
        let told_of = |b: &Book, plugins: Option<&[&str]>| {
            let place = crate::folder::Place { server: true, plugins: plugins.map(|p| p.iter().map(|n| n.to_string()).collect()), ..Default::default() };
            check(b, &Folder::read(place), Lang::Ru, None).into_iter().map(|p| p.text.en).filter(|t| t.contains("`plugins`")).collect::<Vec<_>>()
        };
        let told = |plugins: Option<&[&str]>| told_of(&b, plugins);
        assert!(told_of(&plain, Some(&["FalloutNV.esm"])).is_empty());
        assert!(told(None).is_empty() && told(Some(&["FalloutNV.esm", "onlinequests.esp"])).is_empty());
        assert!(told(Some(&["FalloutNV.esm"]))[0].contains("at the end"));
        assert!(told(Some(&["FalloutNV.esm", "OnlineQuestsSample.esp"]))[0].contains("in place of"));
    }
}
