//! The window's state and what its buttons do; the panels around the form.

use crate::canvas::View;
use crate::remote::{self, Fail};
use crate::rules::Rules;
use crate::view::World;
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, Color32, RichText};
use nvf_quests::check::{check, Problem};
use nvf_quests::data::{self, Game};
use nvf_quests::dungeon::Dungeon;
use nvf_quests::folder::{Clash, Folder, Package, Place, Saved, Thing};
use nvf_quests::graph::{Node, Step};
use nvf_quests::items::Item;
use nvf_quests::merge;
use nvf_quests::points::Point;
use nvf_quests::model::{id_of, now, Book, Bundle, Kind, Lang, Quest, Words};
use nvf_quests::sites::Site;
use nvf_quests::wire::{Done, Put, There};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

pub const RED: Color32 = Color32::from_rgb(240, 100, 90);
pub const AMBER: Color32 = Color32::from_rgb(235, 180, 80);
pub const GREEN: Color32 = Color32::from_rgb(120, 200, 120);

/// `nvf-editor.toml`, beside the editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The server's folder (nvf-server.exe's); empty: none, the quests are kept beside.
    pub server: String,
    /// The address of a server reached over the network (as players join it) and the
    /// author's own key there (§26.264); an address goes before `server`.
    pub address: String,
    pub key: String,
    /// The game's Data folder; empty: the one the server's settings name.
    pub data: String,
    pub author: String,
    /// The window's own words: "ru" or "en".
    pub words: String,
    /// The plugin's language when there is no server to say it.
    pub lang: String,
    /// Where the camera of the world was left: its cell, its spot, the way it looks.
    pub place: String,
    /// What of the world is not shown, for slower computers: `grass`, `far`, `shade`, `people`.
    pub hidden: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { server: String::new(), address: String::new(), key: String::new(), data: String::new(), author: String::new(), words: "ru".into(), lang: "ru".into(), place: String::new(), hidden: String::new() }
    }
}

/// What the server answered.
enum Heard {
    There(Result<There, Fail>),
    Done(Result<Done, Fail>),
}

/// Something asked of the server.
pub struct Job {
    rx: Receiver<Heard>,
    /// What was taken is followed by the publishing window.
    publish: bool,
    /// It sends: it cannot be called back.
    pub sends: bool,
}

/// The server's quests and the author's own together, while the author settles what both
/// changed.
struct Meeting {
    there: There,
    book: Book,
    publish: bool,
}

pub struct App {
    pub home: PathBuf,
    pub settings: Settings,
    pub folder: Folder,
    pub book: Book,
    /// `None` while it is read.
    pub game: Option<Game>,
    reading: Option<Receiver<Game>>,
    /// The language the form's texts are edited in.
    pub text_lang: Lang,
    pub selected: Option<String>,
    /// An own NPC on the screen in place of the quest.
    pub npc: Option<String>,
    /// An own item on the screen in place of both (`item`).
    pub item: Option<String>,
    filter: String,
    pub problems: Vec<Problem>,
    /// What `problems` were found in.
    checked: Option<(Book, bool)>,
    /// The plugin in place is not the one the files make: they were changed by hand, or it
    /// is gone. A save writes it.
    stale: bool,
    /// The last thing done, and whether it went well.
    pub said: Option<(bool, String)>,
    /// It is of a save, and goes with the next change.
    saved: bool,
    /// It says a save was refused, and goes when nothing is wrong any more.
    refused: bool,
    pub window: Option<Window>,
    pub clashes: Vec<Clash>,
    pub job: Option<Job>,
    meeting: Option<Meeting>,
    /// The server's side as it was last seen (`remote`).
    pub there: There,
    /// How much is changed here and not on the server.
    unsent: usize,
    /// Quests as they were taken in: one not touched since keeps its author.
    pub taken: BTreeMap<String, Quest>,
    /// The points taken in with them, the same way.
    pub taken_points: BTreeMap<String, Point>,
    pub taken_sites: BTreeMap<String, Site>,
    pub taken_items: BTreeMap<String, Item>,
    pub world: World,
    pub rules: Rules,
    /// How a kill's goal is told, while it is empty: by quest.
    pub goal_by: Option<(String, usize)>,
    /// What a quest had as a dungeon before it was made another kind.
    pub dungeon_was: Option<(String, Dungeon)>,
    /// The diagram on the screen.
    pub view: View,
    /// The window was asked to close with work not saved.
    pub closing: bool,
    leave: bool,
    aid: VecDeque<(f32, String)>,
    opened: Instant,
}

impl App {
    pub fn new(home: PathBuf) -> App {
        let mut settings: Settings = std::fs::read_to_string(home.join("nvf-editor.toml")).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default();
        let first = settings.author.is_empty();
        if settings.server.is_empty() && settings.address.is_empty() && Place::of_server(&home).is_some() {
            settings.server = home.display().to_string();
        }
        let mut aid: Vec<(f32, String)> = std::env::var("NVF_EDITOR_TEST")
            .unwrap_or_default()
            .split(';')
            .filter_map(|s| s.split_once(':').and_then(|(t, w)| Some((t.trim().parse().ok()?, w.trim().to_string()))))
            .collect();
        aid.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut app = App {
            home,
            settings,
            folder: Folder::default(),
            book: Book::default(),
            game: None,
            reading: None,
            text_lang: Lang::Ru,
            selected: None,
            npc: None,
            item: None,
            filter: String::new(),
            problems: Vec::new(),
            checked: None,
            stale: false,
            said: None,
            saved: false,
            refused: false,
            window: None,
            clashes: Vec::new(),
            job: None,
            meeting: None,
            there: There::default(),
            unsent: 0,
            taken: BTreeMap::new(),
            taken_points: BTreeMap::new(),
            taken_sites: BTreeMap::new(),
            taken_items: BTreeMap::new(),
            world: World::default(),
            rules: Rules::default(),
            goal_by: None,
            dungeon_was: None,
            view: View::default(),
            closing: false,
            leave: false,
            aid: aid.into(),
            opened: Instant::now(),
        };
        app.open();
        app.text_lang = app.lang();
        if first {
            app.window = Some(Window::settings(&app));
        } else if app.can_ask() {
            app.take(false);
        }
        app
    }

    /// The window's words.
    pub fn t<'a>(&self, en: &'a str, ru: &'a str) -> &'a str {
        if self.words() == Lang::Ru {
            ru
        } else {
            en
        }
    }

    pub fn words(&self) -> Lang {
        Lang::from_code(&self.settings.words).unwrap_or_default()
    }

    /// The language players read: the server's, which the plugin is written in.
    pub fn lang(&self) -> Lang {
        self.folder.package.lang.or_else(|| Lang::from_code(&self.settings.lang)).unwrap_or_default()
    }

    /// Read the folder the settings name, and the game's data.
    pub fn open(&mut self) {
        let address = self.settings.address.trim();
        let place = if address.is_empty() {
            Some(self.settings.server.trim()).filter(|s| !s.is_empty()).and_then(|s| Place::of_server(s.as_ref()))
        } else {
            remote::copy(&self.home, address).ok()
        };
        if place.is_none() && !address.is_empty() {
            let text = self.t("The server's address is not one: the quests are kept beside the editor", "Адрес сервера неверный: квесты хранятся рядом с редактором").to_string();
            self.said = Some((false, text));
        } else if place.is_none() && !self.settings.server.trim().is_empty() {
            let text = self.t("There is no server in this folder (no server\\server.toml): the quests are kept beside the editor", "В этой папке нет сервера (нет server\\server.toml): квесты хранятся рядом с редактором").to_string();
            self.said = Some((false, text));
        }
        self.folder = Folder::read(place.unwrap_or_else(|| Place::beside(&self.home)));
        self.there = if self.remote() { remote::base(&self.folder.place) } else { There::default() };
        self.meeting = None;
        self.book = self.folder.kept.clone();
        self.selected = self.selected.take().filter(|s| self.book.quests.contains_key(s)).or_else(|| self.book.quests.keys().next().cloned());
        self.checked = None;
        self.clashes.clear();
        self.taken.clear();
        self.taken_points.clear();
        self.taken_sites.clear();
        self.taken_items.clear();
        self.read_game();
    }

    /// The Data folder: the settings' own, or the server's.
    pub fn data(&self) -> Option<PathBuf> {
        let own = self.settings.data.trim();
        let dir = if own.is_empty() { self.folder.place.data.clone()? } else { PathBuf::from(own) };
        // The game's own folder does as well.
        [dir.join("Data"), dir].into_iter().find(|d| d.join("FalloutNV.esm").is_file())
    }

    fn read_game(&mut self) {
        self.game = None;
        self.reading = None;
        self.world.anew = true;
        let Some(dir) = self.data() else { return };
        let named = self.folder.place.plugins.clone();
        let mods = self.mods();
        let (tx, rx) = channel();
        self.reading = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(data::read(&data::plugins(&dir, mods.as_deref(), named.as_deref())));
        });
    }

    pub fn reading_game(&self) -> bool {
        self.reading.is_some()
    }

    pub fn keep_settings(&mut self) {
        let r = toml::to_string(&self.settings).map_err(|e| e.to_string()).and_then(|t| std::fs::write(self.home.join("nvf-editor.toml"), t).map_err(|e| e.to_string()));
        if let Err(e) = r {
            self.said = Some((false, format!("nvf-editor.toml: {e}")));
        }
    }

    pub fn changed(&self) -> bool {
        self.folder.changed(&self.book)
    }

    fn errors(&self) -> usize {
        self.problems.iter().filter(|p| p.error).count()
    }

    fn look(&mut self) {
        if self.checked.as_ref().is_some_and(|(b, g)| *b == self.book && *g == self.game.is_some()) {
            return;
        }
        if self.saved && self.changed() {
            self.saved = false;
            self.said = None;
        }
        let lang = self.lang();
        if let Some(g) = &mut self.game {
            g.set_own(&self.book.items, lang);
        }
        self.problems = check(&self.book, &self.folder, self.lang(), self.game.as_ref());
        self.checked = Some((self.book.clone(), self.game.is_some()));
        self.unsent = if self.remote() { merge::differ(&self.there.book(), &self.book).len() } else { 0 };
        if self.refused && self.errors() == 0 {
            self.refused = false;
            self.said = self.said.take().filter(|(good, _)| *good);
        }
        // Its masters follow the load order, which is known once the game's data is read.
        self.stale = !self.changed() && self.errors() == 0 && self.game.as_ref().is_some_and(|g| !self.folder.plugin_is_right(self.lang(), &g.order));
    }

    /// Give the quests that were never named an id of their name: it is kept for good.
    pub fn name_ids(&mut self) {
        let ids: Vec<(String, String)> = self
            .book
            .quests
            .values()
            .filter(|q| !self.folder.kept.quests.contains_key(&q.id) && q.id.strip_prefix("quest").is_some_and(|n| n.trim_start_matches('_').chars().all(|c| c.is_ascii_digit())))
            .map(|q| (q.id.clone(), q.name.shown(Lang::En).to_string()))
            .collect();
        let picked = self.selected.clone();
        for (id, name) in ids {
            self.rename(&id, &name);
            if picked.as_ref() != Some(&id) {
                self.selected.clone_from(&picked);
            }
        }
    }

    /// A point put here takes its id from its name with the first save, and keeps it.
    fn name_points(&mut self) {
        let new: Vec<(String, String)> = self.book.points.values().filter(|p| !self.folder.kept.points.contains_key(&p.id) && !self.taken_points.contains_key(&p.id)).map(|p| (p.id.clone(), p.name.clone())).collect();
        for (id, name) in new {
            if named_so(&id, &id_of(&name)) {
                continue;
            }
            let made = self.book.rename_point(&id, &name);
            self.world.renamed(&id, &made);
        }
    }

    /// The same for the places of the dungeons.
    fn name_sites(&mut self) {
        for s in self.book.sites.values_mut() {
            s.name = s.name.trim().to_string();
            s.loot = s.loot.trim().to_string();
            s.doors.iter_mut().for_each(|d| *d = d.trim().to_string());
            s.doors.retain(|d| !d.is_empty());
        }
        let new: Vec<(String, String)> = self.book.sites.values().filter(|s| !self.folder.kept.sites.contains_key(&s.id) && !self.taken_sites.contains_key(&s.id)).map(|s| (s.id.clone(), s.name.clone())).collect();
        for (id, name) in new {
            if !named_so(&id, &id_of(&name)) {
                let made = self.book.rename_site(&id, &name);
                self.world.site_renamed(&id, &made);
            }
        }
    }

    /// The same for the containers.
    pub fn name_chests(&mut self) {
        for c in self.book.chests.values_mut() {
            c.name = c.name.trim().to_string();
            c.loot = c.loot.trim().to_string();
        }
        let new: Vec<(String, String)> = self.book.chests.values().filter(|c| !self.folder.kept.chests.contains_key(&c.id)).map(|c| (c.id.clone(), c.name.clone())).collect();
        for (id, name) in new {
            if !named_so(&id, &id_of(&name)) {
                let made = self.book.rename_chest(&id, &name);
                self.world.chest_renamed(&id, &made);
            }
        }
    }

    pub fn save(&mut self) {
        self.name_ids();
        self.name_npcs();
        self.name_points();
        self.name_sites();
        self.name_chests();
        self.name_items();
        self.world.settle();
        self.look();
        // A copy of a server's may be kept unfinished: it is checked before it is published.
        if self.errors() > 0 && !self.remote() {
            let text = self.t("Not saved: put right what is red below, or make those quests drafts", "Не сохранено: исправь красное внизу или сделай эти квесты черновиками").to_string();
            self.said = Some((false, text));
            self.refused = true;
            return;
        }
        self.saved = false;
        self.refused = false;
        let when = now();
        for (id, q) in &mut self.book.quests {
            if self.folder.kept.quests.get(id) != Some(q) && self.taken.get(id) != Some(q) {
                q.trim();
                q.author = self.settings.author.trim().to_string();
                q.edited = when.clone();
            }
        }
        for (id, p) in &mut self.book.points {
            let before = self.folder.kept.points.get(id).or_else(|| self.taken_points.get(id));
            if before.is_none_or(|b| !b.same_as(p)) {
                p.author = self.settings.author.trim().to_string();
                p.made = when.clone();
            }
        }
        for (id, s) in &mut self.book.sites {
            let before = self.folder.kept.sites.get(id).or_else(|| self.taken_sites.get(id));
            if before.is_none_or(|b| !b.same_as(s)) {
                s.author = self.settings.author.trim().to_string();
                s.made = when.clone();
            }
        }
        for (id, c) in &mut self.book.chests {
            if self.folder.kept.chests.get(id).is_none_or(|b| !b.same_as(c)) {
                c.author = self.settings.author.trim().to_string();
                c.made = when.clone();
            }
        }
        for (id, i) in &mut self.book.items {
            let before = self.folder.kept.items.get(id).or_else(|| self.taken_items.get(id));
            if before.is_none_or(|b| !b.same_as(i)) {
                i.author = self.settings.author.trim().to_string();
                i.made = when.clone();
            }
        }
        let order = self.game.as_ref().map(|g| g.order.clone()).unwrap_or_default();
        // What the server's owner types for it.
        let rules = self.folder.kept.rows != self.book.rows;
        let quests = Book { rows: self.book.rows.clone(), ..self.folder.kept.clone() } != self.book;
        self.said = Some(match self.folder.save(&self.book, self.lang(), &order) {
            Err(e) => (false, format!("{}: {e}", self.t("Not saved", "Не сохранено"))),
            Ok(Saved::Clashes(c)) => {
                self.clashes = c;
                (false, self.t("Not saved yet: another author has changed the same things", "Ещё не сохранено: то же самое изменил другой автор").to_string())
            }
            Ok(Saved::Done { files, plugin }) => {
                self.book = self.folder.kept.clone();
                self.checked = None;
                self.saved = true;
                let what = match (self.folder.place.server, plugin) {
                    _ if self.remote() => self.t("Saved on this computer. Publish sends it to the server", "Сохранено на этом компьютере. Publish отправит на сервер"),
                    (false, _) => self.t("Saved beside the editor", "Сохранено рядом с редактором"),
                    (true, true) => self.t("Saved. NPCs or items of your own changed: they appear after the server's restart, the rest after `lua reload quests`", "Сохранено. Изменились свои NPC или предметы: они появятся после restart сервера, остальное после `lua reload quests`"),
                    (true, false) if files > 0 && rules && quests => self.t("Saved: type `rules reload` and `lua reload quests` in the server's window", "Сохранено: набери в окне сервера `rules reload` и `lua reload quests`"),
                    (true, false) if files > 0 && rules => self.t("Saved: type `rules reload` in the server's window", "Сохранено: набери в окне сервера `rules reload`"),
                    (true, false) if files > 0 => self.t("Saved: `lua reload quests` on the server is enough", "Сохранено: на сервере достаточно `lua reload quests`"),
                    _ => self.t("Nothing to save", "Сохранять нечего"),
                };
                (true, what.to_string())
            }
        });
    }

    /// The quests are a copy of a server's, reached by its address.
    pub fn remote(&self) -> bool {
        self.folder.place.remote.is_some()
    }

    fn can_ask(&self) -> bool {
        self.remote() && !self.settings.key.trim().is_empty() && self.job.is_none()
    }

    fn ask(&mut self, publish: bool, sends: bool, what: impl FnOnce(&str, &str) -> Heard + Send + 'static) {
        let (address, key) = (self.settings.address.trim().to_string(), self.settings.key.trim().to_string());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(what(&address, &key));
        });
        self.job = Some(Job { rx, publish, sends });
    }

    /// Take what the server has now; `publish`: then show what would be sent.
    pub fn take(&mut self, publish: bool) {
        self.ask(publish, false, |a, k| Heard::There(remote::take(a, k)));
    }

    /// Save, bring the server's quests in, then show what would be sent.
    pub fn publish(&mut self) {
        if self.changed() {
            self.save();
        }
        if self.changed() {
            return;
        }
        self.look();
        if self.errors() > 0 {
            let text = self.t("Not published: put right what is red below, or make those quests drafts", "Не опубликовано: исправь красное внизу или сделай эти квесты черновиками").to_string();
            self.said = Some((false, text));
            self.refused = true;
            return;
        }
        self.take(true);
    }

    /// Send what differs from the server's; `restart`: have it restart for NPCs and items of the authors' own.
    pub fn send(&mut self, restart: bool) {
        let what = Put { restart, ..Put::of(&self.there, &self.book) };
        self.ask(true, true, move |a, k| Heard::Done(remote::publish(a, k, &what)));
    }

    fn say_fail(&mut self, w: &Words) {
        self.saved = false;
        self.said = Some((false, w.shown(self.words()).to_string()));
    }

    fn heard(&mut self) {
        let Some(job) = &self.job else { return };
        let Ok(heard) = job.rx.try_recv() else { return };
        let publish = job.publish;
        self.job = None;
        match heard {
            Heard::There(Ok(there)) => {
                let (book, clashes) = merge::merge(&self.there.book(), &self.book, &there.book());
                self.meeting = Some(Meeting { there, book, publish });
                self.clashes = clashes;
                if self.clashes.is_empty() {
                    self.met();
                }
            }
            Heard::Done(Ok(done)) => {
                // What was sent is the server's now, with the author's name and the time in it.
                let book = done.there.book();
                if self.keep(&book, done.there) {
                    let text = match (done.restart_in, self.there.waits) {
                        (Some(s), _) => {
                            let min = s.div_ceil(60);
                            format!("{} {min} {}", self.t("Published: quests and lines are on the server already. For the new NPCs and items it restarts in", "Опубликовано: квесты и реплики уже на сервере. Ради новых NPC и предметов он перезапустится через"), self.t("min at most, the players are warned", "мин или раньше, игроков предупредят"))
                        }
                        (None, true) => self.t("Published: quests and lines are on the server already. NPCs and items of your own that are new or changed appear after its next restart", "Опубликовано: квесты и реплики уже на сервере. Новые и изменённые свои NPC и предметы появятся после его следующего restart").to_string(),
                        (None, false) if done.now => self.t("Published: it is on the server already, no restart needed", "Опубликовано: на сервере уже работает, restart не нужен").to_string(),
                        (None, false) => self.t("Published", "Опубликовано").to_string(),
                    };
                    self.said = Some((true, text));
                    self.saved = true;
                }
            }
            Heard::Done(Err(Fail::Changed)) => {
                let text = self.t("Another author has published meanwhile: look at the list and publish again", "Пока ты отправлял, другой автор что-то опубликовал: проверь список и отправь ещё раз").to_string();
                self.said = Some((false, text));
                self.take(true);
            }
            Heard::There(Err(Fail::Changed)) => {}
            Heard::There(Err(Fail::Say(w))) | Heard::Done(Err(Fail::Say(w))) => self.say_fail(&w),
        }
    }

    /// Write `book` into the copy, and `there` as what the server has. In this order: cut
    /// short between the two, the server's own changes are only taken once more.
    fn keep(&mut self, book: &Book, there: There) -> bool {
        let r = match self.folder.save(book, self.lang(), &[]) {
            Ok(Saved::Done { .. }) => remote::keep_base(&self.folder.place, &there),
            Ok(Saved::Clashes(_)) => Err(self.t("the files in quests-editor were changed meanwhile: read them again", "файлы в quests-editor тем временем изменились: перечитай их").to_string()),
            Err(e) => Err(e),
        };
        if let Err(e) = r {
            self.said = Some((false, e));
            return false;
        }
        let order = self.folder.place.plugins.clone();
        self.folder = remote::open(self.folder.place.clone(), &there);
        self.there = there;
        self.book = self.folder.kept.clone();
        self.selected = self.selected.take().filter(|s| self.book.quests.contains_key(s)).or_else(|| self.book.quests.keys().next().cloned());
        self.checked = None;
        self.taken.clear();
        self.taken_points.clear();
        self.taken_sites.clear();
        self.taken_items.clear();
        if self.folder.place.plugins != order {
            self.read_game();
        }
        true
    }

    /// The server's quests and the author's are settled: they are kept together.
    fn met(&mut self) {
        let Some(m) = self.meeting.take() else { return };
        if !self.keep(&m.book, m.there) {
            return;
        }
        let what = Put::of(&self.there, &self.book);
        if m.publish && (!what.is_empty() || (self.there.waits && self.there.restart)) {
            self.window = Some(Window::Publish(false));
            return;
        }
        let text = match m.publish {
            true => self.t("Nothing to publish: the server has the same", "Публиковать нечего: на сервере то же самое").to_string(),
            false => format!("{}: {}", self.t("Taken from the server, quests", "Взято с сервера, квестов"), self.there.quests.len()),
        };
        self.said = Some((true, text));
        self.saved = true;
    }

    /// One of the things both changed is settled, before anything is written.
    pub fn settle(&mut self, thing: &Thing, mine: bool) {
        match &mut self.meeting {
            Some(m) if mine => merge::take(&mut m.book, &self.book, thing),
            Some(_) => {}
            None => self.folder.settle_clash(thing, mine, &mut self.book),
        }
    }

    /// All of them are.
    pub fn settled(&mut self) {
        if self.meeting.is_some() {
            self.met();
        } else {
            self.save();
        }
    }

    pub fn settle_later(&mut self) {
        self.clashes.clear();
        self.meeting = None;
    }

    pub fn add_quest(&mut self, like: Option<&str>) {
        let old = like.and_then(|id| self.book.quests.get(id)).cloned();
        let id = self.book.free_id(old.as_ref().map_or("quest", |q| q.id.as_str()));
        let mut q = match &old {
            // A copy is a draft with topics of its own.
            Some(q) => Quest { off: true, ..q.clone() },
            None => Quest::new(&id, ""),
        };
        q.become_new(&id);
        if old.is_some() {
            for w in [&mut q.name.en, &mut q.name.ru] {
                if !w.is_empty() {
                    w.push_str(" (2)");
                }
            }
        } else {
            q.name = Words::default();
        }
        let folder = like.and_then(|l| self.book.folders.get(l)).cloned();
        if let Some(f) = folder {
            self.book.folders.insert(id.clone(), f);
        }
        self.book.quests.insert(id.clone(), q);
        self.book.settle_forms();
        self.selected = Some(id);
        (self.npc, self.item) = (None, None);
    }

    /// A new diagram: a dialogue of two lines, or a quest with a step.
    pub fn add_diagram(&mut self, quest: bool) {
        self.add_quest(None);
        let Some(q) = self.selected.as_ref().and_then(|id| self.book.quests.get_mut(id)) else { return };
        q.kind = Kind::Graph;
        q.nodes = vec![Node::new("n1", Step::Talk, 0, 0)];
        if quest {
            let step = Node { next: "n3".into(), ..Node::new("n2", Step::Go, 320, 0) };
            q.nodes.extend([step, Node::new("n3", Step::End, 640, 0)]);
            q.nodes[0].answers[0].next = "n2".into();
        }
        q.nodes[0].answers.push(Default::default());
        q.settle();
        self.book.settle_forms();
    }

    /// A new quest to use a thing: a talk, the thing, the reward.
    pub fn add_use(&mut self) {
        self.add_diagram(true);
        let Some(q) = self.selected.as_ref().and_then(|id| self.book.quests.get_mut(id)) else { return };
        q.nodes[1] = Node { next: "n3".into(), ..Node::new("n2", Step::Use, 320, 0) };
        q.settle();
    }

    /// Give a quest that is in no file yet the id `to`, or one like it.
    pub fn rename(&mut self, id: &str, to: &str) {
        let to = id_of(to);
        if to.is_empty() || to == id || self.folder.kept.quests.contains_key(id) {
            return;
        }
        let Some(mut q) = self.book.quests.remove(id) else { return };
        let to = self.book.free_id(&to);
        q.become_new(&to);
        for other in self.book.quests.values_mut().filter(|o| o.terms.after == id) {
            other.terms.after = to.clone();
        }
        if let Some(f) = self.book.folders.remove(id) {
            self.book.folders.insert(to.clone(), f);
        }
        self.book.quests.insert(to.clone(), q);
        self.book.settle_forms();
        self.view.renamed(id, &to);
        self.selected = Some(to);
    }

    pub fn delete(&mut self, id: &str) {
        if self.folder.kept.quests.contains_key(id) {
            self.book.remove(id);
        } else {
            self.book.quests.remove(id);
            self.book.folders.remove(id);
        }
        self.selected = self.book.quests.keys().next().cloned();
    }

    /// Quests of another author's file, to be chosen from.
    pub fn take_in(&mut self, path: &std::path::Path) {
        match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| Bundle::read(&t)) {
            Ok(b) => self.window = Some(Window::take_in(b, &self.book)),
            Err(e) => self.said = Some((false, format!("{}: {e}", path.display()))),
        }
    }

    /// Take the quests `ids` of `b` in: they are written with the next save.
    pub fn put_in(&mut self, b: &Bundle, ids: &[String]) {
        let had: Vec<String> = self.book.points.keys().cloned().collect();
        let had_sites: Vec<String> = self.book.sites.keys().cloned().collect();
        let had_items: Vec<String> = self.book.items.keys().cloned().collect();
        for id in ids {
            b.put(&mut self.book, id);
        }
        self.taken_points.extend(self.book.points.iter().filter(|(k, _)| !had.contains(k)).map(|(k, p)| (k.clone(), p.clone())));
        self.taken_sites.extend(self.book.sites.iter().filter(|(k, _)| !had_sites.contains(k)).map(|(k, s)| (k.clone(), s.clone())));
        self.taken_items.extend(self.book.items.iter().filter(|(k, _)| !had_items.contains(k)).map(|(k, i)| (k.clone(), i.clone())));
        // Their numbers may have moved for the others'.
        self.taken.extend(ids.iter().filter_map(|i| Some((i.clone(), self.book.quests.get(i)?.clone()))));
        self.selected = ids.first().cloned();
        (self.npc, self.item) = (None, None);
        self.said = Some((true, format!("{}: {}", self.t("Taken in, not saved yet", "Импортировано, ещё не сохранено"), ids.len())));
    }

    fn test_aid(&mut self, ctx: &egui::Context) {
        let at = self.opened.elapsed().as_secs_f32();
        while self.aid.front().is_some_and(|(t, _)| *t <= at) {
            let (_, what) = self.aid.pop_front().expect("checked");
            let (verb, rest) = what.split_once(' ').unwrap_or((&what, ""));
            match (verb, rest) {
                ("shot", path) => {
                    let path = PathBuf::from(path);
                    ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                        let [w, h] = img.size;
                        let rgba: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                        match image::save_buffer(&path, &rgba, w as u32, h as u32, image::ColorType::Rgba8) {
                            Ok(()) => println!("nvf-editor: screenshot saved to {}", path.display()),
                            Err(e) => eprintln!("nvf-editor: screenshot {}: {e}", path.display()),
                        }
                    })));
                }
                ("quest", id) => (self.selected, self.npc, self.item) = (Some(id.to_string()), None, None),
                ("npc", "new") => self.window = Some(Window::Pick(Picker::new(For::NewNpc))),
                ("npc", key) => (self.npc, self.item) = (Some(key.to_string()), None),
                ("item", "new") => self.window = Some(Window::Pick(Picker::new(For::NewItem))),
                ("item", id) => self.show_item(id),
                ("open", "settings") => self.window = Some(Window::settings(self)),
                ("open", "export") => self.window = Some(Window::send(self)),
                ("open", "import") => self.window = Some(Window::choose_file()),
                ("open", "pick") => self.window = Some(Window::Pick(Picker::item())),
                ("add", "quest") => self.add_diagram(true),
                ("add", "dialogue") => self.add_diagram(false),
                ("add", "dungeon") => self.add_dungeon(None),
                ("add", "use") => self.add_use(),
                ("add", _) => self.add_quest(None),
                ("node", id) => {
                    if let Some(q) = self.selected.clone() {
                        self.view.go(&q, id);
                    }
                }
                ("world", place) => self.show_world(place),
                ("site", id) => self.show_site(id),
                ("chest", id) => self.show_chest(id),
                ("rule", id) => {
                    let (w, name) = id.split_once(' ').unwrap_or((id, ""));
                    if let Some(s) = nvf_quests::rows::Sort::of_word(w) {
                        self.show_rule(&(s, name.to_string()));
                    }
                }
                ("play", _) => self.window = self.selected.clone().map(Window::play),
                ("save", _) => self.save(),
                ("take", _) => self.take(false),
                ("publish", _) => self.publish(),
                ("send", restart) => {
                    self.window = None;
                    self.send(restart == "restart");
                }
                ("close", _) => {
                    self.leave = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                _ => eprintln!("nvf-editor: NVF_EDITOR_TEST: {what}?"),
            }
        }
    }

    fn top(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            self.tabs(ui);
            ui.separator();
            let changed = self.changed();
            let save_it = changed || self.stale;
            let save = egui::Button::new(RichText::new(self.t("Save", "Сохранить")).strong());
            if ui.add_enabled(save_it, save).on_hover_text("Ctrl+S").clicked() || (save_it && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S))) {
                self.save();
            }
            if ui.add_enabled(changed, egui::Button::new(self.t("Undo all", "Отменить всё"))).on_hover_text(self.t("Read the files again and forget what was changed here", "Перечитать файлы и забыть всё, что изменено здесь")).clicked() {
                self.window = Some(Window::Forget);
            }
            if self.remote() {
                let can = self.can_ask();
                let no_key = self.t("Write the server's address and your key in the settings", "Впиши в настройках адрес сервера и свой ключ").to_string();
                if ui.add_enabled(can && !changed, egui::Button::new(self.t("Take from the server", "Взять с сервера"))).on_hover_text(self.t("What other authors have published comes here; your own changes stay", "Сюда придёт то, что опубликовали другие авторы; твои правки останутся")).on_disabled_hover_text(if can { self.t("Save first", "Сначала сохрани") } else { &no_key }).clicked() {
                    self.take(false);
                }
                let name = if self.unsent > 0 { format!("Publish ({})", self.unsent) } else { "Publish".to_string() };
                if ui.add_enabled(can, egui::Button::new(RichText::new(name).strong())).on_hover_text(self.t("Send your changes to the server. You see the list first", "Отправить свои правки на сервер. Сначала увидишь список")).on_disabled_hover_text(&no_key).clicked() {
                    self.publish();
                }
            } else if ui.add_enabled(!changed, egui::Button::new(self.t("Read again", "Перечитать"))).on_hover_text(self.t("See what other authors have saved", "Увидеть, что сохранили другие авторы")).clicked() {
                self.open();
            }
            ui.separator();
            if ui.button(self.t("Export…", "Экспорт…")).on_hover_text(self.t("Quests in one file, for another author", "Квесты одним файлом, чтобы отправить другому автору")).clicked() {
                self.name_ids();
                self.window = Some(Window::send(self));
            }
            if ui.button(self.t("Import…", "Импорт…")).on_hover_text(self.t("Take in another author's quests (or drop the file on this window)", "Взять квесты другого автора (или перетащи файл на окно)")).clicked() {
                self.window = Some(Window::choose_file());
            }
            ui.separator();
            ui.label(self.t("Texts in", "Тексты на")).on_hover_text(self.t("Which language's texts the form shows", "Тексты какого языка показывает форма"));
            ui.selectable_value(&mut self.text_lang, Lang::Ru, "ru");
            ui.selectable_value(&mut self.text_lang, Lang::En, "en");
            let l = self.lang().code();
            ui.label(RichText::new(if self.words() == Lang::Ru { format!("(игроки видят {l})") } else { format!("(players see {l})") }).weak());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(self.t("Settings", "Настройки")).clicked() {
                    self.window = Some(Window::settings(self));
                }
                if self.reading_game() {
                    ui.spinner();
                    ui.label(RichText::new(self.t("reading the game's data", "читаю данные игры")).weak());
                } else if self.game.is_none() {
                    ui.label(RichText::new(self.t("no game data: set the folder", "нет данных игры: укажи папку")).color(AMBER));
                }
            });
        });
        ui.add_space(4.0);
    }

    fn bottom(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        if let Some((good, text)) = &self.said {
            ui.label(RichText::new(text).color(if *good { GREEN } else { RED }));
        }
        let there = self.there.problems.iter().map(|p| format!("{}: {p}", self.t("On the server", "На сервере")));
        let read: Vec<String> = there.collect::<Vec<_>>().iter().chain(&self.folder.problems).chain(self.game.iter().flat_map(|g| &g.problems)).cloned().collect();
        let words = self.words();
        let mut go = None;
        egui::ScrollArea::vertical().id_salt("problems").max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
            if self.stale {
                ui.label(RichText::new(self.t("OnlineQuests.esp is not the one your own NPCs and items make: press Save to write it", "OnlineQuests.esp не соответствует своим NPC и предметам: нажми «Сохранить», чтобы записать его")).color(AMBER));
            }
            for p in read {
                ui.label(RichText::new(p).color(RED));
            }
            // The chosen quest's first, errors before warnings.
            let mut list: Vec<&Problem> = self.problems.iter().collect();
            let item = self.shown_item();
            let npc = self.shown_npc().filter(|_| item.is_none());
            let rule = self.rules.picked().filter(|_| self.rules.on);
            let site = self.world.site.as_ref().filter(|_| self.world.on);
            let chest = self.world.chest().filter(|_| self.world.on);
            let shown = |p: &Problem| if p.chest.is_some() { p.chest.as_ref() == chest } else if self.world.on && p.site.is_some() { p.site.as_ref() == site } else if self.rules.on { p.row == rule && rule.is_some() } else if p.item.is_some() || item.is_some() { p.item == item } else if npc.is_some() { p.npc == npc } else { p.quest == self.selected };
            list.sort_by_key(|p| (!shown(p), !p.error));
            for p in list {
                if !p.error && (p.quest.is_some() || p.npc.is_some() || p.row.is_some() || p.chest.is_some() || p.item.is_some()) && !shown(p) {
                    continue;
                }
                let node = p.node.as_ref().map(|n| format!(", {n}")).unwrap_or_default();
                let who = p.quest.as_ref().map(|q| format!("{q}{node}: ")).or_else(|| p.row.as_ref().map(|r| format!("{}. ", self.rule_called(r)))).unwrap_or_default();
                let text = RichText::new(format!("{who}{}", p.text.of(words))).color(if p.error { RED } else { AMBER });
                if ui.add(egui::Label::new(text).sense(egui::Sense::click())).clicked() {
                    go = Some((p.quest.clone(), p.node.clone(), p.npc.clone(), p.row.clone(), p.site.clone(), p.chest.clone(), p.item.clone()));
                }
            }
            if self.problems.is_empty() && self.said.is_none() && !self.stale {
                ui.label(RichText::new(self.t("Nothing is wrong", "Ошибок нет")).weak());
            }
        });
        if let Some((quest, node, npc, row, site, chest, item)) = go {
            if let Some(chest) = chest {
                self.show_chest(&chest);
            } else if let Some(site) = site {
                self.show_site(&site);
            } else if let Some(row) = row {
                self.show_rule(&row);
            } else {
                self.rules.on = false;
            }
            if npc.is_some() {
                (self.npc, self.item) = (npc, None);
            }
            if let Some(item) = item {
                self.show_item(&item);
            }
            if let Some(quest) = quest {
                if let Some(n) = node {
                    self.view.go(&quest, &n);
                }
                self.selected = Some(quest);
                (self.npc, self.item) = (None, None);
            }
        }
        ui.add_space(4.0);
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.menu_button(self.t("+ New", "+ Новый"), |ui| {
                if ui.button(self.t("Quest of steps (nodes)", "Квест из шагов (ноды)")).clicked() {
                    self.add_diagram(true);
                }
                if ui.button(self.t("Quest to use a thing (nodes)", "Квест «активировать предмет» (ноды)")).clicked() {
                    self.add_use();
                }
                if ui.button(self.t("Dialogue (nodes)", "Диалог (ноды)")).clicked() {
                    self.add_diagram(false);
                }
                if ui.button(self.t("Simple quest (a form)", "Простой квест (форма)")).clicked() {
                    self.add_quest(None);
                }
                if ui.button(self.t("Closed dungeon", "Закрытый данж")).clicked() {
                    self.add_dungeon(None);
                }
                ui.separator();
                let hint = self.t("The game's data is not read: set its folder in the settings", "Данные игры не прочитаны: укажи папку в настройках");
                if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("An NPC of your own", "Свой NPC"))).on_disabled_hover_text(hint).clicked() {
                    self.window = Some(Window::Pick(Picker::new(For::NewNpc)));
                }
                if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("An item of your own (a quest item)", "Свой предмет (квестовый)"))).on_disabled_hover_text(hint).clicked() {
                    self.window = Some(Window::Pick(Picker::new(For::NewItem)));
                }
            });
            let (item, npc, picked) = (self.shown_item(), self.shown_npc(), self.selected.clone());
            let some = item.is_some() || npc.is_some() || picked.is_some();
            if ui.add_enabled(some, egui::Button::new(self.t("Copy", "Копия"))).clicked() {
                match (&item, &npc) {
                    (Some(i), _) => self.copy_item(i),
                    (_, Some(k)) => self.copy_npc(k),
                    _ => self.add_quest(picked.as_deref()),
                }
            }
            if ui.add_enabled(some, egui::Button::new(self.t("Delete", "Удалить"))).clicked() {
                self.window = item.map(Window::DeleteItem).or(npc.map(Window::DeleteNpc)).or(picked.map(Window::Delete));
            }
        });
        let hint = self.t("search", "поиск");
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text(hint).desired_width(f32::INFINITY));
        ui.separator();
        let find = self.filter.to_lowercase();
        // By folder; the quests of none first.
        let mut rows: Vec<(String, &Quest)> = self
            .book
            .quests
            .values()
            .filter(|q| find.is_empty() || [&q.id, &q.name.en, &q.name.ru, &q.author, &q.giver].iter().any(|t| t.to_lowercase().contains(&find)))
            .map(|q| (self.book.folders.get(&q.id).cloned().unwrap_or_default(), q))
            .collect();
        rows.sort_by_key(|(f, q)| (f.clone(), q.name.shown(self.text_lang).to_lowercase()));
        let mut pick = None;
        let (mut pick_npc, mut pick_item) = (None, None);
        let on_npc = self.shown_npc().is_some() || self.shown_item().is_some();
        egui::ScrollArea::vertical().id_salt("quests").auto_shrink([false, false]).show(ui, |ui| {
            let mut under = String::new();
            for (folder, q) in rows {
                if folder != under {
                    ui.add_space(4.0);
                    ui.label(RichText::new(&folder).small().strong());
                    under = folder;
                }
                let name = match q.name.shown(self.text_lang) {
                    "" => q.id.as_str(),
                    n => n,
                };
                let wrong = self.problems.iter().any(|p| p.error && p.quest.as_ref() == Some(&q.id));
                let mut text = RichText::new(match self.folder.kept.quests.get(&q.id) == Some(q) {
                    true => name.to_string(),
                    false => format!("{name} *"),
                });
                if wrong {
                    text = text.color(RED);
                } else if q.off {
                    text = text.weak().italics();
                }
                let about = format!("{}{}{}", q.id, if q.author.is_empty() { String::new() } else { format!("\n{} {}", q.author, q.edited) }, if q.off { self.t("\na draft", "\nчерновик") } else { "" });
                if ui.selectable_label(!on_npc && self.selected.as_ref() == Some(&q.id), text).on_hover_text(about).clicked() {
                    pick = Some(q.id.clone());
                }
            }
            pick_npc = self.npc_list(ui, &find);
            pick_item = self.item_list(ui, &find);
        });
        if pick.is_some() {
            self.selected = pick;
            (self.npc, self.item) = (None, None);
        } else if pick_npc.is_some() {
            (self.npc, self.item) = (pick_npc, None);
        } else if pick_item.is_some() {
            self.item = pick_item;
        }
    }
}

/// Whether the id is the one a name makes, or the next one like it.
pub fn named_so(id: &str, to: &str) -> bool {
    id == to || id.strip_prefix(to).and_then(|n| n.strip_prefix('_')).is_some_and(|n| n.bytes().all(|c| c.is_ascii_digit()))
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(g) = self.reading.as_ref().and_then(|r| r.try_recv().ok()) {
            self.game = Some(g);
            self.reading = None;
        }
        self.heard();
        self.test_aid(ctx);
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.take_in(&path);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.leave && self.changed() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = true;
        }
        self.look();
        if self.reading.is_some() || self.job.is_some() || !self.aid.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.keep_place();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| self.top(ui));
        egui::Panel::bottom("bottom").show(ui, |ui| self.bottom(ui));
        if self.world.on {
            self.world_page(ui, frame);
        } else if self.rules.on {
            self.rules_page(ui);
        } else {
            egui::Panel::left("list").default_size(270.0).show(ui, |ui| self.list(ui));
            egui::CentralPanel::default().show(ui, |ui| self.form(ui));
        }
        let ctx = ui.ctx().clone();
        self.windows(&ctx);
    }
}

impl App {
    /// Leave without saving.
    pub fn quit(&mut self, ctx: &egui::Context) {
        self.leave = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Change a line of the server's package.toml, and see the folder as it is then.
    pub fn set_package(&mut self, key: &str, value: &str) {
        match Package::set(&self.folder.place.package, key, value) {
            Ok(()) => {
                let there = Folder::read(self.folder.place.clone());
                self.folder.package = there.package;
                self.checked = None;
                if key == "lang" && !self.changed() {
                    // The NPCs' names in the other language: the plugin is written again.
                    let order = self.game.as_ref().map(|g| g.order.clone()).unwrap_or_default();
                    if let Err(e) = self.folder.write_plugin(self.lang(), &order) {
                        self.said = Some((false, e));
                        return;
                    }
                }
                let text = self.t("package.toml changed: the server needs a restart", "package.toml изменён: серверу нужен restart").to_string();
                self.said = Some((true, text));
            }
            Err(e) => self.said = Some((false, e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quest_is_made_named_and_copied() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-app-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::new(dir.clone());
        a.add_quest(None);
        a.rename("quest", "Десять шкур");
        assert_eq!(a.selected.as_deref(), Some("desyat_shkur"));
        assert_eq!(a.book.quests["desyat_shkur"].offer, "MPE_desyat_shkur_Offer");
        a.add_quest(Some("desyat_shkur"));
        let copy = &a.book.quests["desyat_shkur_2"];
        assert_eq!((copy.done.as_str(), copy.off), ("MPE_desyat_shkur_2_Done", true));
        assert_ne!(copy.form, a.book.quests["desyat_shkur"].form);
        // One taken in keeps its author until it is changed here.
        let mut b = Bundle::of(&a.book, ["desyat_shkur"]);
        b.quests[0].id = "hers".into();
        b.quests[0].author = "Anna".into();
        a.put_in(&b, &["hers".into()]);
        a.settings.author = "Bob".into();
        a.save();
        assert_eq!((a.book.quests["hers"].author.as_str(), a.book.quests["desyat_shkur"].author.as_str()), ("Anna", "Bob"));
        a.book.quests.get_mut("hers").unwrap().caps = 5;
        a.save();
        assert_eq!(a.book.quests["hers"].author, "Bob");
        // One never named takes its name as it is saved.
        a.add_quest(None);
        a.book.quests.get_mut("quest").unwrap().name = Words::new("Gecko cull", "");
        a.selected = Some("desyat_shkur".into());
        a.name_ids();
        assert!(a.book.quests.contains_key("gecko_cull"));
        assert_eq!(a.selected.as_deref(), Some("desyat_shkur"));
        // One saved keeps its id, and loses the spaces around its texts.
        a.book.quests.get_mut("gecko_cull").unwrap().offer_say = Words::new(" Anything to do? ", "");
        a.save();
        assert_eq!(a.book.quests["gecko_cull"].offer_say.en, "Anything to do?");
        assert!(a.said.as_ref().unwrap().0, "{:?}", a.said);
        assert!(!a.changed());
        a.rename("desyat_shkur", "other");
        assert!(a.book.quests.contains_key("desyat_shkur"));
        a.delete("desyat_shkur");
        a.save();
        assert!(a.book.retired.contains("desyat_shkur"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A server's file port in this process: its address as players join it, and its folder.
    fn server(name: &str) -> (String, PathBuf) {
        use nvf_quests::{authors::Authors, host::Host};
        use std::io::BufRead;
        let dir = std::env::temp_dir().join(format!("nvf-editor-server-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let place = Place { package: dir.join("quests"), mods: dir.join("mods"), server: true, scripts: true, ..Default::default() };
        std::fs::create_dir_all(&place.package).unwrap();
        std::fs::write(place.package.join("package.toml"), "enabled = true\n[config]\nlang = \"en\"\n").unwrap();
        std::fs::write(place.package.join("main.luau"), "nvf.files").unwrap();
        let mut a = Authors::default();
        a.add("Anna").unwrap();
        a.add("Bob").unwrap();
        a.set_restart("Bob", true);
        a.write(&dir.join("quest-authors.toml")).unwrap();
        let mut host = Host::new(place, dir.join("quest-authors.toml"), vec!["FalloutNV.esm".into()], None, 90).unwrap();
        host.wrong_wait = Duration::ZERO;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().flatten() {
                let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                let mut head = String::new();
                while r.read_line(&mut head).unwrap() > 2 {}
                host.answer(&head, "test", &mut r, &mut &s).unwrap();
            }
        });
        (format!("127.0.0.1:{}", port - 1), dir)
    }

    /// An author's editor, with what the server has taken.
    fn author(name: &str, address: &str, server: &std::path::Path) -> App {
        let home = server.join(format!("editor-{name}"));
        std::fs::create_dir_all(&home).unwrap();
        let key = nvf_quests::authors::Authors::read(&server.join("quest-authors.toml")).unwrap().named(name).unwrap().key.clone();
        let s = Settings { address: address.into(), key, author: name.into(), words: "en".into(), ..Default::default() };
        std::fs::write(home.join("nvf-editor.toml"), toml::to_string(&s).unwrap()).unwrap();
        let mut a = App::new(home);
        answered(&mut a);
        a
    }

    fn answered(a: &mut App) {
        for _ in 0..500 {
            a.heard();
            if a.job.is_none() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no answer");
    }

    fn write(a: &mut App, name: &str) {
        a.add_quest(None);
        let id = a.selected.clone().unwrap();
        a.rename(&id, name);
        let id = a.selected.clone().unwrap();
        let giver = a.book.npc_for("GSSunnySmiles", "FalloutNV.esm", 0x104E84, Words::new("Sunny", ""));
        let q = a.book.quests.get_mut(&id).unwrap();
        (q.off, q.giver, q.item) = (false, giver, "GeckoHide".into());
        for w in [&mut q.name, &mut q.offer_say, &mut q.offer_answer, &mut q.done_say, &mut q.done_answer] {
            *w = Words::new(name, "");
        }
    }

    fn publish(a: &mut App, restart: bool) {
        a.publish();
        answered(a);
        assert!(matches!(a.window, Some(Window::Publish(_))), "{:?}", a.said);
        a.window = None;
        a.send(restart);
        answered(a);
    }

    fn said(a: &App) -> &str {
        &a.said.as_ref().expect("something was said").1
    }

    #[test]
    fn two_authors_publish_to_one_server() {
        let (address, dir) = server("two");
        let (mut anna, mut bob) = (author("Anna", &address, &dir), author("Bob", &address, &dir));
        assert_eq!((said(&anna), anna.lang()), ("Taken from the server, quests: 0", Lang::En));
        write(&mut anna, "Hides");
        publish(&mut anna, true);
        assert!(said(&anna).contains("no restart needed"), "{}", said(&anna));
        assert!(dir.join("quests/quests/hides.toml").is_file() && !dir.join("mods/OnlineQuests.esp.staged").exists());
        // Bob, who has not seen it, sends his: hers comes to him on the way and stays.
        write(&mut bob, "Meat");
        publish(&mut bob, true);
        assert!(said(&bob).contains("no restart needed"), "{}", said(&bob));
        assert_eq!(bob.book.quests.keys().collect::<Vec<_>>(), ["hides", "meat"]);
        bob.look();
        assert_eq!((bob.book.quests["hides"].author.as_str(), bob.unsent), ("Anna", 0));
        anna.take(false);
        answered(&mut anna);
        assert_eq!(anna.book.quests.len(), 2);
        // Both change one: Bob is asked, and Anna's stays until he says so.
        anna.book.quests.get_mut("meat").unwrap().caps = 5;
        publish(&mut anna, false);
        bob.book.quests.get_mut("meat").unwrap().caps = 9;
        bob.publish();
        answered(&mut bob);
        assert_eq!((bob.clashes.len(), bob.clashes[0].theirs.as_deref()), (1, Some("Anna")));
        let c = bob.clashes.remove(0);
        bob.settle(&c.thing, true);
        bob.settled();
        assert!(matches!(bob.window, Some(Window::Publish(_))));
        bob.window = None;
        // She sends once more before he does: he is not let over it, and looks again.
        anna.book.quests.get_mut("meat").unwrap().xp = 7;
        publish(&mut anna, false);
        bob.send(false);
        answered(&mut bob);
        assert_eq!(bob.clashes.len(), 1);
        let c = bob.clashes.remove(0);
        bob.settle(&c.thing, false);
        bob.settled();
        assert_eq!((bob.book.quests["meat"].caps, bob.book.quests["meat"].xp), (5, 7));
        assert!(said(&bob).contains("the server has the same") || matches!(bob.window, Some(Window::Publish(_))));
        // A key taken back, and a server that is away: said, and the copy stays.
        std::fs::write(dir.join("quest-authors.toml"), "[[author]]\nname = \"C\"\nkey = \"nvq-0000000000000000000000000000\"\n").unwrap();
        anna.take(false);
        answered(&mut anna);
        assert!(said(&anna).contains("refused your key") && anna.book.quests.len() == 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
