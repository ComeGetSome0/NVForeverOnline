//! The form of an NPC of the editor's own (docs/design/online-server.md §26.269): whom it
//! looks like, what it wears and carries, where it stands, how it takes an attack, and what
//! it says.

use crate::app::{App, AMBER, RED};
use crate::form::{game_words, head, line, row};
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, RichText};
use nvf_quests::data::Entry;
use nvf_quests::graph::Step;
use nvf_quests::items::own;
use nvf_quests::model::{own_key, Body, Carried, Lang, Npc, Record, CARRIED_MAX, HEALTH_MAX, LEVEL_MAX, ROUTE_MAX};

/// How far one walks about that was only told to [design]: a camp's width.
const WANDER: i64 = 300;
/// How long one stands at each point of a route that was only told to [design], seconds.
pub const WAIT: i64 = 10;

/// What it does at its place.
#[derive(Debug, Clone, Copy, PartialEq)]
enum There {
    Stands,
    Walks,
    Patrols,
}

fn does(b: &Body) -> There {
    match (b.route.is_empty(), b.wander > 0) {
        (false, _) => There::Patrols,
        (_, true) => There::Walks,
        _ => There::Stands,
    }
}

fn record(e: &Entry) -> Record {
    Record { edid: e.edid.clone(), plugin: e.plugin.clone(), form: e.form }
}

impl App {
    /// The own NPC on the screen, when it is one and not a quest.
    pub fn shown_npc(&self) -> Option<String> {
        self.npc.clone().filter(|k| self.book.npcs.get(k).is_some_and(Npc::own))
    }

    pub fn npc_form(&mut self, ui: &mut egui::Ui, key: &str) {
        let Some(was) = self.book.npcs.get(key).cloned() else { return };
        let mut n = was.clone();
        let mut b = n.body.clone().unwrap_or_default();
        egui::ScrollArea::vertical().id_salt(("npc form", key)).auto_shrink([false, false]).show(ui, |ui| {
            ui.push_id(key, |ui| {
                self.looks(ui, &mut n, &mut b);
                self.strength(ui, &mut b);
                self.carries(ui, &mut b);
                self.stands(ui, &mut b);
                head(ui, self.t("Dialogue", "Диалог"));
                self.says(ui, &mut n, key);
                self.jobs(ui, key);
            });
            ui.add_space(20.0);
        });
        n.body = Some(b);
        // A pick from the game's data goes into the book itself.
        if n != was && self.book.npcs.get(key) == Some(&was) {
            self.book.npcs.insert(key.into(), n);
        }
    }

    fn looks(&mut self, ui: &mut egui::Ui, n: &mut Npc, b: &mut Body) {
        let lang = self.text_lang;
        ui.add_space(4.0);
        row(ui, self.t("Name", "Имя"), |ui| line(ui, &mut n.name, lang, 420.0));
        row(ui, "id", |ui| ui.label(RichText::new(&n.npc).monospace()).on_hover_text(self.t("The Editor ID of its record: until the first save it follows the name", "Editor ID его записи: до первого сохранения идёт за именем")));
        row(ui, self.t("Looks like", "Похож на"), |ui| {
            let name = self.game.as_ref().and_then(|g| g.npc(&b.like.plugin, b.like.form)).map(|e| e.name.clone()).filter(|n| !n.is_empty());
            ui.label(match (b.like.edid.as_str(), name) {
                ("", _) => self.t("nobody yet", "не выбран").to_string(),
                (e, Some(name)) => format!("{name} ({e})"),
                (e, None) => e.to_string(),
            });
            self.find(ui, self.t("Choose…", "Выбрать…"), For::Like);
        });
        row(ui, "", |ui| ui.label(RichText::new(self.t("Race, sex, face, hair, voice and skills are taken from this NPC", "Раса, пол, лицо, причёска, голос и навыки берутся у этого NPC")).weak().small()));
    }

    fn find(&mut self, ui: &mut egui::Ui, text: &str, to: For) {
        let hint = self.t("The game's data is not read: set its folder in the settings", "Данные игры не прочитаны: укажи папку в настройках");
        if ui.add_enabled(self.game.is_some(), egui::Button::new(text)).on_disabled_hover_text(hint).clicked() {
            self.window = Some(Window::Pick(Picker::new(to)));
        }
    }

    /// Its level and health: the look's, or its own.
    fn strength(&self, ui: &mut egui::Ui, b: &mut Body) {
        for (name, v, first, most, about) in [
            (self.t("Level", "Уровень"), &mut b.level, 10, LEVEL_MAX, ""),
            (self.t("Health", "Здоровье"), &mut b.health, 200, HEALTH_MAX, self.t("Exactly so much: the server's npc-health does not change it", "Ровно столько: npc-health сервера его не меняет")),
        ] {
            row(ui, name, |ui| {
                let mut own = *v > 0;
                ui.selectable_value(&mut own, false, self.t("as the look's", "как у образца"));
                ui.selectable_value(&mut own, true, self.t("its own", "задать"));
                match (own, *v > 0) {
                    (true, false) => *v = first,
                    (false, _) => *v = 0,
                    _ => {}
                }
                if own {
                    let r = ui.add(egui::DragValue::new(v).range(1..=most));
                    if !about.is_empty() {
                        r.on_hover_text(about);
                    }
                }
            });
        }
    }

    fn carries(&mut self, ui: &mut egui::Ui, b: &mut Body) {
        head(ui, self.t("Clothes, weapon, things", "Одежда, оружие, вещи"));
        let mut out = None;
        for (i, c) in b.items.iter_mut().enumerate() {
            row(ui, "", |ui| {
                ui.push_id(i, |ui| {
                    ui.add(egui::DragValue::new(&mut c.count).range(1..=9999));
                    if ui.button("x").clicked() {
                        out = Some(i);
                    }
                    let name = self.game.as_ref().and_then(|g| g.carried(c)).map(|e| e.name.as_str()).unwrap_or_default();
                    ui.label(name);
                    ui.label(RichText::new(&c.edid).weak());
                });
            });
        }
        if let Some(i) = out {
            b.items.remove(i);
        }
        row(ui, "", |ui| {
            if b.items.len() < CARRIED_MAX {
                self.find(ui, self.t("+ Clothes…", "+ Одежда…"), For::Wear);
                self.find(ui, self.t("+ Weapon…", "+ Оружие…"), For::Arm);
                self.find(ui, self.t("+ Other…", "+ Другое…"), For::Carry);
            }
        });
        let about = if b.items.is_empty() {
            self.t("Empty: it is dressed and armed as the NPC it looks like", "Пусто: одет и вооружён так же, как тот, на кого похож")
        } else {
            self.t("It has only these. It puts on the best of its clothes, and fires without ammunition", "У него будет только это. Надевает лучшее из своего, патроны для стрельбы не нужны")
        };
        row(ui, "", |ui| ui.label(RichText::new(about).weak().small()));
    }

    fn stands(&mut self, ui: &mut egui::Ui, b: &mut Body) {
        head(ui, self.t("Place and manner", "Место и поведение"));
        self.point(ui, &mut b.point);
        row(ui, self.t("There it", "Там он"), |ui| {
            let was = does(b);
            let mut now = was;
            ui.selectable_value(&mut now, There::Stands, self.t("stands", "стоит"));
            ui.selectable_value(&mut now, There::Walks, self.t("walks about", "гуляет рядом"));
            ui.selectable_value(&mut now, There::Patrols, self.t("patrols", "патрулирует"));
            if now != was {
                // The route it had is there again when the choice is taken back.
                let kept = ui.scope_id().with("route");
                if was == There::Patrols {
                    ui.data_mut(|d| d.insert_temp(kept, std::mem::take(&mut b.route)));
                }
                b.wander = if now == There::Walks { WANDER } else { 0 };
                if now == There::Patrols {
                    b.route = ui.data(|d| d.get_temp(kept)).filter(|r: &Vec<String>| !r.is_empty()).unwrap_or_else(|| vec![String::new()]);
                    b.wait = if b.wait > 0 { b.wait } else { WAIT };
                } else {
                    b.wait = 0;
                }
            }
            if now == There::Walks {
                ui.label(self.t("no further than", "не дальше"));
                ui.add(egui::DragValue::new(&mut b.wander).range(64..=5000).speed(10.0)).on_hover_text(self.t("In the game's units: 100 is about a metre and a half", "В единицах игры: 100 это примерно полтора метра"));
            }
        });
        if does(b) == There::Patrols {
            self.route(ui, b);
        }
        row(ui, self.t("Attacked, it", "Если напали"), |ui| {
            ui.selectable_value(&mut b.coward, false, self.t("fights back", "отбивается"));
            ui.selectable_value(&mut b.coward, true, self.t("runs", "убегает"));
        });
        row(ui, "", |ui| {
            if ui.checkbox(&mut b.mortal, self.t("It can be killed", "Можно убить")).changed() && b.mortal && b.respawn == 0 {
                b.respawn = 600;
            }
            if b.mortal {
                let mut minutes = (b.respawn + 59) / 60;
                ui.label(self.t("and is back in", "и он вернётся через"));
                if ui.add(egui::DragValue::new(&mut minutes).range(1..=60 * 24 * 7).suffix(self.t(" min", " мин"))).changed() {
                    b.respawn = minutes * 60;
                }
            } else {
                ui.label(RichText::new(self.t("it falls and gets up again", "упадёт и поднимется снова")).weak());
            }
        });
        if b.mortal {
            row(ui, "", |ui| {
                ui.checkbox(&mut b.loot, self.t("Its things can be taken from its body", "С убитого можно забрать вещи")).on_hover_text(self.t("Each time it is killed: whoever waits for it gets them again and again", "Каждый раз, когда его убьют: кто дождётся его снова, снова их получит"));
            });
        } else {
            b.loot = false;
        }
    }

    /// The points it goes to after its own, in their order.
    fn route(&self, ui: &mut egui::Ui, b: &mut Body) {
        let (mut out, mut up) = (None, None);
        for (i, p) in b.route.iter_mut().enumerate() {
            let name = if i == 0 { self.t("then goes to", "потом идёт к") } else { "" };
            row(ui, name, |ui| {
                self.point_list(ui, ("route", i), p);
                if ui.add_enabled(i > 0, egui::Button::new("^")).on_hover_text(self.t("earlier", "раньше")).clicked() {
                    up = Some(i);
                }
                if ui.button("x").clicked() {
                    out = Some(i);
                }
            });
        }
        if let Some(i) = up {
            b.route.swap(i - 1, i);
        }
        if let Some(i) = out {
            b.route.remove(i);
        }
        row(ui, "", |ui| {
            if ui.add_enabled(b.route.len() < ROUTE_MAX, egui::Button::new(self.t("+ Point of the route", "+ Точка маршрута"))).clicked() {
                b.route.push(String::new());
            }
            ui.label(self.t("stands at each", "стоит на каждой"));
            ui.add(egui::DragValue::new(&mut b.wait).range(0..=3600).suffix(self.t(" s", " с")));
        });
        let about = self.t("From the last it goes back to the first. On the World tab the route is put by clicks: pick the NPC and press + Patrol", "От последней он возвращается к первой. На вкладке «Мир» маршрут ставится кликами: выбери NPC и нажми «+ Патруль»");
        row(ui, "", |ui| ui.label(RichText::new(about).weak().small()));
    }

    /// The quests it is in, and a new talk with it.
    fn jobs(&mut self, ui: &mut egui::Ui, key: &str) {
        head(ui, self.t("Its quests and dialogues", "Его квесты и диалоги"));
        let of: Vec<(String, String)> = self.with(key);
        if of.is_empty() {
            ui.label(RichText::new(self.t("None yet: it greets, and that is all", "Пока нет: он только здоровается")).color(AMBER));
        }
        for (id, name) in of {
            if ui.link(format!("{name} ({id})")).clicked() {
                self.selected = Some(id);
                (self.npc, self.item) = (None, None);
            }
        }
        ui.horizontal(|ui| {
            for (quest, text) in [(false, self.t("+ Dialogue", "+ Диалог")), (true, self.t("+ Quest of steps", "+ Квест из шагов"))] {
                if ui.button(text).clicked() {
                    self.add_diagram(quest);
                    if let Some(q) = self.selected.as_ref().and_then(|id| self.book.quests.get_mut(id)) {
                        q.nodes.iter_mut().filter(|n| n.kind == Step::Talk).for_each(|n| n.npc = key.into());
                    }
                }
            }
        });
    }

    /// The quests with the NPC `key`: each id and name.
    pub fn with(&self, key: &str) -> Vec<(String, String)> {
        self.book.quests.values().filter(|q| q.people().any(|p| p == key)).map(|q| (q.id.clone(), q.name.shown(self.text_lang).to_string())).collect()
    }

    /// The own NPCs in the list on the left; the one chosen.
    pub fn npc_list(&self, ui: &mut egui::Ui, find: &str) -> Option<String> {
        let lang = self.text_lang;
        let mut rows: Vec<&Npc> = self.book.npcs.values().filter(|n| n.own() && (find.is_empty() || [&n.key, &n.name.en, &n.name.ru].iter().any(|t| t.to_lowercase().contains(find)))).collect();
        if rows.is_empty() {
            return None;
        }
        rows.sort_by_key(|n| n.name.shown(lang).to_lowercase());
        let mut pick = None;
        ui.add_space(4.0);
        ui.label(RichText::new(self.t("own NPCs", "свои NPC")).small().strong());
        for n in rows {
            let name = match n.name.shown(lang) {
                "" => n.key.as_str(),
                t => t,
            };
            let kept = self.folder.kept.npcs.get(&n.key) == Some(n);
            let mut text = RichText::new(format!("{name}{}", if kept { "" } else { " *" }));
            if self.problems.iter().any(|p| p.error && p.npc.as_ref() == Some(&n.key)) {
                text = text.color(RED);
            }
            if ui.push_id(("own npc", &n.key), |ui| ui.selectable_label(self.item.is_none() && self.npc.as_ref() == Some(&n.key), text)).inner.on_hover_text(&n.npc).clicked() {
                pick = Some(n.key.clone());
            }
        }
        pick
    }

    /// A copy of the own NPC `key`, on the screen.
    pub fn copy_npc(&mut self, key: &str) {
        let Some(old) = self.book.npcs.get(key).cloned() else { return };
        let Some(body) = old.body else { return };
        let mut name = old.name;
        for w in [&mut name.en, &mut name.ru].into_iter().filter(|w| !w.is_empty()) {
            w.push_str(" (2)");
        }
        let new = self.book.new_npc(body.like.clone(), name);
        let n = self.book.npcs.get_mut(&new).expect("made above");
        // It stands somewhere else: two in one place would be in each other.
        n.body = Some(Body { point: String::new(), route: Vec::new(), wait: 0, ..body });
        (n.greeting, n.status_say, n.status_answer) = (old.greeting, old.status_say, old.status_answer);
        (self.npc, self.item) = (Some(new), None);
    }

    /// Own NPCs that are in no file yet are called by their names: it is kept for good.
    pub fn name_npcs(&mut self) {
        let new: Vec<(String, String)> = self.book.npcs.values().filter(|n| n.own() && !self.folder.kept.npcs.contains_key(&n.key)).map(|n| (n.key.clone(), own_key(n.name.shown(Lang::En)))).collect();
        for (key, to) in new {
            // It has the name already, or the next one like it.
            if key == to || key.strip_prefix(&to).and_then(|n| n.strip_prefix('_')).is_some_and(|n| n.bytes().all(|c| c.is_ascii_digit())) {
                continue;
            }
            let made = self.book.rename_npc(&key, &to);
            if self.npc.as_ref() == Some(&key) {
                self.npc = Some(made);
            }
        }
    }

    /// Put what was picked for an own NPC where it was asked for; false: it is a quest's.
    pub fn picked_npc(&mut self, to: For, e: &Entry) -> bool {
        if to == For::NewNpc {
            let key = self.book.new_npc(record(e), game_words(&e.name));
            (self.npc, self.item) = (Some(key.clone()), None);
            self.stands_there(&key);
            return true;
        }
        if !matches!(to, For::Like | For::Wear | For::Arm | For::Carry) {
            return false;
        }
        let key = self.shown_npc().unwrap_or_default();
        // The authors' own items have no number here: each is known by its Editor ID.
        let own = own(&e.edid).is_some();
        if let Some(b) = self.book.npcs.get_mut(&key).and_then(|n| n.body.as_mut()) {
            if to == For::Like {
                b.like = record(e);
            } else if let Some(there) = b.items.iter_mut().find(|i| i.form == e.form && (!own || i.edid.eq_ignore_ascii_case(&e.edid)) && i.plugin.eq_ignore_ascii_case(&e.plugin)) {
                there.count += 1;
            } else if b.items.len() < CARRIED_MAX {
                b.items.push(Carried { edid: e.edid.clone(), plugin: e.plugin.clone(), form: e.form, count: 1 });
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_quests::data::What;
    use nvf_quests::model::Words;

    #[test]
    fn an_npc_is_made_dressed_named_and_copied() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-npc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::new(dir.clone());
        let e = |what, edid: &str, name: &str, form| Entry { what, sig: *b"ARMO", edid: edid.into(), name: name.into(), plugin: "FalloutNV.esm".into(), form, placed: true };
        a.picked(For::NewNpc, &e(What::Npc, "GSEasyPete", "Easy Pete", 7));
        assert_eq!(a.shown_npc().as_deref(), Some("own_easy_pete"));
        for _ in 0..2 {
            a.picked(For::Wear, &e(What::Item, "Hat", "Hat", 8));
        }
        a.picked(For::Like, &e(What::Npc, "GSSunnySmiles", "Sunny", 9));
        let n = a.book.npcs.get_mut("own_easy_pete").unwrap();
        let b = n.body.as_ref().unwrap();
        assert_eq!((b.like.form, b.items.len(), b.items[0].count), (9, 1, 2));
        // It takes its name's id as it is saved, in its quests too, and keeps it from then on.
        n.name = Words::new("", "Иван");
        a.add_diagram(false);
        assert_eq!(a.shown_npc(), None, "the diagram is on the screen");
        let id = a.selected.clone().unwrap();
        let q = a.book.quests.get_mut(&id).unwrap();
        q.nodes[0].npc = "own_easy_pete".into();
        a.npc = Some("own_easy_pete".into());
        a.save();
        assert!(a.said.as_ref().unwrap().0, "{:?} {:?}", a.said, a.problems);
        assert_eq!((a.shown_npc().as_deref(), a.with("own_ivan").len()), (Some("own_ivan"), 1));
        a.book.npcs.get_mut("own_ivan").unwrap().name.en = "Peter".into();
        a.save();
        assert!(a.folder.kept.npcs.contains_key("own_ivan"));
        // A copy is another one. One no quest has is kept, for it is made here.
        a.copy_npc("own_ivan");
        assert_eq!(a.shown_npc().as_deref(), Some("own_peter_2"));
        a.changed_form(&id, String::new(), None);
        a.save();
        assert_eq!(a.folder.kept.npcs.len(), 2, "{:?}", a.said);
        assert_eq!(a.folder.kept.npcs["own_peter_2"].npc, "MPE_own_peter_2");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
