//! The form of the chosen quest: what it is, who gives it, its goal, terms, pay and lines.

use crate::app::{App, AMBER};
use nvf_quests::data::What;
use nvf_quests::graph::{Answer, Node, Step, Use, USES_MAX};
use nvf_quests::model::{good_folder, Kind, Lang, Npc, Part, Quest, Record, Words, ID_MAX};
use nvf_quests::terms::{Terms, ANY_FACTION, GROUP_MAX};
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, RichText};

/// How a kill's goal is told.
const BY_NAME: usize = 0;
const BY_ID: usize = 1;
const BY_PART: usize = 2;

/// Where the fields begin, so that they stand under each other.
const LABEL: f32 = 150.0;
/// The same in the panel beside a diagram.
const NARROW: f32 = 96.0;

pub fn row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let wide = if ui.max_rect().width() < 520.0 { NARROW } else { LABEL };
    let show = |ui: &mut egui::Ui| {
        ui.allocate_ui_with_layout(egui::vec2(wide, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(wide);
            ui.add(egui::Label::new(label).truncate());
        });
        add(ui)
    };
    // In the narrow panel what does not fit goes on the next line.
    if wide < LABEL {
        ui.horizontal_wrapped(show).inner
    } else {
        ui.horizontal(show).inner
    }
}

/// A field's width: `width`, or what there is.
fn fits(ui: &egui::Ui, width: f32) -> f32 {
    if width.is_finite() { width.min((ui.available_width() - 8.0).max(80.0)) } else { width }
}

pub fn head(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).strong().size(15.0));
    ui.separator();
}

/// A line of text in `lang`; what the other language says stands in it, weak, while empty.
pub fn line(ui: &mut egui::Ui, w: &mut Words, lang: Lang, width: f32) {
    let hint = w.shown(lang).to_string();
    let width = fits(ui, width);
    ui.add(egui::TextEdit::singleline(w.of_mut(lang)).hint_text(hint).desired_width(width));
}

pub fn lines(ui: &mut egui::Ui, w: &mut Words, lang: Lang, rows: usize) {
    let hint = w.shown(lang).to_string();
    ui.add(egui::TextEdit::multiline(w.of_mut(lang)).hint_text(hint).desired_rows(rows).desired_width(f32::INFINITY));
}

/// A name of the game's data as a text: in the language it is written in.
pub fn game_words(name: &str) -> Words {
    if name.chars().any(|c| ('\u{400}'..='\u{4FF}').contains(&c)) {
        Words::new("", name)
    } else {
        Words::new(name, "")
    }
}

impl App {
    /// An NPC as it is told in the form.
    pub fn person(&self, key: &str) -> String {
        match self.book.npcs.get(key) {
            None if key.is_empty() => self.t("nobody", "не выбран").into(),
            None => format!("{key}?"),
            Some(n) if n.name.is_empty() => n.npc.clone(),
            Some(n) => format!("{} ({})", n.name.shown(self.text_lang), n.npc),
        }
    }

    /// The choice of an NPC: one that is here already, or another of the game's.
    pub fn who(&mut self, ui: &mut egui::Ui, label: &str, key: &mut String, to: For) {
        let people: Vec<(String, String)> = self.book.npcs.keys().map(|k| (k.clone(), self.person(k))).collect();
        let now = self.person(key);
        row(ui, label, |ui| {
            let width = fits(ui, 320.0);
            egui::ComboBox::from_id_salt(label).width(width).selected_text(now).show_ui(ui, |ui| {
                for (k, text) in people {
                    ui.selectable_value(key, k, text);
                }
            });
            let button = egui::Button::new(self.t("Find in the game…", "Найти в игре…"));
            if ui.add_enabled(self.game.is_some(), button).clicked() {
                self.window = Some(Window::Pick(Picker::new(to)));
            }
        });
    }

    pub fn form(&mut self, ui: &mut egui::Ui) {
        if let Some(id) = self.shown_item() {
            return self.item_form(ui, &id);
        }
        if let Some(key) = self.shown_npc() {
            return self.npc_form(ui, &key);
        }
        let Some(id) = self.selected.clone().filter(|i| self.book.quests.contains_key(i)) else {
            ui.centered_and_justified(|ui| ui.label(self.t("Choose a quest on the left, or make a new one", "Выбери квест слева или создай новый")));
            return;
        };
        if self.book.quests[&id].kind == Kind::Graph {
            return self.diagram(ui, &id);
        }
        let was = self.book.quests[&id].clone();
        let mut q = was.clone();
        let mut folder = self.book.folders.get(&id).cloned().unwrap_or_default();
        let mut rename = None;
        egui::ScrollArea::vertical().id_salt(("form", &id)).auto_shrink([false, false]).show(ui, |ui| {
            // A field keeps its place in the text by its id: each quest has its own.
            ui.push_id(&id, |ui| {
                rename = self.what(ui, &mut q, &mut folder);
                match &mut q.dungeon {
                    Some(d) => self.dungeon_form(ui, &id, d, q.terms.group),
                    None => self.goal(ui, &mut q),
                }
                self.terms(ui, &id, &mut q.terms);
                self.pay(ui, &mut q);
                self.talk(ui, &q.clone(), &mut q);
            });
            ui.add_space(20.0);
        });
        if q != was {
            if q.kind == Kind::Graph {
                // Made one here: its lines get numbers of their own.
                self.book.quests.insert(id.clone(), q);
                self.book.settle_forms();
                return;
            }
            if q.kind != was.kind {
                // A click by mistake loses no dungeon.
                if let Some(d) = q.dungeon.take() {
                    self.dungeon_was = Some((id.clone(), d));
                }
                if q.kind == Kind::Dungeon {
                    let back = self.dungeon_was.take_if(|(i, _)| *i == id).map(|(_, d)| d);
                    crate::dungeon::begin(&mut q, back);
                }
            }
            if q.kind == Kind::Talk && was.kind != Kind::Talk {
                q.set_back(false);
            }
            if matches!(q.kind, Kind::Fetch | Kind::Kill) && matches!(was.kind, Kind::Deliver | Kind::Talk) {
                q.receiver.clear();
            }
            q.settle();
            self.book.quests.insert(id.clone(), q);
        }
        self.changed_form(&id, folder, rename);
    }

    /// What the fields around a quest's own did: its folder, its new id, who is in no quest
    /// any more.
    pub fn changed_form(&mut self, id: &str, folder: String, rename: Option<String>) {
        if folder.is_empty() {
            self.book.folders.remove(id);
        } else if good_folder(&folder) {
            self.book.folders.insert(id.into(), folder);
        }
        // Who gives and takes no quest any more needs no file, but for one made here.
        let used: std::collections::BTreeSet<&str> = self.book.quests.values().flat_map(Quest::people).collect();
        self.book.npcs.retain(|k, n| n.own() || used.contains(k.as_str()) || self.folder.kept.npcs.contains_key(k));
        if let Some(to) = rename {
            self.rename(id, &to);
        }
    }

    /// Its id and folder. A new id, if one was typed.
    pub fn ident(&mut self, ui: &mut egui::Ui, q: &Quest, folder: &mut String) -> Option<String> {
        let mut rename = None;
        let kept = self.folder.kept.quests.contains_key(&q.id);
        row(ui, "id", |ui| {
            if kept {
                ui.label(RichText::new(&q.id).monospace()).on_hover_text(self.t("A saved quest keeps its id: players' progress is kept under it", "У сохранённого квеста id не меняется: под ним хранится прогресс игроков"));
            } else {
                let at = ui.scope_id().with("id");
                let mut text = ui.data(|d| d.get_temp::<String>(at)).unwrap_or_else(|| q.id.clone());
                let r = ui.add(egui::TextEdit::singleline(&mut text).char_limit(ID_MAX).desired_width(220.0).font(egui::TextStyle::Monospace));
                if r.lost_focus() {
                    ui.data_mut(|d| d.remove::<String>(at));
                    rename = Some(text);
                } else if r.has_focus() {
                    ui.data_mut(|d| d.insert_temp(at, text));
                }
                if ui.button(self.t("From the name", "Из названия")).clicked() {
                    rename = Some(q.name.shown(Lang::En).to_string());
                }
            }
            ui.label(self.t("folder", "папка"));
            let r = ui.add(egui::TextEdit::singleline(folder).char_limit(ID_MAX).desired_width(140.0));
            if r.changed() {
                folder.retain(|c| c.is_ascii_alphanumeric() || c == '_');
                *folder = folder.to_ascii_lowercase().trim_start_matches('_').to_string();
            }
        });
        rename
    }

    /// Its names, kind and people. A new id, if one was typed.
    fn what(&mut self, ui: &mut egui::Ui, q: &mut Quest, folder: &mut String) -> Option<String> {
        let lang = self.text_lang;
        ui.add_space(4.0);
        row(ui, self.t("Name", "Название"), |ui| line(ui, &mut q.name, lang, 420.0));
        let rename = self.ident(ui, q, folder);
        row(ui, "", |ui| {
            let mut on = !q.off;
            ui.checkbox(&mut on, self.t("On: players can take it", "Включён: игроки могут его взять"));
            q.off = !on;
            if !q.author.is_empty() {
                ui.label(RichText::new(format!("{} {} UTC", q.author, q.edited)).weak());
            }
        });
        row(ui, self.t("Kind", "Тип"), |ui| {
            for k in Kind::ALL {
                let name = match k {
                    Kind::Fetch => self.t("Bring items", "Принести"),
                    Kind::Deliver => self.t("Deliver to another", "Доставить другому"),
                    Kind::Kill => self.t("Kill", "Убить"),
                    Kind::Talk => self.t("Talk to another", "Поговорить с другим"),
                    Kind::Dungeon => self.t("Closed dungeon", "Закрытый данж"),
                    Kind::Graph => continue,
                };
                ui.selectable_value(&mut q.kind, k, name);
            }
            let about = self.t("Several steps, answers to choose from, branches. There is no way back to the form but Undo all", "Несколько шагов, выбор ответов, ветки. Обратно в форму вернуть можно только кнопкой «Отменить всё»");
            let whole = self.t("A dungeon has no nodes yet", "Данж пока нельзя разобрать на ноды");
            if ui.add_enabled(q.kind != Kind::Dungeon, egui::Button::new(self.t("Turn into nodes", "Разобрать на ноды"))).on_hover_text(about).on_disabled_hover_text(whole).clicked() {
                q.to_graph();
            }
        });
        if q.dungeon.is_some() {
            self.dungeon_ways(ui, q);
            return rename;
        }
        self.who(ui, self.t("Who gives it", "Кто даёт"), &mut q.giver, For::Giver);
        match q.kind {
            Kind::Deliver => self.who(ui, self.t("Deliver to", "Кому доставить"), &mut q.receiver, For::Receiver),
            Kind::Talk => {
                self.who(ui, self.t("Talk to", "С кем поговорить"), &mut q.receiver, For::Receiver);
                row(ui, "", |ui| {
                    let mut back = !q.done.is_empty();
                    if ui.checkbox(&mut back, self.t("Then go back to who gave it for the reward", "Потом вернуться за наградой к тому, кто дал")).changed() {
                        q.set_back(back);
                    }
                });
            }
            Kind::Fetch | Kind::Kill | Kind::Graph | Kind::Dungeon => {}
        }
        rename
    }

    pub fn goal(&mut self, ui: &mut egui::Ui, q: &mut Quest) {
        let lang = self.text_lang;
        if q.kind == Kind::Talk {
            return;
        }
        head(ui, self.t("Goal", "Цель"));
        if q.kind != Kind::Kill {
            row(ui, self.t("Item", "Предмет"), |ui| {
                let width = fits(ui, 220.0);
                ui.add(egui::TextEdit::singleline(&mut q.item).hint_text("Editor ID").desired_width(width));
                if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("Find in the game…", "Найти в игре…"))).clicked() {
                    self.window = Some(Window::Pick(Picker::item()));
                }
                if let Some(e) = self.game.as_ref().and_then(|g| g.find(&q.item)) {
                    ui.label(RichText::new(&e.name).weak());
                }
            });
            row(ui, self.t("How many", "Сколько"), |ui| ui.add(egui::DragValue::new(&mut q.count).range(1..=9999)));
            row(ui, self.t("Called in the goal", "Как назвать в цели"), |ui| line(ui, &mut q.item_name, lang, 320.0));
            return;
        }
        let told = [!q.names.is_empty(), !q.target.is_empty(), !q.part.is_empty()].iter().position(|t| *t);
        let mut by = told.or(self.goal_by.as_ref().filter(|(i, _)| *i == q.id).map(|(_, b)| *b)).unwrap_or(BY_NAME);
        let first = by;
        row(ui, self.t("Whom, by", "Кого, по"), |ui| {
            ui.selectable_value(&mut by, BY_NAME, self.t("shown name", "имени в игре")).on_hover_text(self.t("All with this name, in the language of the server's game data", "Все с таким именем, на языке данных игры на сервере"));
            ui.selectable_value(&mut by, BY_ID, "Editor ID");
            ui.selectable_value(&mut by, BY_PART, self.t("part of the Editor ID", "части Editor ID")).on_hover_text(self.t("\"gecko\" takes every gecko there is", "\"gecko\" подходит ко всем гекконам сразу"));
        });
        if by != first {
            // One way at a time: what was chosen the other way goes.
            q.names.clear();
            q.target.clear();
            q.part.clear();
            self.goal_by = Some((q.id.clone(), by));
        }
        let list = match by {
            BY_NAME => &mut q.names,
            BY_ID => &mut q.target,
            _ => &mut q.part,
        };
        let mut out = None;
        for (i, text) in list.iter_mut().enumerate() {
            row(ui, "", |ui| {
                ui.add(egui::TextEdit::singleline(text).id_salt(("goal", i)).desired_width(260.0));
                if ui.button("x").clicked() {
                    out = Some(i);
                }
            });
        }
        if let Some(i) = out {
            list.remove(i);
        }
        row(ui, "", |ui| {
            if by != BY_PART && ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("Find in the game…", "Найти в игре…"))).clicked() {
                self.window = Some(Window::Pick(Picker::new(if by == BY_NAME { For::KillName } else { For::KillId })));
            }
            if ui.button(self.t("+ By hand", "+ Вручную")).clicked() {
                list.push(String::new());
            }
        });
        if let Some(g) = &self.game {
            let fit = g.targets(&q.target, &q.part, &q.names);
            if !fit.is_empty() {
                let some: Vec<String> = fit.iter().take(40).map(|e| format!("{} ({})", e.name, e.edid)).collect();
                row(ui, "", |ui| ui.label(RichText::new(format!("{}: {}", self.t("Kinds that fit", "Подходит видов"), fit.len())).weak()).on_hover_text(some.join("\n")));
            }
        }
        row(ui, self.t("How many", "Сколько"), |ui| ui.add(egui::DragValue::new(&mut q.count).range(1..=9999)));
        row(ui, self.t("Called in the goal", "Как назвать в цели"), |ui| line(ui, &mut q.target_name, lang, 320.0));
        if q.terms.group {
            row(ui, "", |ui| ui.label(RichText::new(self.t("The party's kills count: it is a quest for a party", "Убийства группы считаются: квест групповой")).weak()));
        } else {
            row(ui, "", |ui| ui.checkbox(&mut q.party, self.t("The party's kills count too", "Убийства группы тоже считаются")));
        }
    }

    /// Who may take the quest `id`, and when again.
    pub fn terms(&mut self, ui: &mut egui::Ui, id: &str, t: &mut Terms) {
        head(ui, self.t("Who may take it", "Кто может взять"));
        row(ui, self.t("Level, at least", "Уровень не ниже"), |ui| ui.add(egui::DragValue::new(&mut t.level).range(0..=100)));
        let name = |o: &Quest| format!("{} ({})", o.name.shown(self.text_lang), o.id);
        row(ui, self.t("After the quest", "После квеста"), |ui| {
            let none = self.t("any time", "без условия");
            let now = if t.after.is_empty() { none.to_string() } else { self.book.quests.get(&t.after).map_or_else(|| format!("{}?", t.after), name) };
            egui::ComboBox::from_id_salt("after").width(fits(ui, 320.0)).selected_text(now).show_ui(ui, |ui| {
                ui.selectable_value(&mut t.after, String::new(), none);
                for o in self.book.quests.values().filter(|o| o.id != id && o.terms.cooldown == 0) {
                    ui.selectable_value(&mut t.after, o.id.clone(), name(o));
                }
            })
            .response
            .on_hover_text(self.t("Only quests done once are listed: the server remembers those", "В списке только разовые квесты: сервер помнит лишь их"));
        });
        self.faction(ui, id, t);
        if t.group && t.group_min == 0 {
            t.settle();
        }
        row(ui, self.t("Party", "Группа"), |ui| {
            let about = self.t("The members near the taker take it too. Kills, items and steps count for all of them together, and each gets the reward", "Квест получают и те из группы, кто рядом с взявшим. Убийства, предметы и шаги у них общие, а награду получает каждый");
            if ui.checkbox(&mut t.group, self.t("a quest for a party", "групповой квест")).on_hover_text(about).changed() {
                t.group_min = 0;
                t.settle();
            }
            if t.group {
                ui.label(self.t("players, at least", "игроков не меньше"));
                ui.add(egui::DragValue::new(&mut t.group_min).range(1..=GROUP_MAX)).on_hover_text(self.t("1: it can be done alone too", "1: можно пройти и одному"));
            } else {
                ui.label(RichText::new(self.t("each for themselves", "каждый сам за себя")).weak());
            }
        });
        row(ui, self.t("Again", "Повтор"), |ui| {
            let mut again = t.cooldown > 0;
            if ui.checkbox(&mut again, self.t("can be taken again after", "можно взять снова через")).changed() {
                t.cooldown = if again { 3600 } else { 0 };
                t.settle();
            }
            if again {
                let mut minutes = (t.cooldown + 59) / 60;
                if ui.add(egui::DragValue::new(&mut minutes).range(1..=60 * 24 * 30).suffix(self.t(" min", " мин"))).changed() {
                    t.cooldown = minutes * 60;
                }
                if minutes >= 60 {
                    ui.label(RichText::new(format!("= {} {} {} {}", minutes / 60, self.t("h", "ч"), minutes % 60, self.t("min", "мин"))).weak());
                }
            } else {
                ui.label(RichText::new(self.t("once for a character", "один раз на персонажа")).weak());
            }
        });
        let dungeon = self.book.quests.get(id).is_some_and(|q| q.dungeon.is_some());
        if t.cooldown > 0 && dungeon {
            row(ui, "", |ui| ui.label(RichText::new(self.t("The time runs from the taking (for a dungeon lost too) and anew from the reward", "Время идёт с момента взятия (даже если данж проигран) и заново с получения награды")).weak()));
        }
        if t.cooldown > 0 {
            row(ui, self.t("The wait is", "Ожидание"), |ui| {
                ui.radio_value(&mut t.cooldown_shared, false, self.t("each player's own", "личное")).on_hover_text(self.t("It runs for who did the quest, from its end", "Идёт у того, кто выполнил квест, с момента сдачи"));
                ui.radio_value(&mut t.cooldown_shared, true, self.t("shared by the server", "общее для сервера")).on_hover_text(self.t("One player or party took it: nobody else can until the time is over. It begins anew when the quest is done, and ends if they give it up", "Один игрок или группа взяли квест, и остальные ждут. После сдачи время идёт заново, а если квест бросили, он снова свободен"));
            });
        }
    }

    /// The players' faction one has to be of.
    fn faction(&self, ui: &mut egui::Ui, id: &str, t: &mut Terms) {
        // A name still to be typed is no choice of the file's: kept beside the field.
        let at = ui.scope_id().with(("faction by name", id));
        let mut by_name = !matches!(t.faction.as_str(), "" | ANY_FACTION) || ui.data(|d| d.get_temp(at).unwrap_or(false));
        row(ui, self.t("Faction", "Фракция"), |ui| {
            for (name, value) in [(self.t("not needed", "не нужна"), ""), (self.t("any", "любая"), ANY_FACTION)] {
                if ui.radio(!by_name && t.faction == value, name).clicked() {
                    t.faction = value.into();
                    by_name = false;
                }
            }
            if ui.radio(by_name, self.t("this one:", "только эта:")).clicked() && !by_name {
                t.faction.clear();
                by_name = true;
            }
            if by_name {
                let width = fits(ui, 200.0);
                ui.add(egui::TextEdit::singleline(&mut t.faction).char_limit(24).hint_text(self.t("its name", "название")).desired_width(width)).on_hover_text(self.t("A faction the players founded, called as in the game's faction window", "Фракция игроков, название как в окне фракции в игре"));
                if t.faction.is_empty() {
                    ui.label(RichText::new(self.t("no name yet: anyone may take it", "без названия квест доступен всем")).color(AMBER));
                }
            }
        });
        ui.data_mut(|d| d.insert_temp(at, by_name));
    }

    pub fn pay(&mut self, ui: &mut egui::Ui, q: &mut Quest) {
        if q.dungeon.is_some() {
            head(ui, self.t("Items and perks on top of any difficulty's reward", "Предметы и перки к награде за любую сложность"));
        } else {
            head(ui, self.t("Reward", "Награда"));
            row(ui, self.t("Caps", "Крышки"), |ui| {
                ui.add(egui::DragValue::new(&mut q.caps).range(0..=1_000_000));
                ui.label("XP");
                ui.add(egui::DragValue::new(&mut q.xp).range(0..=1_000_000));
            });
        }
        let mut out = None;
        for (i, (item, n)) in q.items.iter_mut().enumerate() {
            row(ui, if i == 0 { self.t("Items", "Предметы") } else { "" }, |ui| {
                ui.add(egui::DragValue::new(n).range(1..=9999));
                ui.add(egui::TextEdit::singleline(item).id_salt(("reward", i)).hint_text("Editor ID").desired_width(220.0));
                if ui.button("x").clicked() {
                    out = Some(i);
                }
                if let Some(e) = self.game.as_ref().and_then(|g| g.find(item)) {
                    ui.label(RichText::new(&e.name).weak());
                }
            });
        }
        if let Some(i) = out {
            q.items.remove(i);
        }
        row(ui, "", |ui| {
            if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("+ Item from the game…", "+ Предмет из игры…"))).clicked() {
                self.window = Some(Window::Pick(Picker::new(For::Reward)));
            }
            if ui.button(self.t("+ By hand", "+ Вручную")).clicked() {
                q.items.push((String::new(), 1));
            }
        });
        self.perks(ui, &mut q.perks);
    }

    /// The perks of a reward.
    fn perks(&mut self, ui: &mut egui::Ui, list: &mut Vec<String>) {
        let mut out = None;
        for (i, perk) in list.iter_mut().enumerate() {
            row(ui, if i == 0 { self.t("Perks", "Перки") } else { "" }, |ui| {
                ui.add(egui::TextEdit::singleline(perk).id_salt(("perk", i)).hint_text("Editor ID").desired_width(220.0));
                if ui.button("x").clicked() {
                    out = Some(i);
                }
                if let Some(e) = self.game.as_ref().and_then(|g| g.perk(perk)) {
                    ui.label(RichText::new(&e.name).weak());
                }
            });
        }
        if let Some(i) = out {
            list.remove(i);
        }
        row(ui, "", |ui| {
            if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("+ Perk from the game…", "+ Перк из игры…"))).clicked() {
                self.window = Some(Window::Pick(Picker::new(For::Perk)));
            }
            if ui.push_id("perk", |ui| ui.button(self.t("+ By hand", "+ Вручную"))).inner.clicked() {
                list.push(String::new());
            }
        });
    }

    fn talk(&mut self, ui: &mut egui::Ui, now: &Quest, q: &mut Quest) {
        let lang = self.text_lang;
        if now.topics().is_empty() {
            return;
        }
        head(ui, self.t("Dialogue", "Диалог"));
        ui.label(RichText::new(self.t("Each line of an answer is a subtitle of its own.", "Каждая строка ответа станет отдельным субтитром.")).weak());
        let mut people: Vec<&str> = Vec::new();
        for (part, who) in now.topics().into_iter().map(|t| (t.part, t.who)) {
            if !who.is_empty() && !people.contains(&who) {
                people.push(who);
            }
            let (title, say, answer, bye) = match part {
                Part::Offer => (self.t("The player takes the quest", "Игрок берёт квест"), &mut q.offer_say, &mut q.offer_answer, &mut q.offer_bye),
                Part::To => (self.t("The player comes to talk", "Игрок пришёл поговорить"), &mut q.to_say, &mut q.to_answer, &mut q.to_bye),
                Part::Done => (self.t("The player turns the quest in", "Игрок сдаёт квест"), &mut q.done_say, &mut q.done_answer, &mut q.done_bye),
                Part::Ask(_) | Part::Answer(..) => continue,
            };
            ui.add_space(6.0);
            ui.push_id(title, |ui| {
                ui.label(RichText::new(title).strong());
                row(ui, self.t("The player says", "Говорит игрок"), |ui| line(ui, say, lang, f32::INFINITY));
                let name = self.book.npcs.get(who).map(|n| n.name.shown(lang).to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "NPC".into());
                row(ui, &format!("{name}:"), |ui| lines(ui, answer, lang, 3));
                row(ui, "", |ui| {
                    ui.checkbox(bye, self.t("Goodbye: the talk ends", "Goodbye: закончить разговор"))
                        .on_hover_text(self.t("The dialogue closes after this answer. Without it the NPC's list of lines comes again", "После этого ответа диалог закроется. Без галочки снова откроется список реплик NPC"))
                });
            });
        }
        for key in people {
            self.manner(ui, key);
        }
    }

    /// What an NPC says whatever the quest: the same in all of its quests.
    pub fn manner(&mut self, ui: &mut egui::Ui, key: &str) {
        let Some(was) = self.book.npcs.get(key).cloned() else { return };
        let mut n = was.clone();
        let lang = self.text_lang;
        ui.add_space(6.0);
        let title = if ui.max_rect().width() < 520.0 { self.t("This NPC's name and greeting", "Имя и приветствие этого NPC").to_string() } else { format!("{}: {}", self.person(key), self.t("name, greeting, talk of the jobs (for all of its quests)", "имя, приветствие, разговор о поручениях (для всех его квестов)")) };
        egui::CollapsingHeader::new(title).id_salt(("npc", key)).show(ui, |ui| {
            row(ui, self.t("Name", "Имя"), |ui| line(ui, &mut n.name, lang, 320.0));
            self.says(ui, &mut n, key);
        });
        if n != was {
            self.book.npcs.insert(key.into(), n);
        }
    }

    /// Its greeting and the talk of its jobs.
    pub fn says(&self, ui: &mut egui::Ui, n: &mut Npc, key: &str) {
        let lang = self.text_lang;
        row(ui, self.t("Greeting", "Приветствие"), |ui| lines(ui, &mut n.greeting, lang, 2));
        if !n.own() {
            row(ui, "", |ui| ui.label(RichText::new(self.t("It is heard instead of the NPC's own greeting while there is a quest", "Звучит вместо обычного приветствия NPC")).color(AMBER)));
        }
        row(ui, "", |ui| {
            let mut has = !n.status.is_empty();
            if ui.checkbox(&mut has, self.t("It can be asked how the jobs stand", "Можно спросить, как идут поручения")).changed() {
                n.status = if has { format!("MPE_{key}_Status") } else { String::new() };
            }
        });
        if !n.status.is_empty() {
            row(ui, self.t("The player asks", "Спрашивает игрок"), |ui| line(ui, &mut n.status_say, lang, f32::INFINITY));
            row(ui, self.t("The answer", "Ответ"), |ui| lines(ui, &mut n.status_answer, lang, 2));
        }
    }

    /// Put what was picked where it was asked for.
    pub fn picked(&mut self, to: For, e: &nvf_quests::data::Entry) {
        if self.picked_item(to, e) || self.picked_rule(to, e) || self.picked_npc(to, e) || self.picked_chest(to, e) {
            return;
        }
        let Some(id) = self.selected.clone() else { return };
        let words = self.words_of(e);
        let npc = matches!(to, For::Giver | For::Receiver | For::Talk).then(|| self.book.npc_for(&e.edid, &e.plugin, e.form, words.clone()));
        let picked = self.view.picked(&id).map(str::to_string);
        let Some(whole) = self.book.quests.get_mut(&id) else { return };
        let mut one = String::new();
        std::mem::swap(&mut one, &mut whole.id);
        let node = picked.filter(|_| whole.kind == Kind::Graph).and_then(|n| whole.nodes.iter().position(|o| o.id == n));
        // A step's goal and an ending's pay are a quest's.
        let mut q = match node {
            Some(i) => step(&whole.nodes[i]),
            None => std::mem::take(whole),
        };
        let answer = |k: usize, whole: &mut Quest, list: fn(&mut Answer) -> &mut Vec<(String, i64)>| {
            let Some(n) = node.map(|i| &mut whole.nodes[i]) else { return };
            if n.kind == Step::Use {
                let mut a = n.asks();
                list(&mut a).push((e.edid.clone(), 1));
                n.ask_for(a);
            } else if let Some(a) = n.answers.get_mut(k) {
                list(a).push((e.edid.clone(), 1));
            }
        };
        match to {
            For::Giver => q.giver = npc.unwrap_or_default(),
            For::Receiver => q.receiver = npc.unwrap_or_default(),
            For::Talk => {
                if let Some(i) = node {
                    whole.nodes[i].npc = npc.unwrap_or_default();
                }
            }
            For::Item => {
                q.item = e.edid.clone();
                q.item_name = words;
            }
            For::Reward => q.items.push((e.edid.clone(), 1)),
            For::Foe(tier, pack) => {
                let pack = q.dungeon.as_mut().and_then(|d| d.tiers.get_mut(tier)).and_then(|t| t.packs.get_mut(pack));
                if let Some(pack) = pack.filter(|p| !p.contains(&e.edid)) {
                    pack.retain(|w| !w.is_empty());
                    pack.push(e.edid.clone());
                }
            }
            For::Perk => {
                q.perks.retain(|p| !p.is_empty());
                if !q.perks.contains(&e.edid) {
                    q.perks.push(e.edid.clone());
                }
            }
            For::KillName | For::KillId => {
                let (list, text) = if to == For::KillName { (&mut q.names, &e.name) } else { (&mut q.target, &e.edid) };
                if !list.contains(text) {
                    list.push(text.clone());
                }
                if q.target_name.is_empty() {
                    q.target_name = words;
                }
            }
            For::Spawn => {
                if let Some(i) = node {
                    let list = &mut whole.nodes[i].spawn;
                    list.retain(|s| !s.0.is_empty());
                    list.push((e.edid.clone(), 1));
                }
                if q.target_name.is_empty() {
                    q.target_name = words;
                }
            }
            For::Has(k) => answer(k, whole, |a| &mut a.has),
            For::Take(k) => answer(k, whole, |a| &mut a.take),
            For::Give(k) => answer(k, whole, |a| &mut a.give),
            For::Use => {
                if let Some(n) = node.map(|i| &mut whole.nodes[i]).filter(|n| n.kind == Step::Use && n.uses.len() < USES_MAX) {
                    n.uses.push(Use { like: Record { edid: e.edid.clone(), plugin: e.plugin.clone(), form: e.form }, name: words, ..Default::default() });
                }
            }
            // Taken above.
            _ => {}
        }
        match node {
            Some(i) => {
                unstep(q, &mut whole.nodes[i]);
                whole.id = one;
                whole.settle();
            }
            None => {
                *whole = q;
                whole.id = one;
                // A dungeon has a talk once somebody gives it.
                if whole.dungeon.is_some() {
                    whole.settle();
                }
            }
        }
    }
}

/// A node's goal and pay as a simple quest's, for the fields and the picks that both have.
pub fn step(n: &Node) -> Quest {
    let n = n.clone();
    Quest {
        kind: if n.kind == Step::Kill { Kind::Kill } else { Kind::Fetch },
        item: n.item,
        item_name: n.item_name,
        target: n.target,
        part: n.part,
        names: n.names,
        target_name: n.target_name,
        count: n.count,
        party: n.party,
        caps: n.caps,
        xp: n.xp,
        items: n.items,
        perks: n.perks,
        ..Default::default()
    }
}

/// And back.
pub fn unstep(q: Quest, n: &mut Node) {
    (n.item, n.item_name) = (q.item, q.item_name);
    (n.target, n.part, n.names, n.target_name) = (q.target, q.part, q.names, q.target_name);
    (n.count, n.party) = (q.count, q.party);
    (n.caps, n.xp, n.items, n.perks) = (q.caps, q.xp, q.items, q.perks);
}

impl For {
    pub fn whats(self) -> &'static [What] {
        match self {
            For::Giver | For::Receiver | For::Talk | For::NewNpc | For::Like => &[What::Npc],
            For::Item | For::Reward | For::Has(_) | For::Take(_) | For::Give(_) | For::Wear | For::Arm | For::Carry | For::NewItem | For::Looks => &[What::Item],
            For::Perk => &[What::Perk],
            For::Use => &[What::Thing, What::Container],
            For::KillName | For::KillId | For::Spawn | For::Foe(..) => &[What::Creature, What::Npc],
            For::LootItem => &[What::Item],
            For::LootList => &[What::List],
            For::LootBox | For::EventBox | For::NewChest | For::ChestLike => &[What::Container],
            For::Merchant => &[What::Npc, What::Creature],
        }
    }

    /// The one kind of record it takes, of those `whats`.
    pub fn sig(self) -> Option<&'static [u8; 4]> {
        match self {
            For::Wear => Some(b"ARMO"),
            For::Arm => Some(b"WEAP"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_quests::data::Entry;

    #[test]
    fn what_is_picked_goes_in_its_place() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::new(dir.clone());
        a.add_quest(None);
        let e = |what, edid: &str, name: &str| Entry { what, sig: *b"MISC", edid: edid.into(), name: name.into(), plugin: "FalloutNV.esm".into(), form: 7, placed: true };
        a.picked(For::Giver, &e(What::Npc, "GSSunnySmiles", "Санни"));
        a.picked(For::Item, &e(What::Item, "GeckoHide", "Gecko Hide"));
        a.picked(For::Reward, &e(What::Item, "Stimpak", "Stimpak"));
        // A perk once, however often it is picked.
        for _ in 0..2 {
            a.picked(For::Perk, &e(What::Perk, "Toughness", "Toughness"));
        }
        assert_eq!(a.book.quests["quest"].perks, ["Toughness"]);
        let q = &a.book.quests["quest"];
        assert_eq!((q.giver.as_str(), q.item.as_str(), &q.items), ("gssunnysmiles", "GeckoHide", &vec![("Stimpak".to_string(), 1)]));
        assert_eq!(q.item_name, Words::new("Gecko Hide", ""));
        let n: &Npc = &a.book.npcs["gssunnysmiles"];
        assert_eq!((n.name.ru.as_str(), n.npc_form), ("Санни", 7));
        // The same creature twice is one.
        for _ in 0..2 {
            a.picked(For::KillName, &e(What::Creature, "NVCrGecko", "Gecko"));
        }
        assert_eq!(a.book.quests["quest"].names, ["Gecko"]);
        // A thing to use, on the node that is open.
        a.add_use();
        let id = a.selected.clone().unwrap();
        assert_eq!(a.book.quests[&id].nodes.iter().map(|n| n.kind).collect::<Vec<_>>(), [Step::Talk, Step::Use, Step::End]);
        assert!(a.book.quests[&id].reached("n1").contains("n3"));
        a.view.go(&id, "n2");
        a.picked(For::Use, &e(What::Thing, "FakePump", "Pump"));
        a.picked(For::Take(0), &e(What::Item, "SpareParts", "Scrap Metal"));
        let n = a.book.quests[&id].node("n2").unwrap();
        assert_eq!((n.uses[0].called(), &n.uses[0].name), ("FakePump".to_string(), &Words::new("Pump", "")));
        assert_eq!((n.take.as_slice(), n.asks().asks()), (&[("SpareParts".to_string(), 1)][..], true));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
