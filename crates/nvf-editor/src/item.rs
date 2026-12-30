//! The form of an item of the authors' own (docs/design/online-server.md §26.310): what it is
//! called and looks like, whether it is a quest item, and who asks for it or gives it.

use crate::app::{named_so, App, AMBER, RED};
use crate::form::{game_words, head, line, row};
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, RichText};
use nvf_quests::data::{Entry, What};
use nvf_quests::items::{own, Item, VALUE_MAX, WEIGHT_MAX};
use nvf_quests::model::{id_of, Book, By, Lang, Record, Words};
use nvf_quests::rows;

/// Who goes by an item: a link to it.
#[derive(Debug, Clone, PartialEq)]
pub enum User {
    Quest(String),
    Npc(String),
    Rule(rows::Id),
}

impl App {
    /// The own item on the screen.
    pub fn shown_item(&self) -> Option<String> {
        self.item.clone().filter(|i| self.book.items.contains_key(i))
    }

    pub fn show_item(&mut self, id: &str) {
        if self.world.on {
            self.world.settle();
        }
        (self.item, self.world.on, self.rules.on) = (Some(id.to_string()), false, false);
    }

    /// An own item for whoever writes quests.
    pub fn item_called(&self, id: &str, book: &Book) -> String {
        let name = self.book.items.get(id).or_else(|| book.items.get(id)).map_or(id, |i| i.called(self.text_lang));
        format!("{} {name}", self.t("item", "предмет"))
    }

    /// The name of a picked thing in both languages, as far as it has them.
    pub fn words_of(&self, e: &Entry) -> Words {
        own(&e.edid).and_then(|i| self.book.items.get(i)).map_or_else(|| game_words(&e.name), |i| i.name.clone())
    }

    pub fn item_form(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(was) = self.book.items.get(id).cloned() else { return };
        let mut i = was.clone();
        egui::ScrollArea::vertical().id_salt(("item form", id)).auto_shrink([false, false]).show(ui, |ui| {
            ui.push_id(("item", id), |ui| {
                self.about_item(ui, &mut i);
                self.used_in(ui, id);
            });
            ui.add_space(20.0);
        });
        // A pick from the game's data goes into the book itself.
        if i != was && self.book.items.get(id) == Some(&was) {
            self.book.items.insert(id.into(), i);
        }
    }

    fn about_item(&mut self, ui: &mut egui::Ui, i: &mut Item) {
        let lang = self.text_lang;
        ui.add_space(4.0);
        head(ui, self.t("Item of your own", "Свой предмет"));
        row(ui, self.t("Name", "Название"), |ui| line(ui, &mut i.name, lang, 420.0));
        row(ui, "id", |ui| ui.label(RichText::new(i.edid()).monospace()).on_hover_text(self.t("The Editor ID of its record: until the first save it follows the name", "Editor ID его записи: до первого сохранения идёт за названием")));
        row(ui, self.t("Looks like", "Выглядит как"), |ui| {
            let name = self.game.as_ref().and_then(|g| g.item(&i.like.plugin, i.like.form)).map(|e| e.name.clone()).filter(|n| !n.is_empty());
            ui.label(match (i.like.edid.as_str(), name) {
                ("", _) => self.t("not chosen", "не выбрано").to_string(),
                (e, Some(name)) => format!("{name} ({e})"),
                (e, None) => e.to_string(),
            });
            let hint = self.t("The game's data is not read: set its folder in the settings", "Данные игры не прочитаны: укажи папку в настройках");
            if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("Choose…", "Выбрать…"))).on_disabled_hover_text(hint).clicked() {
                self.window = Some(Window::Pick(Picker::new(For::Looks)));
            }
        });
        row(ui, "", |ui| ui.label(RichText::new(self.t("Only the model and the icon are taken from it", "От него берутся только модель и иконка")).weak().small()));
        row(ui, self.t("Value", "Цена"), |ui| ui.add(egui::DragValue::new(&mut i.value).range(0..=VALUE_MAX)));
        row(ui, self.t("Weight", "Вес"), |ui| ui.add(egui::DragValue::new(&mut i.weight).range(0.0..=WEIGHT_MAX).speed(0.1).max_decimals(2)));
        row(ui, "", |ui| ui.checkbox(&mut i.quest, self.t("Quest item", "Квестовый предмет")));
        let about = if i.quest {
            self.t("The player cannot drop, sell or trade it or put it in the bank, and keeps it at death. Only a quest takes it", "Игрок не может его выбросить, продать, передать другому или положить в банк, и не теряет при смерти. Забрать его может только квест")
        } else {
            self.t("A thing like any other: it can be dropped, sold and traded", "Обычная вещь: можно выбросить, продать и передать")
        };
        row(ui, "", |ui| ui.label(RichText::new(about).weak().small()));
        if self.folder.kept.items.get(&i.id) != Some(i) {
            row(ui, "", |ui| ui.label(RichText::new(self.t("A new or changed item is in the game after the server's restart. Until then its quests are not offered", "Новый или изменённый предмет появится в игре после restart сервера. До этого квесты с новым предметом не выдаются")).color(AMBER)));
        }
        if !i.author.is_empty() {
            row(ui, "", |ui| ui.label(RichText::new(format!("{} {} UTC", i.author, i.made)).weak()));
        }
    }

    /// Who asks for the item `id`, takes it or gives it: each and its name.
    pub fn item_users(&self, id: &str) -> Vec<(User, String)> {
        self.book
            .by_item(id)
            .filter_map(|by| match by {
                By::Quest(q) => Some((User::Quest(q.id.clone()), self.quest_name(&q.id, None))),
                By::Npc(n) => Some((User::Npc(n.key.clone()), format!("NPC {}", self.person(&n.key)))),
                By::Row(r) => Some((User::Rule(r.clone()), self.rule_called(r))),
                By::Site(_) | By::Chest(_) => None,
            })
            .collect()
    }

    fn used_in(&mut self, ui: &mut egui::Ui, id: &str) {
        head(ui, self.t("Where it is used", "Где используется"));
        let of = self.item_users(id);
        if of.is_empty() {
            ui.label(RichText::new(self.t("Nowhere yet. In a quest press \"Find in the game…\": your own items come first in the list", "Пока нигде. В квесте нажми «Найти в игре…»: свои предметы стоят первыми в списке")).color(AMBER));
        }
        for (who, name) in of {
            if ui.link(name).clicked() {
                match who {
                    User::Quest(q) => (self.selected, self.npc, self.item) = (Some(q), None, None),
                    User::Npc(k) => (self.npc, self.item) = (Some(k), None),
                    User::Rule(r) => self.show_rule(&r),
                }
            }
        }
    }

    /// The own items in the list on the left; the one chosen.
    pub fn item_list(&self, ui: &mut egui::Ui, find: &str) -> Option<String> {
        let lang = self.text_lang;
        let mut rows: Vec<&Item> = self.book.items.values().filter(|i| find.is_empty() || [&i.id, &i.name.en, &i.name.ru].iter().any(|t| t.to_lowercase().contains(find))).collect();
        if rows.is_empty() {
            return None;
        }
        rows.sort_by_key(|i| i.called(lang).to_lowercase());
        let mut pick = None;
        ui.add_space(4.0);
        ui.label(RichText::new(self.t("own items", "свои предметы")).small().strong());
        for i in rows {
            let kept = self.folder.kept.items.get(&i.id) == Some(i);
            let mut text = RichText::new(format!("{}{}", i.called(lang), if kept { "" } else { " *" }));
            if self.problems.iter().any(|p| p.error && p.item.as_ref() == Some(&i.id)) {
                text = text.color(RED);
            }
            if ui.push_id(("own item", &i.id), |ui| ui.selectable_label(self.item.as_ref() == Some(&i.id), text)).inner.on_hover_text(i.edid()).clicked() {
                pick = Some(i.id.clone());
            }
        }
        pick
    }

    /// A copy of the own item `id`, on the screen.
    pub fn copy_item(&mut self, id: &str) {
        let Some(old) = self.book.items.get(id).cloned() else { return };
        let mut name = old.name.clone();
        for w in [&mut name.en, &mut name.ru].into_iter().filter(|w| !w.is_empty()) {
            w.push_str(" (2)");
        }
        let new = self.book.new_item(name);
        let i = self.book.items.get_mut(&new).expect("made above");
        *i = Item { id: i.id.clone(), name: i.name.clone(), form: i.form, author: String::new(), made: String::new(), ..old };
        self.show_item(&new);
    }

    /// Own items that are in no file yet are called by their names: it is kept for good.
    pub fn name_items(&mut self) {
        self.book.items.values_mut().for_each(Item::trim);
        let new: Vec<(String, String)> = self.book.items.values().filter(|i| !self.folder.kept.items.contains_key(&i.id) && !self.taken_items.contains_key(&i.id)).map(|i| (i.id.clone(), id_of(i.name.shown(Lang::En)))).collect();
        for (id, to) in new {
            if to.is_empty() || named_so(&id, &to) {
                continue;
            }
            let made = self.book.rename_item(&id, &to);
            if self.item.as_ref() == Some(&id) {
                self.item = Some(made);
            }
        }
    }

    /// Make an item called `name` and put it where a thing was being picked; it is shown.
    pub fn new_item_for(&mut self, to: For, name: &str) {
        let id = self.book.new_item(game_words(name.trim()));
        let e = Entry { what: What::Item, sig: *b"MISC", edid: Item::edid_of(&id), name: name.trim().into(), plugin: nvf_quests::plugin::NAME.into(), form: 0, placed: false };
        self.picked(to, &e);
        self.show_item(&id);
    }

    /// Put what was picked for an own item where it was asked for; false: it is another's.
    pub fn picked_item(&mut self, to: For, e: &Entry) -> bool {
        let id = match to {
            For::NewItem => {
                let id = self.book.new_item(game_words(&e.name));
                self.show_item(&id);
                Some(id)
            }
            For::Looks => self.shown_item(),
            _ => return false,
        };
        let (mesh, icon) = self.game.as_ref().and_then(|g| g.look(&e.plugin, e.form)).map(|(m, i)| (m.to_string(), i.to_string())).unwrap_or_default();
        if let Some(i) = id.and_then(|i| self.book.items.get_mut(&i)) {
            (i.like, i.mesh, i.icon) = (Record { edid: e.edid.clone(), plugin: e.plugin.clone(), form: e.form }, mesh, icon);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_quests::data::Game;
    use nvf_quests::rows::{Row, Sort};

    #[test]
    fn an_item_is_made_put_in_a_quest_named_and_copied() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-item-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::new(dir.clone());
        let e = |edid: &str, name: &str, form| Entry { what: What::Item, sig: *b"MISC", edid: edid.into(), name: name.into(), plugin: "FalloutNV.esm".into(), form, placed: false };
        let game = |looks: &[(u32, &str)]| Game { order: vec!["FalloutNV.esm".into()], entries: vec![e("FakeNote", "Note", 7), e("FakePipe", "Pipe", 8)], looks: looks.iter().map(|(f, m)| (("falloutnv.esm".to_string(), *f), (m.to_string(), "a.dds".to_string()))).collect(), ..Default::default() };
        a.game = Some(game(&[(7, "note.nif"), (8, "pipe.nif")]));
        // Made from the list: it has the look and, at first, the name of what it is like.
        a.picked(For::NewItem, &e("FakeNote", "Note", 7));
        assert_eq!(a.shown_item().as_deref(), Some("note"));
        assert_eq!((a.book.items["note"].mesh.as_str(), a.book.items["note"].icon.as_str()), ("note.nif", "a.dds"));
        a.picked(For::Looks, &e("FakePipe", "Pipe", 8));
        assert_eq!((a.book.items["note"].mesh.as_str(), a.book.items["note"].name.en.as_str()), ("pipe.nif", "Note"));
        // Made while a quest's goal is picked: it is the goal, and its form is on the screen.
        a.add_quest(None);
        assert_eq!(a.shown_item(), None, "the quest is on the screen");
        a.new_item_for(For::Item, "Письмо");
        a.picked(For::Looks, &e("FakeNote", "Note", 7));
        let id = a.shown_item().unwrap();
        let q = &a.book.quests["quest"];
        assert_eq!((id.as_str(), q.item.as_str(), &q.item_name), ("pis_mo", "MPEItem_pis_mo", &Words::new("", "Письмо")));
        a.rules.on = false;
        a.book.rows.insert((Sort::Loot, "box".into()), Row::with(&[("items", &["MPEItem_pis_mo 1"])]));
        assert_eq!(a.item_users(&id).len(), 2);
        // It takes its name's id as it is saved, wherever it is used, and keeps it from then on.
        a.book.items.get_mut(&id).unwrap().name = Words::new("Old letter ", "");
        a.book.rows.clear();
        a.save();
        assert!(a.said.as_ref().unwrap().0, "{:?} {:?}", a.said, a.problems);
        assert_eq!((a.shown_item().as_deref(), a.item_users("old_letter").len()), (Some("old_letter"), 1));
        assert!(dir.join("quests-editor/items/old_letter.toml").is_file() && dir.join("quests-editor/OnlineQuests.esp").is_file());
        a.book.items.get_mut("old_letter").unwrap().name.en = "Letter".into();
        a.save();
        assert!(a.folder.kept.items.contains_key("old_letter"));
        a.copy_item("old_letter");
        assert_eq!(a.shown_item().as_deref(), Some("letter_2"));
        let (one, two) = (&a.book.items["old_letter"], &a.book.items["letter_2"]);
        assert!(one.mesh == two.mesh && one.form != two.form);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
