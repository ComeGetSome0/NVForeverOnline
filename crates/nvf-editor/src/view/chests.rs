//! The containers on the page «World» (docs/design/online-server.md §26.295): put where the
//! author clicks, each with the loot preset the server fills it by. One stands at a point of
//! its own, so it is moved, turned and lifted as a point is.

use super::tab::{Picked, Tool};
use crate::app::{App, AMBER, RED};
use crate::form::{head, row};
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, Color32, RichText};
use glam::Vec3;
use nvf_quests::chests::{Chest, MOST, REFILL_MAX};
use nvf_quests::data::Entry;
use nvf_quests::model::Record;
use nvf_quests::points::Point;
use nvf_quests::rows::{self, Sort};

pub(super) const COLOUR: Color32 = Color32::from_rgb(205, 225, 120);

impl App {
    pub fn chest_called(&self, id: &str) -> String {
        self.book.chests.get(id).map(|c| c.name.trim()).filter(|n| !n.is_empty()).unwrap_or(id).to_string()
    }

    /// The containers in the list on the left: one to go to, and one to be put somewhere.
    pub(super) fn chest_list(&self, ui: &mut egui::Ui, fits: &dyn Fn(&str) -> bool) -> (Option<Picked>, Option<String>) {
        let (mut go, mut put) = (None, None);
        ui.label(RichText::new(self.t("Containers", "Контейнеры")).small().strong());
        let mut any = false;
        for c in self.book.chests.values() {
            let name = self.chest_called(&c.id);
            // By its loot too: which containers a preset fills.
            if !fits(&format!("{name} {} {} {}", c.id, c.like.edid, c.loot)) {
                continue;
            }
            any = true;
            let wrong = self.problems.iter().any(|p| p.error && p.chest.as_ref() == Some(&c.id));
            let on = self.world.chest() == Some(&c.id);
            let text = if wrong { RichText::new(&name).color(RED) } else { RichText::new(&name) };
            let Some(p) = self.book.points.get(&c.point) else {
                ui.horizontal(|ui| {
                    ui.label(text.weak());
                    if ui.push_id(("put chest", &c.id), |ui| ui.small_button(self.t("put", "поставить"))).inner.clicked() {
                        put = Some(c.id.clone());
                    }
                });
                continue;
            };
            let loot = if c.loot.trim().is_empty() { self.t("no loot preset", "без loot preset").to_string() } else { format!("loot preset: {}", c.loot) };
            if ui.push_id(("chest", &c.id), |ui| ui.selectable_label(on, text)).inner.on_hover_text(format!("{} ({})\n{loot}\n{} {}", self.world.view.name_of(&p.cell), p.cell, c.author, c.made)).clicked() {
                go = Some(Picked { point: c.point.clone(), chest: Some(c.id.clone()), ..Default::default() });
            }
        }
        if !any {
            ui.label(RichText::new(self.t("none", "нет")).weak().small());
        }
        (go, put)
    }

    /// The page with the container picked, and the camera at it.
    pub fn show_chest(&mut self, id: &str) {
        let Some(c) = self.book.chests.get(id) else { return };
        let p = Picked { point: c.point.clone(), chest: Some(id.to_string()), ..Default::default() };
        (self.world.on, self.world.begun, self.rules.on) = (true, true, false);
        self.world.tool = Tool::Pick;
        self.go_to(p);
    }

    /// Put what was picked in the game's data for a container; false: it is something else's.
    pub fn picked_chest(&mut self, to: For, e: &Entry) -> bool {
        let like = Record { edid: e.edid.clone(), plugin: e.plugin.clone(), form: e.form };
        match to {
            For::NewChest => {
                let Some((at, yaw)) = self.world.spot.take().filter(|_| self.world.on) else { return true };
                // Of many put one after another most have the same loot.
                let loot = self.world.loot.clone().filter(|l| rows::of(&self.book.rows, Sort::Loot).any(|(n, _)| n == l)).unwrap_or_default();
                let name = if e.name.trim().is_empty() { e.edid.clone() } else { e.name.trim().to_string() };
                self.add_chest(Chest { name, like, loot, ..Default::default() }, at, yaw);
            }
            For::ChestLike => {
                if let Some(c) = self.world.chest().cloned().and_then(|id| self.book.chests.get_mut(&id)) {
                    c.like = like;
                }
            }
            _ => return false,
        }
        true
    }

    /// One more container like `like`, where it was clicked.
    pub(super) fn add_chest(&mut self, like: Chest, at: Vec3, yaw: f32) {
        if self.book.chests.len() >= MOST {
            self.said = Some((false, format!("{MOST} {}", self.t("containers at most", "контейнеров самое большее"))));
            return;
        }
        let taken = |n: &str| self.book.chests.values().any(|c| c.name.eq_ignore_ascii_case(n));
        // "Crate 2" is followed by "Crate 3".
        let base = like.name.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
        let base = if base.is_empty() { like.name.as_str() } else { base };
        let name = std::iter::once(like.name.clone()).chain((2..).map(|n| format!("{base} {n}"))).find(|n| !taken(n)).expect("a number is free");
        let id = self.book.free_chest(&name);
        let Some(point) = self.add_point(&name, at, yaw) else { return };
        self.book.chests.insert(id.clone(), Chest { id: id.clone(), name, point: point.clone(), author: String::new(), made: String::new(), ..like });
        self.world.picked = Some(Picked { point, chest: Some(id), ..Default::default() });
    }

    /// The container `id`, which stands nowhere, is put where it was clicked.
    pub(super) fn put_chest(&mut self, id: &str, at: Vec3, yaw: f32) {
        let name = self.chest_called(id);
        let Some(point) = self.add_point(&name, at, yaw) else { return };
        if let Some(c) = self.book.chests.get_mut(id) {
            c.point.clone_from(&point);
            self.world.picked = Some(Picked { point, chest: Some(id.to_string()), ..Default::default() });
        }
    }

    /// The card of the container `id`, which stands at `p`.
    pub(super) fn chest_form(&mut self, ui: &mut egui::Ui, id: &str, p: &mut Point) {
        let Some(was) = self.book.chests.get(id).cloned() else { return };
        let mut c = was.clone();
        ui.label(RichText::new(self.t("Container", "Контейнер")).color(COLOUR).strong());
        ui.add_space(2.0);
        row(ui, self.t("Name", "Имя"), |ui| ui.add(egui::TextEdit::singleline(&mut c.name).id_salt(("chest name", id)).char_limit(60).desired_width(170.0)).on_hover_text(self.t("For you and the other authors: players see the name the game gives such a container", "Для тебя и других авторов: игроки видят то название, которое контейнеру дала игра")));
        if c.name != was.name && self.book.by_point(&p.id).count() == 1 {
            p.name.clone_from(&c.name);
        }
        let shown = self.game.as_ref().and_then(|g| g.container(&c.like.plugin, c.like.form)).map(|e| e.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| c.like.edid.clone());
        row(ui, self.t("Kind", "Вид"), |ui| {
            ui.label(shown).on_hover_text(format!("{} ({})", c.like.edid, c.like.plugin));
            let hint = self.t("The game's data is not read: set its folder in the settings", "Данные игры не прочитаны: укажи папку в настройках");
            if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("another", "другой")).small()).on_disabled_hover_text(hint).clicked() {
                self.window = Some(Window::Pick(Picker::new(For::ChestLike)));
            }
        });
        if let Some(why) = self.world.view.body_problem(&super::world::own_chest(&c.like.edid)) {
            ui.label(RichText::new(format!("{}: {why}", self.t("It is not shown", "Модель не показать"))).color(AMBER).small());
        }
        head(ui, self.t("Loot", "Лут"));
        let mut rule = None;
        row(ui, "Loot preset", |ui| {
            let none = self.t("none", "нет");
            let now = c.loot.trim().to_string();
            egui::ComboBox::from_id_salt(("chest loot", id)).width(150.0).selected_text(if now.is_empty() { none } else { &now }).show_ui(ui, |ui| {
                if ui.selectable_label(now.is_empty(), none).clicked() {
                    c.loot.clear();
                }
                for (n, _) in rows::of(&self.book.rows, Sort::Loot) {
                    if ui.selectable_label(n.eq_ignore_ascii_case(&now), n).clicked() {
                        c.loot.clone_from(n);
                    }
                }
            });
        });
        let known = rows::of(&self.book.rows, Sort::Loot).find(|(n, _)| n.eq_ignore_ascii_case(c.loot.trim())).map(|(n, _)| n.clone());
        ui.horizontal_wrapped(|ui| {
            if let Some(n) = &known {
                if ui.link(self.t("what is in it", "что в нём")).on_hover_text(self.t("The preset on the page Server", "Открыть preset на странице «Сервер»")).clicked() {
                    rule = Some(Some(n.clone()));
                }
            }
            if self.kept_there(Sort::Loot) && ui.link(self.t("+ new preset", "+ новый preset")).clicked() {
                rule = Some(None);
            }
        });
        if c.loot.trim().is_empty() {
            ui.label(RichText::new(self.t("With no preset it has what the game puts in such a container, once", "Без preset внутри то, что кладёт сама игра, и только один раз")).weak().small());
        } else {
            row(ui, self.t("Filled again", "Пополнение"), |ui| {
                ui.add(egui::DragValue::new(&mut c.refill).range(0..=REFILL_MAX).speed(1.0).suffix(self.t(" min", " мин"))).on_hover_text(self.t("Real minutes from the moment something was taken out. What is left in it, or was put in, goes then. 0: it is filled once", "Реальные минуты с момента, когда из него что-то взяли. Всё, что в нём осталось или что туда положили, при этом пропадает. 0: заполняется один раз"));
            });
            if c.refill == 0 {
                ui.label(RichText::new(self.t("It is filled once and never again", "Заполнится один раз и больше не пополнится")).color(AMBER).small());
            }
        }
        ui.add_space(4.0);
        if ui.button(self.t("+ One more like it", "+ Ещё такой же")).on_hover_text(self.t("Click where it goes; with Shift several one after another", "Кликни, куда поставить; с Shift несколько подряд")).clicked() {
            self.world.tool = Tool::SameChest(id.to_string());
        }
        if let Some(None) = rule {
            c.loot = self.new_rule(Sort::Loot).1;
            rule = Some(Some(c.loot.clone()));
        }
        if c.loot != was.loot {
            self.world.loot = Some(c.loot.clone());
        }
        if c != was {
            self.book.chests.insert(id.to_string(), c);
        }
        if let Some(Some(n)) = rule {
            self.show_rule(&(Sort::Loot, n));
            self.world.settle();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_quests::data::What;
    use nvf_quests::rows::Row;

    fn entry(edid: &str, name: &str, form: u32) -> Entry {
        Entry { what: What::Container, sig: *b"CONT", edid: edid.into(), name: name.into(), plugin: "FalloutNV.esm".into(), form, placed: false }
    }

    #[test]
    fn a_container_is_put_given_its_loot_named_and_taken_away() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-chest-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::new(dir.clone());
        a.settings.author = "Anna".into();
        (a.world.on, a.world.view.cell) = (true, "Yard".into());
        for n in ["food", "ammo"] {
            a.book.rows.insert((Sort::Loot, n.into()), Row::with(&[("items", &["Stimpak 1"])]));
        }
        // Clicked, then chosen in the search.
        a.world.spot = Some((Vec3::new(5.0, 0.0, 0.0), 90.0));
        a.picked(For::NewChest, &entry("FakeCrate", "Crate", 9));
        let first = a.world.picked.clone().unwrap();
        let id = first.chest.clone().unwrap();
        assert_eq!((id.as_str(), a.book.points[&first.point].x, a.book.chests[&id].loot.as_str()), ("crate", 5.0, ""));
        // The next one has the preset last chosen; one more like it is a copy with a number.
        a.book.chests.get_mut(&id).unwrap().loot = "food".into();
        a.world.loot = Some("food".into());
        a.world.spot = Some((Vec3::new(6.0, 0.0, 0.0), 0.0));
        a.picked(For::NewChest, &entry("FakeSafe", "", 10));
        assert_eq!((a.book.chests["fakesafe"].loot.as_str(), a.book.chests["fakesafe"].name.as_str()), ("food", "FakeSafe"));
        let like = a.book.chests[&id].clone();
        a.add_chest(like.clone(), Vec3::new(7.0, 0.0, 0.0), 0.0);
        a.add_chest(a.book.chests["crate_2"].clone(), Vec3::new(8.0, 0.0, 0.0), 0.0);
        assert_eq!((a.book.chests["crate_3"].name.as_str(), a.book.chests["crate_3"].loot.as_str(), a.book.points.len()), ("Crate 3", "food", 4));
        let own = a.own_here();
        assert!(own.len() == 4 && own.iter().all(|o| o.chest.is_some()), "a point of its own is no flag beside it");
        a.picked(For::ChestLike, &entry("FakeLocker", "Locker", 11));
        assert_eq!(a.book.chests["crate_3"].like.edid, "FakeLocker");
        // Its name is its id's with the first save, and its preset goes along when renamed.
        a.book.chests.get_mut("crate").unwrap().name = " Ящик у ворот ".into();
        a.book.rename_row(&(Sort::Loot, "food".into()), "meals");
        a.world.picked = Some(first);
        a.name_chests();
        let c = &a.book.chests["yaschik_u_vorot"];
        assert_eq!((c.name.as_str(), c.loot.as_str(), a.world.picked.as_ref().unwrap().chest.as_deref()), ("Ящик у ворот", "meals", Some("yaschik_u_vorot")));
        // It goes with its point.
        a.take_away();
        assert!(a.book.chests.len() == 3 && a.book.points.len() == 3 && a.world.picked.is_none());
        // Beside the editor there is no loot file to keep.
        a.book.rows.clear();
        a.save();
        assert!(a.said.as_ref().unwrap().0, "{:?} {:?}", a.said, a.problems);
        assert_eq!(a.folder.kept.chests["crate_2"].author, "Anna");
        assert!(dir.join("quests-editor/chests/crate_2.toml").is_file() && !a.changed());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_step_back_brings_a_container_back() {
        let mut a = App::new(std::env::temp_dir().join(format!("nvf-editor-chest-step-{}", std::process::id())));
        a.world.view.cell = "Yard".into();
        a.add_chest(Chest { name: "Crate".into(), ..Default::default() }, Vec3::ZERO, 0.0);
        a.world.past.push(a.state());
        a.world.calm = Some(Default::default());
        a.take_away();
        assert!(a.book.chests.is_empty());
        a.step(true);
        assert!(a.book.chests.contains_key("crate") && a.book.points.contains_key("crate"));
    }
}
