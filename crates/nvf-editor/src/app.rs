//! The window's state and what its buttons do; the panels around the form.

use crate::check::{check, Problem};
use crate::data::{self, Game};
use crate::folder::{Clash, Folder, Package, Place, Saved};
use crate::model::{id_of, Book, Bundle, Kind, Lang, Quest, Words};
use crate::windows::{Picker, Window};
use eframe::egui::{self, Color32, RichText};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const RED: Color32 = Color32::from_rgb(240, 100, 90);
pub const AMBER: Color32 = Color32::from_rgb(235, 180, 80);
pub const GREEN: Color32 = Color32::from_rgb(120, 200, 120);

/// `nvf-editor.toml`, beside the editor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The server's folder (nvf-server.exe's); empty: none, the quests are kept beside.
    pub server: String,
    /// The game's Data folder; empty: the one the server's settings name.
    pub data: String,
    pub author: String,
    /// The window's own words: "ru" or "en".
    pub words: String,
    /// The plugin's language when there is no server to say it.
    pub lang: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { server: String::new(), data: String::new(), author: String::new(), words: "ru".into(), lang: "ru".into() }
    }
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
    filter: String,
    problems: Vec<Problem>,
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
    /// Quests as they were taken in: one not touched since keeps its author.
    pub taken: BTreeMap<String, Quest>,
    /// How a kill's goal is told, while it is empty: by quest.
    pub goal_by: Option<(String, usize)>,
    /// The window was asked to close with work not saved.
    pub closing: bool,
    leave: bool,
    aid: VecDeque<(f32, String)>,
    opened: Instant,
}

/// The time now as a quest's `edited` has it, in UTC.
fn now() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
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

impl App {
    pub fn new(home: PathBuf) -> App {
        let mut settings: Settings = std::fs::read_to_string(home.join("nvf-editor.toml")).ok().and_then(|t| toml::from_str(&t).ok()).unwrap_or_default();
        let first = settings.author.is_empty();
        if settings.server.is_empty() && Place::of_server(&home).is_some() {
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
            filter: String::new(),
            problems: Vec::new(),
            checked: None,
            stale: false,
            said: None,
            saved: false,
            refused: false,
            window: None,
            clashes: Vec::new(),
            taken: BTreeMap::new(),
            goal_by: None,
            closing: false,
            leave: false,
            aid: aid.into(),
            opened: Instant::now(),
        };
        app.open();
        app.text_lang = app.lang();
        if first {
            app.window = Some(Window::settings(&app));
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
        let place = Some(self.settings.server.trim()).filter(|s| !s.is_empty()).and_then(|s| Place::of_server(s.as_ref()));
        if place.is_none() && !self.settings.server.trim().is_empty() {
            let text = self.t("There is no server in this folder (no server\\server.toml): the quests are kept beside the editor", "В этой папке нет сервера (нет server\\server.toml): квесты хранятся рядом с редактором").to_string();
            self.said = Some((false, text));
        }
        self.folder = Folder::read(place.unwrap_or_else(|| Place::beside(&self.home)));
        self.book = self.folder.kept.clone();
        self.selected = self.selected.take().filter(|s| self.book.quests.contains_key(s)).or_else(|| self.book.quests.keys().next().cloned());
        self.checked = None;
        self.clashes.clear();
        self.taken.clear();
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
        let Some(dir) = self.data() else { return };
        let (mods, named) = (self.folder.place.mods.clone(), self.folder.place.plugins.clone());
        let (tx, rx) = channel();
        self.reading = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(data::read(&data::plugins(&dir, Some(&mods), named.as_deref())));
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
        self.problems = check(&self.book, &self.folder, self.lang(), self.game.as_ref());
        self.checked = Some((self.book.clone(), self.game.is_some()));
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

    pub fn save(&mut self) {
        self.name_ids();
        self.look();
        if self.errors() > 0 {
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
        let order = self.game.as_ref().map(|g| g.order.clone()).unwrap_or_default();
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
                    (false, _) => self.t("Saved beside the editor", "Сохранено рядом с редактором"),
                    (true, true) => self.t("Saved. The dialogue changed: the server needs a restart", "Сохранено. Диалоги изменились: серверу нужен restart"),
                    (true, false) if files > 0 => self.t("Saved. The dialogue is the same: `lua reload quests` on the server is enough", "Сохранено. Диалоги те же: на сервере достаточно `lua reload quests`"),
                    _ => self.t("Nothing to save", "Сохранять нечего"),
                };
                (true, what.to_string())
            }
        });
    }

    pub fn add_quest(&mut self, like: Option<&str>) {
        let old = like.and_then(|id| self.book.quests.get(id)).cloned();
        let id = self.book.free_id(old.as_ref().map_or("quest", |q| q.id.as_str()));
        let mut q = match &old {
            // A copy is a draft with topics of its own.
            Some(q) => Quest { id: id.clone(), off: true, offer: String::new(), to: String::new(), done: String::new(), ..q.clone() },
            None => Quest::new(&id, ""),
        };
        if let Some(o) = &old {
            if o.kind == Kind::Talk && !o.done.is_empty() {
                q.set_back(true);
            }
            for w in [&mut q.name.en, &mut q.name.ru] {
                if !w.is_empty() {
                    w.push_str(" (2)");
                }
            }
        } else {
            q.name = Words::default();
        }
        q.settle();
        q.form = 0;
        q.form = self.book.free_form(&format!("quest:{id}"));
        let folder = like.and_then(|l| self.book.folders.get(l)).cloned();
        if let Some(f) = folder {
            self.book.folders.insert(id.clone(), f);
        }
        self.book.quests.insert(id.clone(), q);
        self.selected = Some(id);
    }

    /// Give a quest that is in no file yet the id `to`, or one like it.
    pub fn rename(&mut self, id: &str, to: &str) {
        let to = id_of(to);
        if to.is_empty() || to == id || self.folder.kept.quests.contains_key(id) {
            return;
        }
        let Some(mut q) = self.book.quests.remove(id) else { return };
        let to = self.book.free_id(&to);
        let back = q.kind == Kind::Talk && !q.done.is_empty();
        q.id = to.clone();
        (q.offer, q.to, q.done) = Default::default();
        if back {
            q.set_back(true);
        }
        q.settle();
        q.form = self.book.free_form(&format!("quest:{to}"));
        for other in self.book.quests.values_mut().filter(|o| o.after == id) {
            other.after = to.clone();
        }
        if let Some(f) = self.book.folders.remove(id) {
            self.book.folders.insert(to.clone(), f);
        }
        self.book.quests.insert(to.clone(), q);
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
        for id in ids {
            b.put(&mut self.book, id);
        }
        // Their numbers may have moved for the others'.
        self.taken.extend(ids.iter().filter_map(|i| Some((i.clone(), self.book.quests.get(i)?.clone()))));
        self.selected = ids.first().cloned();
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
                ("quest", id) => self.selected = Some(id.to_string()),
                ("open", "settings") => self.window = Some(Window::settings(self)),
                ("open", "export") => self.window = Some(Window::send(self)),
                ("open", "import") => self.window = Some(Window::choose_file()),
                ("open", "pick") => self.window = Some(Window::Pick(Picker::item())),
                ("add", _) => self.add_quest(None),
                ("save", _) => self.save(),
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
            let changed = self.changed();
            let save_it = changed || self.stale;
            let save = egui::Button::new(RichText::new(self.t("Save", "Сохранить")).strong());
            if ui.add_enabled(save_it, save).on_hover_text("Ctrl+S").clicked() || (save_it && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S))) {
                self.save();
            }
            if ui.add_enabled(changed, egui::Button::new(self.t("Undo all", "Отменить всё"))).on_hover_text(self.t("Read the files again and forget what was changed here", "Перечитать файлы и забыть всё, что изменено здесь")).clicked() {
                self.window = Some(Window::Forget);
            }
            if ui.add_enabled(!changed, egui::Button::new(self.t("Read again", "Перечитать"))).on_hover_text(self.t("See what other authors have saved", "Увидеть, что сохранили другие авторы")).clicked() {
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
        let read: Vec<String> = self.folder.problems.iter().chain(self.game.iter().flat_map(|g| &g.problems)).cloned().collect();
        let words = self.words();
        let mut go = None;
        egui::ScrollArea::vertical().id_salt("problems").max_height(120.0).auto_shrink([false, true]).show(ui, |ui| {
            if self.stale {
                ui.label(RichText::new(self.t("OnlineQuests.esp is not the one these quests make: press Save to write it", "OnlineQuests.esp не соответствует этим квестам: нажми «Сохранить», чтобы записать его")).color(AMBER));
            }
            for p in read {
                ui.label(RichText::new(p).color(RED));
            }
            // The chosen quest's first, errors before warnings.
            let mut list: Vec<&Problem> = self.problems.iter().collect();
            list.sort_by_key(|p| (p.quest != self.selected, !p.error));
            for p in list {
                if !p.error && p.quest.is_some() && p.quest != self.selected {
                    continue;
                }
                let who = p.quest.as_ref().map(|q| format!("{q}: ")).unwrap_or_default();
                let text = RichText::new(format!("{who}{}", p.text.of(words))).color(if p.error { RED } else { AMBER });
                if ui.add(egui::Label::new(text).sense(egui::Sense::click())).clicked() {
                    go = p.quest.clone();
                }
            }
            if self.problems.is_empty() && self.said.is_none() && !self.stale {
                ui.label(RichText::new(self.t("Nothing is wrong", "Ошибок нет")).weak());
            }
        });
        if go.is_some() {
            self.selected = go;
        }
        ui.add_space(4.0);
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button(self.t("+ New", "+ Новый")).clicked() {
                self.add_quest(None);
            }
            let picked = self.selected.clone();
            if ui.add_enabled(picked.is_some(), egui::Button::new(self.t("Copy", "Копия"))).clicked() {
                self.add_quest(picked.as_deref());
            }
            if ui.add_enabled(picked.is_some(), egui::Button::new(self.t("Delete", "Удалить"))).clicked() {
                self.window = picked.map(Window::Delete);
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
                if ui.selectable_label(self.selected.as_ref() == Some(&q.id), text).on_hover_text(about).clicked() {
                    pick = Some(q.id.clone());
                }
            }
        });
        if pick.is_some() {
            self.selected = pick;
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(g) = self.reading.as_ref().and_then(|r| r.try_recv().ok()) {
            self.game = Some(g);
            self.reading = None;
        }
        self.test_aid(ctx);
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.take_in(&path);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.leave && self.changed() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.closing = true;
        }
        self.look();
        if self.reading.is_some() || !self.aid.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::Panel::top("top").show(ui, |ui| self.top(ui));
        egui::Panel::bottom("bottom").show(ui, |ui| self.bottom(ui));
        egui::Panel::left("list").default_size(270.0).show(ui, |ui| self.list(ui));
        egui::CentralPanel::default().show(ui, |ui| self.form(ui));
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
                    // The dialogue in the other language: the plugin is written again.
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
    fn a_time_in_words() {
        assert_eq!(stamp(0), "1970-01-01 00:00");
        assert_eq!(stamp(1_709_210_096), "2024-02-29 12:34");
        assert_eq!(stamp(1_798_051_935), "2026-12-23 18:52");
    }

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
}
