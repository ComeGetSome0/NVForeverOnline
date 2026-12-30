//! The windows over the form: settings, the search in the game's data, quests sent and
//! taken in, and the questions before work is lost.

use crate::canvas::Play;
use crate::app::{App, Settings, AMBER, GREEN, RED};
use eframe::egui::{self, RichText};
use nvf_quests::data::Entry;
use nvf_quests::folder::{Place, Thing};
use nvf_quests::items::own;
use nvf_quests::model::{Book, Bundle, Incoming, Lang};
use nvf_quests::{merge, wire};
use std::path::{Path, PathBuf};

/// What a pick from the game's data is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum For {
    Giver,
    Receiver,
    Item,
    Reward,
    Perk,
    KillName,
    KillId,
    /// An enemy of a dungeon: of which difficulty, and of which of its groups.
    Foe(usize, usize),
    /// A diagram's: its picked node's NPC, who appears, and the things of an answer.
    Talk,
    Spawn,
    Has(usize),
    Take(usize),
    Give(usize),
    /// A thing the server keeps at a point for the picked node's players to use.
    Use,
    /// An own NPC's (`npc`): whom a new one looks like, or this one, and what it has.
    NewNpc,
    Like,
    Wear,
    Arm,
    Carry,
    /// An own item's (`item`): what a new one looks like, or this one.
    NewItem,
    Looks,
    /// A rule's of the server (`rules`).
    LootItem,
    LootList,
    LootBox,
    Merchant,
    EventBox,
    /// Which container of the game a new one put into the world is, or the picked one.
    NewChest,
    ChestLike,
}

pub struct Picker {
    to: For,
    text: String,
    /// What was found for the text `found_for`.
    found: Vec<Entry>,
    found_for: Option<String>,
}

impl Picker {
    pub fn new(to: For) -> Picker {
        Picker { to, text: String::new(), found: Vec::new(), found_for: None }
    }
    pub fn item() -> Picker {
        Picker::new(For::Item)
    }
}

pub enum Window {
    Settings(Settings),
    Pick(Picker),
    /// Quests to send: each and whether it goes; the file.
    Send(Vec<(String, bool)>, String),
    /// The path of a file to take quests from.
    ChooseFile(String),
    TakeIn(Bundle, Vec<(String, Incoming, bool)>),
    Delete(String),
    DeleteNpc(String),
    DeleteItem(String),
    DeleteRule(nvf_quests::rows::Id),
    /// Read the files again and lose what was changed.
    Forget,
    /// What goes to the server; whether it restarts for NPCs and items of the authors' own.
    Publish(bool),
    /// A diagram talked through: its quest, and where it is.
    Play(String, Play),
}

impl Window {
    pub fn settings(app: &App) -> Window {
        Window::Settings(app.settings.clone())
    }

    pub fn send(app: &App) -> Window {
        let name = match nvf_quests::model::id_of(app.settings.author.as_str()).as_str() {
            "" => "quests.toml".to_string(),
            a => format!("quests-{a}.toml"),
        };
        Window::Send(app.book.quests.keys().map(|k| (k.clone(), app.selected.as_ref() == Some(k))).collect(), app.home.join(name).display().to_string())
    }

    pub fn play(quest: String) -> Window {
        Window::Play(quest, Play::default())
    }

    pub fn choose_file() -> Window {
        Window::ChooseFile(String::new())
    }

    pub fn take_in(b: Bundle, book: &Book) -> Window {
        let rows = b.quests.iter().map(|q| (q.id.clone(), b.look(book, q))).map(|(id, i)| (id, i, i == Incoming::New)).collect();
        Window::TakeIn(b, rows)
    }
}

#[derive(Clone, Copy)]
enum Ask {
    Folder,
    File,
    Save,
}

/// The system's own window for a path; none where there is none.
#[cfg(windows)]
fn ask(what: Ask, title: &str, now: &str) -> Option<PathBuf> {
    let d = rfd::FileDialog::new().set_title(title);
    let toml = |d: rfd::FileDialog| d.add_filter("TOML", &["toml"]);
    match what {
        Ask::Folder => d.pick_folder(),
        Ask::File => toml(d).pick_file(),
        Ask::Save => toml(d).set_file_name(Path::new(now).file_name().and_then(|n| n.to_str()).unwrap_or("quests.toml")).save_file(),
    }
}
#[cfg(not(windows))]
fn ask(_: Ask, _: &str, _: &str) -> Option<PathBuf> {
    None
}

/// A path to type or to choose.
fn path(ui: &mut egui::Ui, text: &mut String, what: Ask, title: &str, hint: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(440.0));
        if cfg!(windows) && ui.button("…").on_hover_text(title).clicked() {
            if let Some(p) = ask(what, title, text) {
                *text = p.display().to_string();
            }
        }
    });
}

impl App {
    pub fn windows(&mut self, ctx: &egui::Context) {
        if self.closing {
            self.ask_close(ctx);
            return;
        }
        if !self.clashes.is_empty() {
            self.ask_clash(ctx);
            return;
        }
        if let Some(sends) = self.job.as_ref().map(|j| j.sends) {
            self.wait_window(ctx, sends);
            return;
        }
        let Some(mut w) = self.window.take() else { return };
        let r = egui::Modal::new(egui::Id::unique("window")).show(ctx, |ui| {
            ui.set_width(520.0);
            match &mut w {
                Window::Settings(s) => self.settings_window(ui, s),
                Window::Pick(p) => self.pick_window(ui, p),
                Window::Send(rows, to) => self.send_window(ui, rows, to),
                Window::ChooseFile(from) => self.file_window(ui, from),
                Window::TakeIn(b, rows) => self.take_window(ui, b, rows),
                Window::Delete(id) => self.delete_window(ui, id),
                Window::DeleteNpc(key) => self.delete_npc_window(ui, key),
                Window::DeleteItem(id) => self.delete_item_window(ui, id),
                Window::DeleteRule(id) => self.delete_rule_window(ui, id),
                Window::Forget => self.forget_window(ui),
                Window::Publish(restart) => self.publish_window(ui, restart),
                Window::Play(quest, p) => self.play_window(ui, quest, p),
            }
        });
        // The first settings stay until there is a name: a click beside them is no answer.
        let unnamed = self.settings.author.is_empty() && matches!(w, Window::Settings(_));
        // What the window did may have opened another.
        if r.inner && (unnamed || !r.should_close()) && self.window.is_none() {
            self.window = Some(w);
        }
    }

    /// Each window's own: whether it stays open.
    fn settings_window(&mut self, ui: &mut egui::Ui, s: &mut Settings) -> bool {
        let mut open = true;
        ui.heading(self.t("Settings", "Настройки"));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(self.t("Window in", "Язык окна"));
            for (code, name) in [("ru", "Русский"), ("en", "English")] {
                if ui.selectable_label(s.words == code, name).clicked() {
                    s.words = code.into();
                    self.settings.words = code.into();
                }
            }
        });
        ui.add_space(6.0);
        ui.label(self.t("Your name: each quest says who changed it last", "Твоё имя: у каждого квеста видно, кто менял его последним"));
        ui.add(egui::TextEdit::singleline(&mut s.author).char_limit(40).desired_width(220.0));
        ui.add_space(6.0);
        ui.label(self.t("The server's folder (nvf-server.exe is in it). Leave it empty if you only write quests and send them", "Папка сервера (в ней лежит nvf-server.exe). Оставь пустой, если только пишешь квесты и отправляешь их"));
        let title = self.t("The server's folder", "Папка сервера").to_string();
        path(ui, &mut s.server, Ask::Folder, &title, "");
        let place = Place::of_server(Path::new(s.server.trim()));
        if !s.server.trim().is_empty() {
            match &place {
                Some(p) => ui.label(RichText::new(p.package.display().to_string()).small().color(GREEN)),
                None => ui.label(RichText::new(self.t("no server\\server.toml here", "здесь нет server\\server.toml")).small().color(RED)),
            };
        }
        ui.add_space(6.0);
        ui.label(self.t("Or a server on the network: its address, as players join it, and your own key (its owner gives you one)", "Или сервер в сети: его адрес, как для входа в игру, и твой личный ключ (его даёт владелец сервера)"));
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut s.address).hint_text(self.t("address", "адрес")).desired_width(180.0));
            ui.add(egui::TextEdit::singleline(&mut s.key).password(true).hint_text(self.t("key", "ключ")).desired_width(250.0));
        });
        let address = s.address.trim();
        if let Err(e) = wire::address(address) {
            if !address.is_empty() {
                ui.label(RichText::new(e).small().color(RED));
            }
        } else if s.key.trim().is_empty() {
            ui.label(RichText::new(self.t("without a key nothing is taken or published", "без ключа нельзя ни взять квесты, ни опубликовать")).small().color(AMBER));
        } else if !s.server.trim().is_empty() {
            ui.label(RichText::new(self.t("the quests of this server are edited, not those of the folder above", "редактируются квесты этого сервера, а не папки выше")).small().color(AMBER));
        }
        ui.add_space(6.0);
        ui.label(self.t("The game's Data folder, to pick NPCs and items from (it is only read)", "Папка Data игры, чтобы выбирать NPC и предметы (только чтение)"));
        let hint = place.as_ref().and_then(|p| p.data.as_ref()).map(|d| d.display().to_string()).unwrap_or_default();
        let title = self.t("The game's Data folder", "Папка Data игры").to_string();
        path(ui, &mut s.data, Ask::Folder, &title, &hint);
        ui.add_space(6.0);
        if self.folder.place.server && self.folder.package.there {
            ui.separator();
            let mut on = self.folder.package.on;
            if ui.checkbox(&mut on, self.t("The server runs the quests package", "Пакет квестов включён на сервере")).changed() {
                self.set_package("enabled", if on { "true" } else { "false" });
            }
            ui.horizontal(|ui| {
                ui.label(self.t("Players see the texts in", "Игроки видят тексты на"));
                for l in [Lang::Ru, Lang::En] {
                    if ui.add_enabled(!self.changed(), egui::Button::selectable(self.lang() == l, l.code())).on_disabled_hover_text(self.t("Save first", "Сначала сохрани")).clicked() && self.lang() != l {
                        self.set_package("lang", &format!("\"{}\"", l.code()));
                    }
                }
            });
        } else if !self.remote() {
            ui.horizontal(|ui| {
                ui.label(self.t("The plugin beside the editor is in", "Язык ESP рядом с редактором"));
                for l in [Lang::Ru, Lang::En] {
                    if ui.selectable_label(s.lang == l.code(), l.code()).clicked() {
                        s.lang = l.code().into();
                    }
                }
            });
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let named = !s.author.trim().is_empty();
            let moves = s.server != self.settings.server || s.data != self.settings.data || s.address.trim() != self.settings.address || s.key.trim() != self.settings.key;
            let lost = moves && self.changed();
            if ui.add_enabled(named && !lost, egui::Button::new(self.t("Done", "Готово"))).clicked() {
                self.settings = Settings { author: s.author.trim().into(), address: s.address.trim().into(), key: s.key.trim().into(), ..s.clone() };
                self.keep_settings();
                if moves {
                    self.said = None;
                    self.open();
                    if self.remote() && !self.settings.key.is_empty() && self.job.is_none() {
                        self.take(false);
                    }
                }
                open = false;
            }
            if !named {
                ui.label(RichText::new(self.t("Write your name", "Напиши имя")).color(AMBER));
            } else if lost {
                ui.label(RichText::new(self.t("Save the quests first: another folder has others", "Сначала сохрани квесты: в другой папке другие")).color(AMBER));
            }
        });
        open
    }

    fn pick_window(&mut self, ui: &mut egui::Ui, p: &mut Picker) -> bool {
        ui.heading(match p.to {
            For::Giver | For::Receiver | For::Talk => self.t("An NPC", "NPC"),
            For::LootList => self.t("A list the game rolls items from", "Список, из которого игра выбирает предметы"),
            For::LootBox | For::EventBox | For::NewChest | For::ChestLike => self.t("A kind of container", "Вид контейнера"),
            For::Merchant => self.t("A merchant", "Торговец"),
            For::Use => self.t("What to put there", "Что поставить"),
            For::LootItem | For::Item | For::Reward | For::Has(_) | For::Take(_) | For::Give(_) | For::Carry => self.t("An item", "Предмет"),
            For::Perk => self.t("A perk", "Перк"),
            For::KillName | For::KillId => self.t("Whom to kill", "Кого убить"),
            For::Spawn | For::Foe(..) => self.t("Who appears", "Кто появится"),
            For::NewNpc | For::Like => self.t("Whom it looks like", "На кого похож"),
            For::Wear => self.t("Clothes and armour", "Одежда и броня"),
            For::Arm => self.t("A weapon", "Оружие"),
            For::NewItem | For::Looks => self.t("What it looks like", "Как выглядит предмет"),
        });
        let hint = self.t("name or Editor ID", "имя или Editor ID");
        let field = ui.add(egui::TextEdit::singleline(&mut p.text).hint_text(hint).desired_width(f32::INFINITY));
        if p.found_for.is_none() {
            field.request_focus();
        }
        if p.found_for.as_ref() != Some(&p.text) {
            p.found = self.game.as_ref().map(|g| g.search(p.to.whats(), &p.text).into_iter().cloned().collect()).unwrap_or_default();
            if let Some(sig) = p.to.sig() {
                p.found.retain(|e| e.sig == *sig);
            }
            // One with no name may not be offered to the player.
            if p.to == For::Use {
                p.found.retain(|e| !e.name.trim().is_empty());
            }
            // The look is that of a thing of the data, which has one.
            if matches!(p.to, For::NewItem | For::Looks) {
                p.found.retain(|e| own(&e.edid).is_none() && self.game.as_ref().and_then(|g| g.look(&e.plugin, e.form)).is_some_and(|l| !l.0.is_empty()));
            }
            // By name each name once: it takes all who have it.
            if p.to == For::KillName {
                let mut seen = std::collections::HashSet::new();
                p.found.retain(|e| !e.name.is_empty() && seen.insert(e.name.to_lowercase()));
            }
            p.found_for = Some(p.text.clone());
        }
        ui.label(RichText::new(format!("{}: {}", self.t("found", "найдено"), p.found.len())).weak());
        let mut picked = None;
        let height = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(420.0).show_rows(ui, height, p.found.len(), |ui, range| {
            for i in range {
                let e = &p.found[i];
                let away = !e.placed && matches!(p.to, For::Giver | For::Receiver | For::Talk);
                let mut text = RichText::new(format!("{}   {}   {}", if e.name.is_empty() { "-" } else { &e.name }, e.edid, e.plugin));
                if away {
                    text = text.weak();
                }
                let r = ui.add(egui::Button::selectable(false, text).truncate());
                let r = if away { r.on_hover_text(self.t("Not placed in the world by hand", "Не стоит в мире")) } else { r };
                if r.clicked() {
                    picked = Some(i);
                }
            }
        });
        let (mut cancel, mut made) = (false, false);
        ui.horizontal(|ui| {
            cancel = ui.button(self.t("Cancel", "Отмена")).clicked();
            if matches!(p.to, For::Item | For::Reward | For::Has(_) | For::Take(_) | For::Give(_) | For::Carry | For::LootItem) {
                let about = self.t("Makes an item of your own, called as typed above, and puts it here", "Создаст свой предмет с названием из строки поиска и сразу подставит его сюда");
                made = ui.button(self.t("+ An item of your own", "+ Свой предмет")).on_hover_text(about).clicked();
            }
        });
        if made {
            self.new_item_for(p.to, &p.text);
            // Its look is asked for next.
            self.window = Some(Window::Pick(Picker::new(For::Looks)));
        }
        if cancel || made {
            return false;
        }
        match picked {
            Some(i) => {
                self.picked(p.to, &p.found[i]);
                false
            }
            None => true,
        }
    }

    pub fn quest_name(&self, id: &str, b: Option<&Bundle>) -> String {
        let q = b.map_or_else(|| self.book.quests.get(id), |b| b.quests.iter().find(|q| q.id == id));
        q.map_or_else(|| id.to_string(), |q| format!("{} ({id}{}{})", q.name.shown(self.text_lang), if q.author.is_empty() { "" } else { ", " }, q.author))
    }

    fn send_window(&mut self, ui: &mut egui::Ui, rows: &mut [(String, bool)], to: &mut String) -> bool {
        let mut open = true;
        ui.heading(self.t("Export quests", "Экспорт квестов"));
        ui.label(self.t("One file with the quests, their NPCs and items of your own. The other author opens it with Import.", "Один файл с квестами, их NPC и своими предметами. Другой автор откроет его через Импорт."));
        ui.horizontal(|ui| {
            for (all, text) in [(true, self.t("All", "Все")), (false, self.t("None", "Ни одного"))] {
                if ui.button(text).clicked() {
                    rows.iter_mut().for_each(|r| r.1 = all);
                }
            }
        });
        egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(320.0).show(ui, |ui| {
            for (id, on) in rows.iter_mut() {
                let text = self.quest_name(id, None);
                ui.checkbox(on, text);
            }
        });
        ui.add_space(6.0);
        let title = self.t("Save as", "Сохранить как").to_string();
        path(ui, to, Ask::Save, &title, "");
        ui.horizontal(|ui| {
            let ids: Vec<&str> = rows.iter().filter(|r| r.1).map(|r| r.0.as_str()).collect();
            if ui.add_enabled(!ids.is_empty() && !to.trim().is_empty(), egui::Button::new(self.t("Export", "Экспорт"))).clicked() {
                let b = Bundle::of(&self.book, ids.iter().copied());
                let r = toml::to_string(&b).map_err(|e| e.to_string()).and_then(|t| std::fs::write(to.trim(), t).map_err(|e| e.to_string()));
                self.said = Some(match r {
                    Ok(()) => (true, format!("{} {}: {}", self.t("Exported", "Экспортировано"), b.quests.len(), to.trim())),
                    Err(e) => (false, format!("{}: {e}", to.trim())),
                });
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    fn file_window(&mut self, ui: &mut egui::Ui, from: &mut String) -> bool {
        let mut open = true;
        ui.heading(self.t("Import quests", "Импорт квестов"));
        ui.label(self.t("The file another author exported. It can be dropped on the window too.", "Файл, который экспортировал другой автор. Его можно и просто перетащить на окно."));
        let title = self.t("A file of quests", "Файл с квестами").to_string();
        path(ui, from, Ask::File, &title, "");
        ui.horizontal(|ui| {
            if ui.add_enabled(!from.trim().is_empty(), egui::Button::new(self.t("Open", "Открыть"))).clicked() {
                self.take_in(Path::new(from.trim()));
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    fn take_window(&mut self, ui: &mut egui::Ui, b: &Bundle, rows: &mut [(String, Incoming, bool)]) -> bool {
        let mut open = true;
        ui.heading(self.t("Import quests", "Импорт квестов"));
        ui.label(self.t("What is ticked is taken in. Nothing is written until you save.", "Возьмём отмеченное. В файлы ничего не попадёт, пока не сохранишь."));
        egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(360.0).show(ui, |ui| {
            for (id, how, on) in rows.iter_mut() {
                let name = self.quest_name(id, Some(b));
                let (note, colour) = match how {
                    Incoming::New => (self.t("new", "новый").to_string(), GREEN),
                    Incoming::Same => (self.t("the same is here", "такой уже есть").to_string(), egui::Color32::GRAY),
                    Incoming::Differs => {
                        let mine = self.book.quests.get(id.as_str()).map(|q| format!("{} {}", q.author, q.edited)).unwrap_or_default();
                        (format!("{} {mine}", self.t("replaces yours:", "заменит здешний:")).trim_end_matches([' ', ':']).to_string(), AMBER)
                    }
                    Incoming::Retired => (self.t("was deleted here", "здесь был удалён").to_string(), AMBER),
                };
                ui.horizontal(|ui| {
                    ui.add_enabled(*how != Incoming::Same, egui::Checkbox::new(on, name));
                    ui.label(RichText::new(note).color(colour));
                });
            }
        });
        ui.horizontal(|ui| {
            let ids: Vec<String> = rows.iter().filter(|r| r.2).map(|r| r.0.clone()).collect();
            if ui.add_enabled(!ids.is_empty(), egui::Button::new(self.t("Import", "Импорт"))).clicked() {
                self.put_in(b, &ids);
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    fn delete_window(&mut self, ui: &mut egui::Ui, id: &str) -> bool {
        let mut open = true;
        ui.heading(self.t("Delete the quest?", "Удалить квест?"));
        ui.label(self.quest_name(id, None));
        if self.folder.kept.quests.contains_key(id) {
            ui.label(self.t("Players who have it will lose it once you save. To stop it for a while, turn it off instead.", "После сохранения он пропадёт и у игроков, которые его взяли. Чтобы убрать на время, лучше выключи его."));
        }
        ui.horizontal(|ui| {
            if ui.button(RichText::new(self.t("Delete", "Удалить")).color(RED)).clicked() {
                self.delete(id);
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    fn delete_npc_window(&mut self, ui: &mut egui::Ui, key: &str) -> bool {
        let mut open = true;
        ui.heading(self.t("Delete the NPC?", "Удалить NPC?"));
        ui.label(self.person(key));
        let of = self.with(key);
        if !of.is_empty() {
            ui.label(RichText::new(self.t("It is in quests: choose another NPC there, or delete them first", "Он есть в квестах: выбери там другого NPC или сначала удали их")).color(AMBER));
            for (id, name) in &of {
                ui.label(format!("{name} ({id})"));
            }
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(of.is_empty(), egui::Button::new(RichText::new(self.t("Delete", "Удалить")).color(RED))).clicked() {
                self.book.npcs.remove(key);
                (self.npc, self.item) = (None, None);
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    fn delete_item_window(&mut self, ui: &mut egui::Ui, id: &str) -> bool {
        let mut open = true;
        ui.heading(self.t("Delete the item?", "Удалить предмет?"));
        ui.label(self.item_called(id, &self.folder.kept));
        let of = self.item_users(id);
        if !of.is_empty() {
            ui.label(RichText::new(self.t("It is used: take it out of these first", "Он используется: сначала убери его отсюда")).color(AMBER));
            for (_, name) in &of {
                ui.label(name);
            }
        } else if self.folder.kept.items.contains_key(id) {
            ui.label(self.t("After the server's restart the game has no such item, for those who carry it either.", "После restart сервера такого предмета в игре нет, и у тех, кто его носит, тоже."));
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(of.is_empty(), egui::Button::new(RichText::new(self.t("Delete", "Удалить")).color(RED))).clicked() {
                self.book.items.remove(id);
                self.item = None;
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    fn forget_window(&mut self, ui: &mut egui::Ui) -> bool {
        let mut open = true;
        ui.heading(self.t("Forget everything not saved?", "Забыть всё несохранённое?"));
        ui.horizontal(|ui| {
            if ui.button(RichText::new(self.t("Forget", "Забыть")).color(RED)).clicked() {
                self.said = None;
                self.open();
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    fn publish_window(&mut self, ui: &mut egui::Ui, restart: &mut bool) -> bool {
        let mut open = true;
        let there = self.there.book();
        let things = merge::differ(&there, &self.book);
        ui.heading(self.t("Publish to the server", "Опубликовать на сервер"));
        ui.label(RichText::new(format!("{}, {}: {}", self.settings.address, self.t("you there", "ты там"), self.there.author)).weak());
        ui.add_space(4.0);
        egui::ScrollArea::vertical().auto_shrink([false, true]).max_height(320.0).show(ui, |ui| {
            for t in &things {
                let (name, here, was, off) = match t {
                    Thing::Quest(id) => {
                        let q = self.book.quests.get(id).or_else(|| there.quests.get(id));
                        let name = q.map(|q| q.name.shown(self.text_lang)).filter(|n| !n.is_empty()).map_or_else(|| id.clone(), |n| format!("{n} ({id})"));
                        (name, self.book.quests.contains_key(id), there.quests.contains_key(id), self.book.quests.get(id).is_some_and(|q| q.off))
                    }
                    Thing::Npc(k) => (format!("NPC {k}"), self.book.npcs.contains_key(k), there.npcs.contains_key(k), false),
                    Thing::Point(id) => (self.point_called(id, &there), self.book.points.contains_key(id), there.points.contains_key(id), false),
                    Thing::Site(id) => {
                        let name = self.book.sites.get(id).or_else(|| there.sites.get(id)).map_or(id, |s| &s.name);
                        (format!("{} {name}", self.t("place", "место")), self.book.sites.contains_key(id), there.sites.contains_key(id), false)
                    }
                    Thing::Chest(id) => {
                        let name = self.book.chests.get(id).or_else(|| there.chests.get(id)).map_or(id, |c| &c.name);
                        (format!("{} {name}", self.t("container", "контейнер")), self.book.chests.contains_key(id), there.chests.contains_key(id), false)
                    }
                    Thing::Item(id) => (self.item_called(id, &there), self.book.items.contains_key(id), there.items.contains_key(id), false),
                    Thing::Row(id) => (self.rule_called(id), self.book.rows.contains_key(id), there.rows.contains_key(id), false),
                    Thing::Retired => continue,
                };
                let (note, colour) = match (here, was) {
                    (true, false) => (self.t("new", "новый"), GREEN),
                    (true, true) => (self.t("changed", "изменён"), AMBER),
                    _ => (self.t("deleted", "удалён"), RED),
                };
                ui.horizontal(|ui| {
                    ui.label(name);
                    ui.label(RichText::new(note).color(colour));
                    if off {
                        ui.label(RichText::new(self.t("a draft: players do not see it", "черновик: игроки его не увидят")).weak());
                    }
                });
            }
        });
        if things.is_empty() {
            ui.label(self.t("Your quests are on the server, but new or changed NPCs and items of your own wait for a restart.", "Твои квесты уже на сервере, но новые и изменённые свои NPC и предметы ждут restart."));
        }
        ui.add_space(6.0);
        if self.there.restart {
            ui.checkbox(restart, self.t("Restart the server if NPCs or items of your own changed (the players are warned first)", "Сделать restart сервера, если изменились свои NPC или предметы (игроков предупредят заранее)"));
        } else if self.there.waits {
            ui.label(RichText::new(self.t("NPCs or items of your own wait on the server already: they appear after its next restart. Quests and lines change at once", "На сервере уже ждут свои NPC или предметы: они появятся после его следующего restart. Квесты и реплики поменяются сразу")).weak());
        } else {
            ui.label(RichText::new(self.t("Quests, their lines and the server's rules change at once. New or changed NPCs and items of your own wait for the server's next restart", "Квесты, реплики и правила сервера поменяются сразу. Новые и изменённые свои NPC и предметы ждут следующего restart сервера")).weak());
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!things.is_empty() || *restart, egui::Button::new(RichText::new("Publish").strong())).clicked() {
                self.send(*restart);
                open = false;
            }
            if ui.button(self.t("Cancel", "Отмена")).clicked() {
                open = false;
            }
        });
        open
    }

    /// While the server is asked: nothing is changed meanwhile.
    fn wait_window(&mut self, ctx: &egui::Context, sends: bool) {
        egui::Modal::new(egui::Id::unique("wait")).show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(if sends { self.t("Sending to the server", "Отправляю на сервер") } else { self.t("Asking the server", "Спрашиваю сервер") });
                if !sends && ui.button(self.t("Cancel", "Отмена")).clicked() {
                    self.job = None;
                }
            });
        });
    }

    fn ask_close(&mut self, ctx: &egui::Context) {
        egui::Modal::new(egui::Id::unique("close")).show(ctx, |ui| {
            ui.heading(self.t("Some quests are not saved", "Есть несохранённые квесты"));
            ui.horizontal(|ui| {
                if ui.button(self.t("Save and close", "Сохранить и закрыть")).clicked() {
                    self.closing = false;
                    self.save();
                    if !self.changed() {
                        self.quit(ctx);
                    }
                }
                if ui.button(RichText::new(self.t("Close without saving", "Закрыть без сохранения")).color(RED)).clicked() {
                    self.quit(ctx);
                }
                if ui.button(self.t("Cancel", "Отмена")).clicked() {
                    self.closing = false;
                }
            });
        });
    }

    fn ask_clash(&mut self, ctx: &egui::Context) {
        egui::Modal::new(egui::Id::unique("clash")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading(self.t("Another author changed the same", "Другой автор изменил то же самое"));
            ui.label(self.t("Nothing is saved yet. Choose whose stays, for each.", "Пока ничего не сохранено. Выбери для каждого, чей вариант оставить."));
            let mut settled = None;
            for (i, c) in self.clashes.iter().enumerate() {
                ui.horizontal(|ui| {
                    let what = match &c.thing {
                        Thing::Quest(id) => self.quest_name(id, None),
                        Thing::Npc(key) => format!("NPC {key}"),
                        Thing::Point(id) => self.point_called(id, &self.folder.kept),
                        Thing::Site(id) => format!("{} {}", self.t("place", "место"), self.site_called(id)),
                        Thing::Chest(id) => format!("{} {}", self.t("container", "контейнер"), self.chest_called(id)),
                        Thing::Item(id) => self.item_called(id, &self.folder.kept),
                        Thing::Row(id) => self.rule_called(id),
                        Thing::Retired => "retired.toml".into(),
                    };
                    let who = match &c.theirs {
                        None => self.t("deleted there", "там удалён").to_string(),
                        Some(a) if a.is_empty() => String::new(),
                        Some(a) => format!("{} {a}", self.t("theirs is by", "там правил")),
                    };
                    ui.label(what);
                    ui.label(RichText::new(who).color(AMBER));
                    if ui.button(self.t("Keep mine", "Оставить мой")).clicked() {
                        settled = Some((i, true));
                    }
                    if ui.button(self.t("Take theirs", "Взять чужой")).clicked() {
                        settled = Some((i, false));
                    }
                });
            }
            if let Some((i, mine)) = settled {
                let c = self.clashes.remove(i);
                self.settle(&c.thing, mine);
                if self.clashes.is_empty() {
                    self.settled();
                }
            }
            if ui.button(self.t("Not now", "Не сейчас")).clicked() {
                self.settle_later();
            }
        });
    }
}
