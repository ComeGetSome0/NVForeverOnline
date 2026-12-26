//! The form of the chosen quest: what it is, who gives it, its goal, terms, pay and lines.

use crate::app::{App, AMBER};
use nvf_quests::data::What;
use nvf_quests::model::{good_folder, Kind, Lang, Part, Quest, Words, ID_MAX};
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, RichText};

/// How a kill's goal is told.
const BY_NAME: usize = 0;
const BY_ID: usize = 1;
const BY_PART: usize = 2;

/// Where the fields begin, so that they stand under each other.
const LABEL: f32 = 150.0;

fn row<R>(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(LABEL, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LABEL);
            ui.add(egui::Label::new(label).truncate());
        });
        add(ui)
    })
    .inner
}

fn head(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(RichText::new(text).strong().size(15.0));
    ui.separator();
}

/// A line of text in `lang`; what the other language says stands in it, weak, while empty.
fn line(ui: &mut egui::Ui, w: &mut Words, lang: Lang, width: f32) {
    let hint = w.shown(lang).to_string();
    ui.add(egui::TextEdit::singleline(w.of_mut(lang)).hint_text(hint).desired_width(width));
}

fn lines(ui: &mut egui::Ui, w: &mut Words, lang: Lang, rows: usize) {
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
    fn person(&self, key: &str) -> String {
        match self.book.npcs.get(key) {
            None if key.is_empty() => self.t("nobody", "не выбран").into(),
            None => format!("{key}?"),
            Some(n) if n.name.is_empty() => n.npc.clone(),
            Some(n) => format!("{} ({})", n.name.shown(self.text_lang), n.npc),
        }
    }

    /// The choice of an NPC: one that is here already, or another of the game's.
    fn who(&mut self, ui: &mut egui::Ui, label: &str, key: &mut String, to: For) {
        let people: Vec<(String, String)> = self.book.npcs.keys().map(|k| (k.clone(), self.person(k))).collect();
        let now = self.person(key);
        row(ui, label, |ui| {
            egui::ComboBox::from_id_salt(label).width(320.0).selected_text(now).show_ui(ui, |ui| {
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
        let Some(id) = self.selected.clone().filter(|i| self.book.quests.contains_key(i)) else {
            ui.centered_and_justified(|ui| ui.label(self.t("Choose a quest on the left, or make a new one", "Выбери квест слева или создай новый")));
            return;
        };
        let was = self.book.quests[&id].clone();
        let mut q = was.clone();
        let mut folder = self.book.folders.get(&id).cloned().unwrap_or_default();
        let mut rename = None;
        egui::ScrollArea::vertical().id_salt(("form", &id)).auto_shrink([false, false]).show(ui, |ui| {
            // A field keeps its place in the text by its id: each quest has its own.
            ui.push_id(&id, |ui| {
                rename = self.what(ui, &mut q, &mut folder);
                self.goal(ui, &mut q);
                self.terms(ui, &mut q);
                self.pay(ui, &mut q);
                self.talk(ui, &q.clone(), &mut q);
            });
            ui.add_space(20.0);
        });
        if q != was {
            if q.kind == Kind::Talk && was.kind != Kind::Talk {
                q.set_back(false);
            }
            if matches!(q.kind, Kind::Fetch | Kind::Kill) && matches!(was.kind, Kind::Deliver | Kind::Talk) {
                q.receiver.clear();
            }
            q.settle();
            self.book.quests.insert(id.clone(), q);
        }
        if folder.is_empty() {
            self.book.folders.remove(&id);
        } else if good_folder(&folder) {
            self.book.folders.insert(id.clone(), folder);
        }
        // Who gives and takes no quest any more needs no file.
        let used: std::collections::BTreeSet<String> = self.book.quests.values().flat_map(|q| [q.giver.clone(), q.receiver.clone()]).collect();
        self.book.npcs.retain(|k, _| used.contains(k) || self.folder.kept.npcs.contains_key(k));
        if let Some(to) = rename {
            self.rename(&id, &to);
        }
    }

    /// Its names, kind and people. A new id, if one was typed.
    fn what(&mut self, ui: &mut egui::Ui, q: &mut Quest, folder: &mut String) -> Option<String> {
        let lang = self.text_lang;
        let mut rename = None;
        ui.add_space(4.0);
        row(ui, self.t("Name", "Название"), |ui| line(ui, &mut q.name, lang, 420.0));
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
                };
                ui.selectable_value(&mut q.kind, k, name);
            }
        });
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
            Kind::Fetch | Kind::Kill => {}
        }
        rename
    }

    fn goal(&mut self, ui: &mut egui::Ui, q: &mut Quest) {
        let lang = self.text_lang;
        if q.kind == Kind::Talk {
            return;
        }
        head(ui, self.t("Goal", "Цель"));
        if q.kind != Kind::Kill {
            row(ui, self.t("Item", "Предмет"), |ui| {
                ui.add(egui::TextEdit::singleline(&mut q.item).hint_text("Editor ID").desired_width(220.0));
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
        row(ui, "", |ui| ui.checkbox(&mut q.party, self.t("The party's kills count too", "Убийства группы тоже считаются")));
    }

    fn terms(&mut self, ui: &mut egui::Ui, q: &mut Quest) {
        head(ui, self.t("Who may take it", "Кто может взять"));
        row(ui, self.t("Level, at least", "Уровень не ниже"), |ui| ui.add(egui::DragValue::new(&mut q.level).range(0..=100)));
        let name = |o: &Quest| format!("{} ({})", o.name.shown(self.text_lang), o.id);
        row(ui, self.t("After the quest", "После квеста"), |ui| {
            let none = self.t("any time", "без условия");
            let now = if q.after.is_empty() { none.to_string() } else { self.book.quests.get(&q.after).map_or_else(|| format!("{}?", q.after), name) };
            egui::ComboBox::from_id_salt("after").width(320.0).selected_text(now).show_ui(ui, |ui| {
                ui.selectable_value(&mut q.after, String::new(), none);
                for o in self.book.quests.values().filter(|o| o.id != q.id && o.cooldown == 0) {
                    ui.selectable_value(&mut q.after, o.id.clone(), name(o));
                }
            })
            .response
            .on_hover_text(self.t("Only quests done once are listed: the server remembers those", "В списке только разовые квесты: сервер помнит лишь их"));
        });
        row(ui, self.t("Again", "Повтор"), |ui| {
            let mut again = q.cooldown > 0;
            if ui.checkbox(&mut again, self.t("can be taken again after", "можно взять снова через")).changed() {
                q.cooldown = if again { 3600 } else { 0 };
            }
            if again {
                let mut minutes = (q.cooldown + 59) / 60;
                if ui.add(egui::DragValue::new(&mut minutes).range(1..=60 * 24 * 30).suffix(self.t(" min", " мин"))).changed() {
                    q.cooldown = minutes * 60;
                }
                if minutes >= 60 {
                    ui.label(RichText::new(format!("= {} {} {} {}", minutes / 60, self.t("h", "ч"), minutes % 60, self.t("min", "мин"))).weak());
                }
            } else {
                ui.label(RichText::new(self.t("once for a character", "один раз на персонажа")).weak());
            }
        });
    }

    fn pay(&mut self, ui: &mut egui::Ui, q: &mut Quest) {
        head(ui, self.t("Reward", "Награда"));
        row(ui, self.t("Caps", "Крышки"), |ui| {
            ui.add(egui::DragValue::new(&mut q.caps).range(0..=1_000_000));
            ui.label("XP");
            ui.add(egui::DragValue::new(&mut q.xp).range(0..=1_000_000));
        });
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
    }

    fn talk(&mut self, ui: &mut egui::Ui, now: &Quest, q: &mut Quest) {
        let lang = self.text_lang;
        head(ui, self.t("Dialogue", "Диалог"));
        ui.label(RichText::new(self.t("Each line of an answer is a subtitle of its own.", "Каждая строка ответа станет отдельным субтитром.")).weak());
        let mut people: Vec<&str> = Vec::new();
        for (part, _, who, _, _) in now.topics() {
            if !who.is_empty() && !people.contains(&who) {
                people.push(who);
            }
            let title = match part {
                Part::Offer => self.t("The player takes the quest", "Игрок берёт квест"),
                Part::To => self.t("The player comes to talk", "Игрок пришёл поговорить"),
                Part::Done => self.t("The player turns the quest in", "Игрок сдаёт квест"),
            };
            let (say, answer) = match part {
                Part::Offer => (&mut q.offer_say, &mut q.offer_answer),
                Part::To => (&mut q.to_say, &mut q.to_answer),
                Part::Done => (&mut q.done_say, &mut q.done_answer),
            };
            ui.add_space(6.0);
            ui.push_id(title, |ui| {
                ui.label(RichText::new(title).strong());
                row(ui, self.t("The player says", "Говорит игрок"), |ui| line(ui, say, lang, f32::INFINITY));
                let name = self.book.npcs.get(who).map(|n| n.name.shown(lang).to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "NPC".into());
                row(ui, &format!("{name}:"), |ui| lines(ui, answer, lang, 3));
            });
        }
        for key in people {
            self.manner(ui, key);
        }
    }

    /// What an NPC says whatever the quest: the same in all of its quests.
    fn manner(&mut self, ui: &mut egui::Ui, key: &str) {
        let Some(was) = self.book.npcs.get(key).cloned() else { return };
        let mut n = was.clone();
        let lang = self.text_lang;
        ui.add_space(6.0);
        let title = format!("{}: {}", self.person(key), self.t("name, greeting, talk of the jobs (for all of its quests)", "имя, приветствие, разговор о поручениях (для всех его квестов)"));
        egui::CollapsingHeader::new(title).id_salt(("npc", key)).show(ui, |ui| {
            row(ui, self.t("Name", "Имя"), |ui| line(ui, &mut n.name, lang, 320.0));
            row(ui, self.t("Greeting", "Приветствие"), |ui| lines(ui, &mut n.greeting, lang, 2));
            row(ui, "", |ui| ui.label(RichText::new(self.t("It is heard instead of the NPC's own greeting while there is a quest", "Звучит вместо обычного приветствия NPC")).color(AMBER)));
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
        });
        if n != was {
            self.book.npcs.insert(key.into(), n);
        }
    }

    /// Put what was picked where it was asked for.
    pub fn picked(&mut self, to: For, e: &nvf_quests::data::Entry) {
        let Some(id) = self.selected.clone() else { return };
        let words = game_words(&e.name);
        let npc = matches!(to, For::Giver | For::Receiver).then(|| self.book.npc_for(&e.edid, &e.plugin, e.form, words.clone()));
        let Some(q) = self.book.quests.get_mut(&id) else { return };
        match to {
            For::Giver => q.giver = npc.unwrap_or_default(),
            For::Receiver => q.receiver = npc.unwrap_or_default(),
            For::Item => {
                q.item = e.edid.clone();
                q.item_name = words;
            }
            For::Reward => q.items.push((e.edid.clone(), 1)),
            For::KillName | For::KillId => {
                let (list, text) = if to == For::KillName { (&mut q.names, &e.name) } else { (&mut q.target, &e.edid) };
                if !list.contains(text) {
                    list.push(text.clone());
                }
                if q.target_name.is_empty() {
                    q.target_name = words;
                }
            }
        }
    }
}

impl For {
    pub fn whats(self) -> &'static [What] {
        match self {
            For::Giver | For::Receiver => &[What::Npc],
            For::Item | For::Reward => &[What::Item],
            For::KillName | For::KillId => &[What::Creature, What::Npc],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_quests::data::Entry;
    use nvf_quests::model::Npc;

    #[test]
    fn what_is_picked_goes_in_its_place() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::new(dir.clone());
        a.add_quest(None);
        let e = |what, edid: &str, name: &str| Entry { what, edid: edid.into(), name: name.into(), plugin: "FalloutNV.esm".into(), form: 7, placed: true };
        a.picked(For::Giver, &e(What::Npc, "GSSunnySmiles", "Санни"));
        a.picked(For::Item, &e(What::Item, "GeckoHide", "Gecko Hide"));
        a.picked(For::Reward, &e(What::Item, "Stimpak", "Stimpak"));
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
        std::fs::remove_dir_all(dir).unwrap();
    }
}
