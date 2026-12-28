//! The form of a closed dungeon (docs/design/online-server.md §26.289): the places it is in,
//! how one gets there, how long it lasts and its difficulties. The places themselves are made
//! on the page «World» (`view/sites.rs`).

use crate::app::{App, AMBER, RED};
use crate::form::{head, line, row};
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, RichText};
use nvf_quests::dungeon::{Dungeon, Tier, FOES_MAX, LIMIT, PACKS_MAX, PLACES_MAX, TIERS_MAX};
use nvf_quests::model::{Kind, Quest};
use nvf_quests::rows::{self, Sort};
use nvf_quests::terms::GROUP_MAX;

/// Make a dungeon of the quest `q`: for a party or one alone, again an hour after the taking,
/// with `was` for what it had when it was one before.
pub fn begin(q: &mut Quest, was: Option<Dungeon>) {
    q.kind = Kind::Dungeon;
    let back = !q.giver.is_empty();
    q.dungeon = Some(was.unwrap_or_else(|| Dungeon { board: !back, ..Dungeon::new() }));
    if !q.terms.group {
        (q.terms.group, q.terms.group_min) = (true, 1);
    }
    if q.terms.cooldown == 0 {
        q.terms.cooldown = 3600;
    }
    q.set_back(back);
    q.settle();
}

/// The same with a list's place `i` taken out, if any.
fn out<T>(list: &mut Vec<T>, i: Option<usize>) {
    if let Some(i) = i {
        list.remove(i);
    }
}

impl App {
    /// A new dungeon in the place `site`, on the screen.
    pub fn add_dungeon(&mut self, site: Option<&str>) {
        self.add_quest(None);
        let Some(q) = self.selected.as_ref().and_then(|id| self.book.quests.get_mut(id)) else { return };
        begin(q, None);
        q.dungeon.iter_mut().for_each(|d| d.places.extend(site.map(str::to_string)));
        self.book.settle_forms();
    }

    /// Who gives it: an NPC in a talk, the notice board, or both.
    pub fn dungeon_ways(&mut self, ui: &mut egui::Ui, q: &mut Quest) {
        self.who(ui, self.t("An NPC gives it", "Даёт NPC"), &mut q.giver, For::Giver);
        if !q.giver.is_empty() {
            row(ui, "", |ui| {
                let mut back = !q.done.is_empty();
                let about = self.t("Otherwise the reward comes at once, as the last enemy falls", "Иначе награда приходит сразу, как только убит последний враг");
                if ui.checkbox(&mut back, self.t("The reward is at the NPC's, after coming back", "За наградой вернуться к этому NPC")).on_hover_text(about).changed() {
                    q.set_back(back);
                }
                if ui.button(self.t("No NPC", "Без NPC")).clicked() {
                    q.giver.clear();
                    if let Some(d) = &mut q.dungeon {
                        d.board = true;
                    }
                }
            });
        }
        let Some(d) = &mut q.dungeon else { return };
        row(ui, self.t("Notice board", "Доска объявлений"), |ui| {
            ui.checkbox(&mut d.board, self.t("It is listed there under «Closed dungeons»", "Есть в списке «Закрытые данжи» на доске")).on_hover_text(self.t("Taken there it also holds the board for an hour, as all the board's work does", "Взятый с доски данж занимает и саму доску на час, как любое её задание"));
        });
        if q.giver.is_empty() && !d.board {
            row(ui, "", |ui| ui.label(RichText::new(self.t("Nobody can take it: choose an NPC or the board", "Взять данж негде: выбери NPC или доску")).color(AMBER)));
        }
    }

    /// Its places, its times and its difficulties.
    pub fn dungeon_form(&mut self, ui: &mut egui::Ui, id: &str, d: &mut Dungeon, party: bool) {
        self.dungeon_places(ui, id, d);
        head(ui, self.t("Clearing it", "Зачистка"));
        ui.label(RichText::new(self.t("Whoever takes it is moved inside at once and nobody else can come in. It is done when every enemy is dead.", "Кто взял данж, сразу попадает внутрь, и больше туда никто не войдёт. Данж пройден, когда убиты все враги.")).weak());
        let min = self.t(" min", " мин");
        let minutes = |ui: &mut egui::Ui, secs: &mut i64| {
            let mut n = (*secs + 59) / 60;
            let r = ui.add(egui::DragValue::new(&mut n).range(1..=LIMIT.end() / 60).suffix(min));
            if r.changed() {
                *secs = n * 60;
            }
            r
        };
        row(ui, self.t("Time for it", "Время на зачистку"), |ui| minutes(ui, &mut d.limit).on_hover_text(self.t("When it is over they are put out with no reward", "Когда оно вышло, всех выведет наружу без награды")));
        row(ui, self.t("Waits when empty", "Ждёт вышедших"), |ui| minutes(ui, &mut d.offline).on_hover_text(self.t("Nobody of them is inside for so long (left the game, or died): the dungeon is lost", "Если столько времени внутри никого нет (вышли из игры или погибли), данж проигран")));
        if party {
            row(ui, self.t("Go in at most", "Внутрь не больше"), |ui| {
                ui.add(egui::DragValue::new(&mut d.party).range(1..=GROUP_MAX));
                ui.label(self.t("players of the party", "игроков группы"));
            });
        }
        head(ui, self.t("Difficulties", "Сложности"));
        row(ui, "", |ui| ui.checkbox(&mut d.choose, self.t("The player chooses one", "Игрок выбирает сам")).on_hover_text(self.t("Otherwise it is the hardest one the player's level is enough for", "Иначе берётся самая трудная из тех, на которые хватает уровня")));
        let mut gone = None;
        for i in 0..d.tiers.len() {
            ui.add_space(4.0);
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.push_id(("tier", i), |ui| {
                    if self.tier(ui, i, &mut d.tiers[i]) {
                        gone = Some(i);
                    }
                });
            });
        }
        out(&mut d.tiers, gone);
        ui.add_space(4.0);
        if ui.add_enabled(d.tiers.len() < TIERS_MAX, egui::Button::new(self.t("+ Difficulty", "+ Сложность"))).on_hover_text(self.t("It begins as a copy of the last one", "Начинается как копия последней")).clicked() {
            let next = d.tiers.last().map(|t| Tier { level: t.level + 5, name: Default::default(), ..t.clone() });
            d.tiers.push(next.unwrap_or_default());
        }
    }

    fn dungeon_places(&mut self, ui: &mut egui::Ui, id: &str, d: &mut Dungeon) {
        head(ui, self.t("Places", "Места"));
        ui.label(RichText::new(self.t("With several of them a free one is taken.", "Если мест несколько, берётся свободное.")).weak());
        let sites: Vec<(String, String, String)> = self.book.sites.values().map(|s| (s.id.clone(), self.site_called(&s.id), self.world.view.name_of(&s.cell).to_string())).collect();
        let mut show = None;
        for (site, name, cell) in &sites {
            ui.horizontal(|ui| {
                let mut on = d.places.contains(site);
                let can = on || d.places.len() < PLACES_MAX;
                if ui.add_enabled(can, egui::Checkbox::new(&mut on, name)).changed() {
                    d.places.retain(|p| p != site);
                    if on {
                        d.places.push(site.clone());
                    }
                }
                if cell != name {
                    ui.label(RichText::new(cell).weak());
                }
                if ui.small_button(self.t("show", "показать")).clicked() {
                    show = Some(site.clone());
                }
            });
        }
        let lost: Vec<String> = d.places.iter().filter(|p| !self.book.sites.contains_key(*p)).cloned().collect();
        for p in lost {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{p}?")).color(RED));
                if ui.small_button("x").clicked() {
                    d.places.retain(|q| *q != p);
                }
            });
        }
        if ui.button(self.t("+ New place on the World tab", "+ Новое место на вкладке «Мир»")).on_hover_text(self.t("Open the interior there and click where one comes in", "Открой там нужный interior и кликни, где вход")).clicked() {
            self.site_for(id);
        } else if let Some(s) = show {
            self.show_site(&s);
        }
    }

    /// One difficulty; whether it is to go.
    fn tier(&mut self, ui: &mut egui::Ui, i: usize, t: &mut Tier) -> bool {
        let lang = self.text_lang;
        let mut gone = false;
        row(ui, self.t("Name", "Название"), |ui| {
            line(ui, &mut t.name, lang, 220.0);
            gone = ui.button("x").on_hover_text(self.t("Take this difficulty away", "Убрать эту сложность")).clicked();
        });
        row(ui, self.t("Level, at least", "Уровень не ниже"), |ui| {
            // The difficulties are kept by their levels: it counts once it is settled.
            let at = ui.scope_id().with("level");
            let mut level = ui.data(|d| d.get_temp(at)).unwrap_or(t.level);
            let r = ui.add(egui::DragValue::new(&mut level).range(0..=100));
            if r.dragged() || r.has_focus() {
                ui.data_mut(|d| d.insert_temp(at, level));
            } else {
                ui.data_mut(|d| d.remove::<i64>(at));
                t.level = level;
            }
        });
        row(ui, self.t("Enemies", "Врагов"), |ui| {
            ui.label(self.t("from", "от"));
            if ui.add(egui::DragValue::new(&mut t.min).range(1..=FOES_MAX)).changed() {
                t.max = t.max.max(t.min);
            }
            ui.label(self.t("to", "до"));
            if ui.add(egui::DragValue::new(&mut t.max).range(1..=FOES_MAX)).changed() {
                t.min = t.min.min(t.max);
            }
        });
        let several = t.packs.len() > 1;
        let mut pack_gone = None;
        for (k, pack) in t.packs.iter_mut().enumerate() {
            let label = if several { format!("{} {}", self.t("Group", "Группа"), k + 1) } else { self.t("Who they are", "Кто они").to_string() };
            row(ui, &label, |ui| {
                ui.push_id(("pack", k), |ui| {
                    ui.vertical(|ui| {
                        let mut who_gone = None;
                        for (n, who) in pack.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(who).id_salt(n).hint_text("Editor ID").desired_width(200.0));
                                if ui.button("x").clicked() {
                                    who_gone = Some(n);
                                }
                                if let Some(e) = self.game.as_ref().and_then(|g| g.find(who)) {
                                    ui.label(RichText::new(&e.name).weak());
                                }
                            });
                        }
                        out(pack, who_gone);
                        ui.horizontal(|ui| {
                            if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("+ Enemy from the game…", "+ Враг из игры…"))).clicked() {
                                self.window = Some(Window::Pick(Picker::new(For::Foe(i, k))));
                            }
                            if ui.button(self.t("+ By hand", "+ Вручную")).clicked() {
                                pack.push(String::new());
                            }
                            if several && ui.button(self.t("Remove the group", "Убрать группу")).clicked() {
                                pack_gone = Some(k);
                            }
                        });
                    });
                });
            });
        }
        out(&mut t.packs, pack_gone);
        row(ui, "", |ui| {
            let about = self.t("Each time one of the groups comes, by chance. Put those who fight each other in different ones", "Каждый раз выходит одна из групп, случайная. Тех, кто дерётся между собой, клади в разные");
            if ui.add_enabled(t.packs.len() < PACKS_MAX, egui::Button::new(self.t("+ Another group", "+ Другая группа"))).on_hover_text(about).clicked() {
                t.packs.push(Vec::new());
            }
        });
        row(ui, self.t("Reward: caps", "Награда: крышки"), |ui| {
            ui.add(egui::DragValue::new(&mut t.caps).range(0..=1_000_000));
            ui.label("XP");
            ui.add(egui::DragValue::new(&mut t.xp).range(0..=1_000_000));
        });
        row(ui, self.t("Loot in containers", "Лут в контейнерах"), |ui| {
            let about = self.t("A preset of the page Server, section Loot", "Пресет со страницы «Сервер», раздел «Лут»");
            if !self.kept_there(Sort::Loot) {
                ui.add(egui::TextEdit::singleline(&mut t.loot).hint_text(self.t("a loot preset", "пресет лута")).desired_width(200.0)).on_hover_text(about);
                return;
            }
            let none = self.t("as the game has it", "как в игре");
            let now = if t.loot.is_empty() { none } else { t.loot.as_str() }.to_string();
            egui::ComboBox::from_id_salt("loot")
                .width(200.0)
                .selected_text(now)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut t.loot, String::new(), none);
                    for (n, _) in rows::of(&self.book.rows, Sort::Loot) {
                        ui.selectable_value(&mut t.loot, n.clone(), n);
                    }
                })
                .response
                .on_hover_text(about);
        });
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_quests::data::{Entry, What};

    #[test]
    fn a_dungeon_is_begun_and_its_enemies_picked() {
        let mut a = App::new(std::env::temp_dir().join(format!("nvf-editor-dungeon-{}", std::process::id())));
        a.add_dungeon(Some("cellar"));
        let id = a.selected.clone().unwrap();
        let q = &a.book.quests[&id];
        let d = q.dungeon.as_ref().unwrap();
        assert_eq!((q.kind, d.places.as_slice(), d.board), (Kind::Dungeon, ["cellar".to_string()].as_slice(), true));
        assert_eq!((q.terms.group, q.terms.group_min, q.terms.cooldown), (true, 1, 3600));
        assert!(q.offer.is_empty() && q.done.is_empty(), "the board alone gives it");
        let gecko = Entry { what: What::Creature, sig: *b"CREA", edid: "NVCrGecko".into(), name: "Gecko".into(), plugin: "FalloutNV.esm".into(), form: 7, placed: true };
        for _ in 0..2 {
            a.picked(For::Foe(0, 0), &gecko);
        }
        // One that is gone meanwhile takes nobody.
        a.picked(For::Foe(3, 1), &gecko);
        assert_eq!(a.book.quests[&id].dungeon.as_ref().unwrap().tiers[0].packs, [["NVCrGecko"]]);
        // Picked, the NPC has a talk about it at once.
        a.picked(For::Giver, &Entry { what: What::Npc, edid: "GSEasyPete".into(), name: "Easy Pete".into(), form: 8, ..gecko });
        let q = &a.book.quests[&id];
        assert!(!q.giver.is_empty() && !q.offer.is_empty() && q.done.is_empty(), "{q:?}");
        // An NPC's: the reward is there, and what it was before is kept.
        let mut q = a.book.quests[&id].clone();
        let was = q.dungeon.clone();
        q.giver = "pete".into();
        begin(&mut q, was.clone());
        assert_eq!(q.dungeon, was);
        assert!(!q.offer.is_empty() && !q.done.is_empty());
    }
}
