//! The places of closed dungeons on the page «World» (docs/design/online-server.md §26.289):
//! their list, their card, and their spots put by the mouse. A spot is a point of the book, or
//! a marker a plugin has there already, found by its Editor ID.

use super::tab::{spot as stands_at, Picked, Tool};
use crate::app::{App, AMBER, RED};
use crate::form::{head, row};
use eframe::egui::{self, Color32, RichText};
use glam::Vec3;
use nvf_quests::points::MOST as POINTS;
use nvf_quests::sites::{self, spot, Site, Spot, DOORS_MAX, REF, SPAWNS_MAX};

/// What a spot of a place is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum At {
    Enter,
    Foe,
    /// Inside, where one leaves; and where one comes out.
    Leave,
    Out,
}

impl At {
    pub fn colour(self) -> Color32 {
        if self == At::Foe { Color32::from_rgb(240, 105, 90) } else { Color32::from_rgb(255, 165, 95) }
    }
}

/// The spots a place has one of.
const WAYS: [At; 3] = [At::Enter, At::Leave, At::Out];

fn way(s: &mut Site, at: At) -> &mut String {
    match at {
        At::Leave => &mut s.leave,
        At::Out => &mut s.exit,
        _ => &mut s.enter,
    }
}

/// What the card's buttons ask for, done once the card's fields are written.
enum Act {
    /// Look at the spot.
    Go(String),
    /// Put one by a click.
    Put(At),
    /// Take one away: the n-th of the enemies'.
    Away(At, usize),
    Seek,
    Quest(String),
    NewQuest,
    Delete,
    Close,
}

/// A plugin's markers in a cell, by the names the server's own dungeons have them under:
/// `<cell>Enter`, `<cell>Exit` (outside), `<cell>Spawn01…`, the doors `<cell>Exit01…` and the
/// containers `<cell>Loot01…`.
#[derive(Debug, Default, PartialEq)]
struct Found {
    enter: bool,
    exit: bool,
    spawns: Vec<String>,
    doors: Vec<String>,
    loot: bool,
}

/// `there`: whether the game has a reference of that name; None while it is not known yet,
/// which makes the whole answer wait.
fn find(cell: &str, mut there: impl FnMut(&str) -> Option<bool>) -> Option<Found> {
    let mut f = Found { enter: there(&format!("{cell}Enter"))?, exit: there(&format!("{cell}Exit"))?, loot: there(&format!("{cell}Loot01"))?, ..Default::default() };
    for (list, word, most) in [(&mut f.spawns, "Spawn", SPAWNS_MAX), (&mut f.doors, "Exit", DOORS_MAX)] {
        for n in 1..=most {
            let name = format!("{cell}{word}{n:02}");
            if !there(&name)? {
                break;
            }
            list.push(name);
        }
    }
    Some(f)
}

/// Put what was found in the place; what its author has already stays. How much is new.
fn take_found(s: &mut Site, f: Found) -> usize {
    let mut n = 0;
    for (is, at, word) in [(f.enter, At::Enter, "Enter"), (f.exit, At::Out, "Exit")] {
        let to = format!("{REF}{}{word}", s.cell);
        let slot = way(s, at);
        if is && slot.is_empty() {
            *slot = to;
            n += 1;
        }
    }
    for name in f.spawns {
        let name = format!("{REF}{name}");
        if s.spawns.len() < SPAWNS_MAX && !s.spawns.contains(&name) {
            s.spawns.push(name);
            n += 1;
        }
    }
    for name in f.doors {
        if s.doors.len() < DOORS_MAX && !s.doors.contains(&name) {
            s.doors.push(name);
            n += 1;
        }
    }
    if f.loot && s.loot.is_empty() {
        s.loot = format!("{}Loot", s.cell);
        n += 1;
    }
    n
}

impl App {
    pub fn site_called(&self, id: &str) -> String {
        self.book.sites.get(id).map(|s| s.name.trim()).filter(|n| !n.is_empty()).unwrap_or(id).to_string()
    }

    fn way_name(&self, at: At) -> &'static str {
        match at {
            At::Enter => self.t("Entrance", "Вход"),
            At::Foe => self.t("Enemy", "Враг"),
            At::Leave => self.t("Way out inside", "Выход изнутри"),
            At::Out => self.t("Outside", "Точка снаружи"),
        }
    }

    pub(super) fn site_hint(&self, at: At) -> &'static str {
        match at {
            At::Enter => self.t("click where one comes in. Esc: never mind", "кликни, где вход. Esc: отмена"),
            At::Foe => self.t("click where enemies appear, with Shift several. Esc: never mind", "кликни, где появляются враги, с Shift несколько точек. Esc: отмена"),
            At::Leave => self.t("click where one leaves from inside. Esc: never mind", "кликни, откуда выходят изнутри. Esc: отмена"),
            At::Out => self.t("open the place outside on the left and click where they come out. Esc: never mind", "открой слева место снаружи и кликни, куда выпускать. Esc: отмена"),
        }
    }

    /// The places in the list on the left; the one chosen.
    pub(super) fn site_list(&self, ui: &mut egui::Ui, fits: &dyn Fn(&str) -> bool) -> Option<String> {
        let mut pick = None;
        ui.label(RichText::new(self.t("Dungeon places", "Места данжей")).small().strong());
        let mut any = false;
        for s in self.book.sites.values() {
            let name = self.site_called(&s.id);
            if !fits(&format!("{name} {} {}", s.id, s.cell)) {
                continue;
            }
            any = true;
            let wrong = self.problems.iter().any(|p| p.error && p.site.as_ref() == Some(&s.id));
            let text = RichText::new(name);
            let on = self.world.site.as_ref() == Some(&s.id);
            if ui.push_id(("site", &s.id), |ui| ui.selectable_label(on, if wrong { text.color(RED) } else { text })).inner.on_hover_text(format!("{} ({})\n{} {}", self.world.view.name_of(&s.cell), s.cell, s.author, s.made)).clicked() {
                pick = Some(s.id.clone());
            }
        }
        if !any {
            ui.label(RichText::new(self.t("none", "нет")).weak().small());
        }
        pick
    }

    /// The page with the card of the place, and the camera at its entrance.
    pub fn show_site(&mut self, id: &str) {
        let Some(s) = self.book.sites.get(id) else { return };
        let (enter, cell) = (s.enter.clone(), s.cell.clone());
        (self.world.on, self.world.begun, self.rules.on) = (true, true, false);
        (self.world.site, self.world.picked, self.world.about) = (Some(id.to_string()), None, None);
        self.world.tool = Tool::Pick;
        if !self.look_at_spot(&enter) {
            let place = self.world.view.places.iter().find(|p| p.cell.eq_ignore_ascii_case(&cell)).cloned();
            if let Some(p) = place {
                self.world.view.open(&p);
            }
        }
    }

    /// Take the camera to the spot, now or once it is found; false: there is none.
    fn look_at_spot(&mut self, text: &str) -> bool {
        match spot(text) {
            Some(Spot::Point(p)) => {
                let Some(p) = self.book.points.get(p) else { return false };
                self.world.view.look_at(&p.cell, stands_at(p));
                true
            }
            Some(Spot::Marker(r)) => {
                self.world.marker = Some(r.to_string());
                true
            }
            None => false,
        }
    }

    /// The page, to make a place for the dungeon `quest`.
    pub fn site_for(&mut self, quest: &str) {
        (self.world.on, self.world.site, self.world.picked) = (true, None, None);
        self.world.tool = Tool::Site;
        self.world.site_for = Some(quest.to_string());
    }

    /// The place whose card is open may be gone; its markers and the camera's may be found by now.
    pub(super) fn sites_still_there(&mut self) {
        self.world.site = self.world.site.take().filter(|s| self.book.sites.contains_key(s));
        if let Some(r) = self.world.marker.take() {
            match self.world.view.stands(&r).map(|s| s.cloned()) {
                Some(Some((cell, at))) => self.world.view.look_at(&cell, Vec3::from(at)),
                Some(None) => self.said = Some((false, format!("{}: {r}", self.t("The game has no such marker", "В игре нет такого маркера")))),
                None => self.world.marker = Some(r),
            }
        }
        let Some(id) = self.world.seeks.take() else { return };
        let Some(mut s) = self.book.sites.get(&id).cloned() else { return };
        let cell = s.cell.clone();
        match find(&cell, |name| self.world.view.stands(name).map(|s| s.is_some())) {
            None => self.world.seeks = Some(id),
            Some(f) => {
                let n = take_found(&mut s, f);
                let text = match n {
                    0 => format!("{}: {cell}Enter, {cell}Spawn01, {cell}Exit01", self.t("No new markers there. They are looked for by such names", "Новых маркеров там нет. Искал по таким именам")),
                    _ => format!("{}: {n}", self.t("Taken from the plugin's markers", "Взято маркеров из плагина")),
                };
                self.said = Some((n > 0, text));
                self.book.sites.insert(id, s);
            }
        }
    }

    /// What the point is of the places, with what is written over it.
    pub(super) fn site_spots(&self, point: &str) -> Vec<(At, String)> {
        self.book.sites.values().flat_map(|s| self.spots_of(s, |t| t == point)).collect()
    }

    fn spots_of(&self, s: &Site, is: impl Fn(&str) -> bool) -> Vec<(At, String)> {
        let mut out: Vec<(At, String)> = [(At::Enter, &s.enter), (At::Leave, &s.leave), (At::Out, &s.exit)].into_iter().filter(|(_, t)| is(t)).map(|(at, _)| (at, self.way_name(at).to_string())).collect();
        out.extend(s.spawns.iter().enumerate().filter(|(_, t)| is(t)).map(|(i, _)| (At::Foe, format!("{} {}", self.way_name(At::Foe), i + 1))));
        // The one whose card is open needs no name.
        if self.world.site.as_ref() != Some(&s.id) {
            out.iter_mut().for_each(|(_, t)| *t = format!("{}: {t}", self.site_called(&s.id)));
        }
        out
    }

    /// The plugin's markers of the open place that are where the camera is.
    pub(super) fn site_markers(&mut self) -> Vec<(String, Vec3, Color32)> {
        let Some(s) = self.world.site.as_ref().and_then(|id| self.book.sites.get(id)).cloned() else { return Vec::new() };
        let mut names: Vec<&String> = [&s.enter, &s.leave, &s.exit].into_iter().chain(&s.spawns).filter(|t| t.starts_with(REF)).collect();
        names.sort();
        names.dedup();
        let here = self.world.view.cell.clone();
        let mut out = Vec::new();
        for t in names {
            let Some(Some((cell, at))) = self.world.view.stands(&t[REF.len()..]) else { continue };
            if cell.eq_ignore_ascii_case(&here) {
                let at = Vec3::from(*at);
                let what = self.spots_of(&s, |o| o == t);
                let colour = what.first().map_or(AMBER, |(w, _)| w.colour());
                out.push((what.into_iter().map(|(_, n)| n).collect::<Vec<_>>().join(", "), at, colour));
            }
        }
        out
    }

    /// A new place: the cell the view is in, entered where it was clicked.
    pub(super) fn add_site(&mut self, at: Vec3, yaw: f32) {
        let cell = self.world.view.cell.clone();
        if cell.is_empty() {
            return;
        }
        if cell.eq_ignore_ascii_case(sites::MOJAVE) {
            self.said = Some((false, self.t("The whole Mojave cannot be closed: open an interior, or a world of its own", "Всю Пустошь закрыть нельзя: открой interior или отдельный мир").to_string()));
            return;
        }
        if self.book.sites.len() >= sites::MOST {
            self.said = Some((false, format!("{} {}", sites::MOST, self.t("places at most", "мест самое большее"))));
            return;
        }
        let name = self.world.view.name_of(&cell).to_string();
        let name = std::iter::once(name.clone()).chain((2..).map(|n| format!("{name} {n}"))).find(|n| !self.book.sites.values().any(|s| s.name.eq_ignore_ascii_case(n))).expect("a number is free");
        let id = self.book.free_site(&name);
        let Some(enter) = self.add_point(&format!("{name}: {}", self.way_name(At::Enter)), at, yaw) else { return };
        self.book.sites.insert(id.clone(), Site { id: id.clone(), name, cell, enter, ..Default::default() });
        if let Some(d) = self.world.site_for.take().and_then(|q| self.book.quests.get_mut(&q)).and_then(|q| q.dungeon.as_mut()) {
            d.places.push(id.clone());
        }
        // Its card: the spots of the enemies come next.
        (self.world.site, self.world.picked) = (Some(id), None);
    }

    /// A spot of the place `id` where it was clicked; the one it had goes.
    pub(super) fn add_site_spot(&mut self, id: &str, what: At, at: Vec3, yaw: f32) {
        let Some(s) = self.book.sites.get(id) else { return };
        let (name, inside, spawns) = (self.site_called(id), s.cell.eq_ignore_ascii_case(&self.world.view.cell), s.spawns.len());
        if inside == (what == At::Out) {
            let text = if inside { self.t("This spot is outside: open another place on the left", "Эта точка снаружи: открой слева другое место") } else { self.t("This spot is inside the dungeon's place: open it on the left", "Эта точка внутри места данжа: открой его слева") };
            self.said = Some((false, text.to_string()));
            return;
        }
        if what == At::Foe && spawns >= SPAWNS_MAX {
            self.said = Some((false, format!("{SPAWNS_MAX} {}", self.t("spots of enemies at most", "точек врагов самое большее"))));
            return;
        }
        // The one that goes makes room for it.
        if what != At::Foe && self.book.points.len() < POINTS {
            self.site_away(id, what, 0);
        }
        let number = if what == At::Foe { format!(" {}", spawns + 1) } else { String::new() };
        let Some(point) = self.add_point(&format!("{name}: {}{number}", self.way_name(what)), at, yaw) else { return };
        if let Some(s) = self.book.sites.get_mut(id) {
            match what {
                At::Foe => s.spawns.push(point.clone()),
                _ => way(s, what).clone_from(&point),
            }
        }
        self.world.picked = Some(Picked::point(point));
    }

    /// Take a spot of the place away, and its point when nobody else goes by it.
    fn site_away(&mut self, id: &str, what: At, n: usize) {
        let Some(s) = self.book.sites.get_mut(id) else { return };
        let gone = match what {
            At::Foe if n < s.spawns.len() => s.spawns.remove(n),
            At::Foe => return,
            _ => std::mem::take(way(s, what)),
        };
        self.drop_unused(&gone);
    }

    pub(super) fn drop_unused(&mut self, point: &str) {
        if self.book.by_point(point).next().is_none() {
            self.book.points.remove(point);
        }
    }

    fn drop_site(&mut self, id: &str) {
        let used: Vec<String> = self.book.by_site(id).map(|q| self.quest_name(&q.id, None)).collect();
        if !used.is_empty() {
            self.said = Some((false, format!("{}: {}", self.t("A dungeon is in this place", "В этом месте идёт данж"), used.join(", "))));
            return;
        }
        let Some(s) = self.book.sites.remove(id) else { return };
        for p in s.points() {
            self.drop_unused(p);
        }
        self.world.site = None;
    }

    /// Whose spot the picked point is, and the way back to the card.
    pub(super) fn site_of_point(&mut self, ui: &mut egui::Ui, point: &str) {
        let Some(id) = self.book.sites.values().find(|s| s.points().any(|p| p == point)).map(|s| s.id.clone()) else { return };
        // From now on its card is the one behind.
        self.world.site = Some(id.clone());
        if ui.link(format!("< {}", self.site_called(&id))).on_hover_text(self.t("The place's card", "К карточке места")).clicked() {
            self.world.picked = None;
        }
        let what: Vec<String> = self.site_spots(point).into_iter().map(|(_, t)| t).collect();
        ui.label(RichText::new(what.join(", ")).strong());
        if self.book.sites.get(&id).is_some_and(|s| s.spawns.len() < SPAWNS_MAX) && ui.button(self.t("+ Enemy spot", "+ Точка врагов")).on_hover_text(self.site_hint(At::Foe)).clicked() {
            self.world.tool = Tool::Spot(id, At::Foe);
        }
    }

    /// The card of the place.
    pub(super) fn site_form(&mut self, ui: &mut egui::Ui, id: &str) {
        let Some(was) = self.book.sites.get(id).cloned() else { return };
        let mut s = was.clone();
        let mut act = None;
        egui::ScrollArea::vertical().id_salt(("site form", id)).auto_shrink([false, false]).show(ui, |ui| {
            ui.push_id(id, |ui| self.site_fields(ui, &mut s, &mut act));
        });
        if s != was {
            self.book.sites.insert(id.to_string(), s.clone());
        }
        match act {
            None => {}
            Some(Act::Go(t)) => {
                match spot(&t) {
                    Some(Spot::Point(p)) => self.go_to(Picked::point(p)),
                    _ => _ = self.look_at_spot(&t),
                }
            }
            Some(Act::Put(at)) => {
                self.world.tool = Tool::Spot(id.to_string(), at);
                // All but the one outside are in its cell.
                if at != At::Out && !self.world.view.cell.eq_ignore_ascii_case(&s.cell) {
                    self.show_site(id);
                    self.world.tool = Tool::Spot(id.to_string(), at);
                }
            }
            Some(Act::Away(at, n)) => self.site_away(id, at, n),
            Some(Act::Seek) => self.world.seeks = Some(id.to_string()),
            Some(Act::Quest(q)) => {
                (self.selected, self.npc, self.item, self.world.on) = (Some(q), None, None, false);
                self.world.settle();
            }
            Some(Act::NewQuest) => {
                self.world.on = false;
                self.world.settle();
                self.add_dungeon(Some(id));
            }
            Some(Act::Delete) => self.drop_site(id),
            Some(Act::Close) => self.world.site = None,
        }
    }

    fn site_fields(&mut self, ui: &mut egui::Ui, s: &mut Site, act: &mut Option<Act>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.t("A place for closed dungeons", "Место закрытого данжа")).color(At::Enter.colour()).strong());
            if ui.small_button("x").on_hover_text(self.t("Close the card", "Закрыть карточку")).clicked() {
                *act = Some(Act::Close);
            }
        });
        row(ui, self.t("Name", "Имя"), |ui| ui.add(egui::TextEdit::singleline(&mut s.name).char_limit(60).desired_width(170.0)));
        let v = &self.world.view;
        row(ui, "Cell", |ui| ui.label(v.name_of(&s.cell)).on_hover_text(&s.cell));
        if v.ready() && !v.knows(&s.cell) {
            ui.label(RichText::new(self.t("The game has no such place", "В игре нет такого места")).color(RED));
        } else if v.places.iter().any(|p| p.kind == super::Kind::World && p.cell.eq_ignore_ascii_case(&s.cell)) {
            ui.label(RichText::new(self.t("This is a whole world: while a dungeon is on, nobody else can be anywhere in it", "Это целый мир: пока идёт данж, никто другой не может быть нигде в нём")).color(AMBER).small());
        }
        head(ui, self.t("Spots", "Точки"));
        for at in WAYS {
            let now = way(s, at).clone();
            let (none, about) = match at {
                At::Leave => (self.t("at the entrance", "у входа"), self.t("Whoever comes up to it leaves. Its doors below are another way", "Кто к ней подойдёт, выйдет наружу. Второй способ: двери ниже")),
                At::Out => (self.t("where each took it", "где каждый его взял"), self.t("Where they come out", "Куда попадают на выходе")),
                _ => (self.t("none", "нет"), self.t("Where they come in", "Куда попадают на входе")),
            };
            row(ui, self.way_name(at), |ui| {
                if now.is_empty() {
                    let text = RichText::new(none);
                    ui.label(if at == At::Enter { text.color(RED) } else { text.weak() }).on_hover_text(about);
                } else if self.spot_link(ui, &now, None).on_hover_text(about).clicked() {
                    *act = Some(Act::Go(now.clone()));
                }
                if ui.small_button(if now.is_empty() { self.t("put", "поставить") } else { self.t("elsewhere", "в другом месте") }).clicked() {
                    *act = Some(Act::Put(at));
                }
                if at != At::Enter && !now.is_empty() && ui.small_button("x").clicked() {
                    *act = Some(Act::Away(at, 0));
                }
            });
        }
        ui.add_space(4.0);
        ui.label(format!("{}: {}", self.t("Spots where enemies appear", "Точек, где появляются враги"), s.spawns.len()));
        ui.horizontal_wrapped(|ui| {
            for (i, t) in s.spawns.iter().enumerate() {
                if self.spot_link(ui, t, Some(i + 1)).on_hover_text(t).clicked() {
                    *act = Some(Act::Go(t.clone()));
                }
                // A point is taken away as any other: picked, by Delete.
                if t.starts_with(REF) && ui.small_button("x").clicked() {
                    *act = Some(Act::Away(At::Foe, i));
                }
            }
            if ui.add_enabled(s.spawns.len() < SPAWNS_MAX, egui::Button::new(self.t("+ Enemy spot", "+ Точка врагов"))).on_hover_text(self.site_hint(At::Foe)).clicked() {
                *act = Some(Act::Put(At::Foe));
            }
        });
        let seeking = self.world.seeks.is_some();
        ui.horizontal(|ui| {
            let about = self.t("For a cell made in GECK with markers named after it: the entrance, the enemies, the doors and the containers", "Для cell из GECK, где маркеры названы по ней: вход, враги, двери и контейнеры");
            if ui.add_enabled(self.world.view.ready() && !seeking, egui::Button::new(self.t("Take the plugin's markers", "Взять маркеры из плагина"))).on_hover_text(format!("{about}\n{0}Enter, {0}Spawn01…, {0}Exit01…, {0}Loot01…", s.cell)).clicked() {
                *act = Some(Act::Seek);
            }
            if seeking {
                ui.spinner();
            }
        });
        head(ui, self.t("Doors and containers", "Двери и контейнеры"));
        let mut gone = None;
        for (i, d) in s.doors.iter_mut().enumerate() {
            row(ui, if i == 0 { self.t("Doors out", "Двери наружу") } else { "" }, |ui| {
                ui.add(egui::TextEdit::singleline(d).id_salt(("door", i)).hint_text("Editor ID").desired_width(130.0));
                if ui.small_button("x").clicked() {
                    gone = Some(i);
                }
            });
        }
        if let Some(i) = gone {
            s.doors.remove(i);
        }
        let about = self.t("The reference's Editor ID of a terminal that looks like a door: used, it lets one out", "Editor ID ссылки на терминал с видом двери: нажал E и вышел");
        if ui.add_enabled(s.doors.len() < DOORS_MAX, egui::Button::new(self.t("+ Door out", "+ Дверь наружу"))).on_hover_text(about).clicked() {
            s.doors.push(String::new());
        }
        row(ui, self.t("Containers", "Контейнеры"), |ui| {
            ui.add(egui::TextEdit::singleline(&mut s.loot).hint_text(self.t("all of the cell's", "все в этой cell")).desired_width(130.0)).on_hover_text(self.t("Which of them get the dungeon's loot: how their Editor IDs begin", "В какие класть лут данжа: начало их Editor ID"));
        });
        row(ui, self.t("Rests", "Отдых"), |ui| {
            let mut min = (s.rest + 59) / 60;
            if ui.add(egui::DragValue::new(&mut min).range(0..=24 * 60).suffix(self.t(" min", " мин"))).on_hover_text(self.t("So long nobody can be in it after a dungeon", "Столько времени после данжа сюда никого не пускают")).changed() {
                s.rest = min * 60;
            }
        });
        head(ui, self.t("Dungeons here", "Данжи в этом месте"));
        for q in self.book.by_site(&s.id) {
            if ui.link(self.quest_name(&q.id, None)).clicked() {
                *act = Some(Act::Quest(q.id.clone()));
            }
        }
        if ui.button(self.t("+ New dungeon here", "+ Новый данж здесь")).clicked() {
            *act = Some(Act::NewQuest);
        }
        ui.add_space(8.0);
        if ui.button(RichText::new(self.t("Delete the place", "Удалить место")).color(RED)).clicked() {
            *act = Some(Act::Delete);
        }
        if let Some(a) = &self.world.about {
            ui.add_space(8.0);
            ui.label(self.t("Clicked", "Кликнуто"));
            ui.label(RichText::new(a).monospace());
        }
    }

    /// A spot by its name, or as the n-th; red when there is no such.
    fn spot_link(&mut self, ui: &mut egui::Ui, text: &str, n: Option<usize>) -> egui::Response {
        let (name, lost) = match spot(text) {
            Some(Spot::Marker(r)) => (r.to_string(), self.world.view.stands(r) == Some(None)),
            Some(Spot::Point(p)) => (self.t("see it", "показать").to_string(), !self.book.points.contains_key(p)),
            None => return ui.label(""),
        };
        let text = RichText::new(n.map_or(name, |n| n.to_string()));
        ui.link(if lost { text.color(RED) } else { text })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> App {
        let mut a = App::new(std::env::temp_dir().join(format!("nvf-editor-{name}-{}", std::process::id())));
        a.world.view.cell = "Cellar".into();
        a
    }

    #[test]
    fn a_place_is_made_by_clicks_and_taken_away() {
        let mut a = app("site");
        a.add_dungeon(None);
        let quest = a.selected.clone().unwrap();
        a.site_for(&quest);
        let at = |x: f32| Vec3::new(x, 0.0, 0.0);
        a.add_site(at(0.0), 90.0);
        let id = a.world.site.clone().unwrap();
        assert_eq!(a.book.quests[&quest].dungeon.as_ref().unwrap().places, std::slice::from_ref(&id));
        a.add_site_spot(&id, At::Foe, at(1.0), 0.0);
        a.add_site_spot(&id, At::Foe, at(2.0), 0.0);
        // Outside is in another cell, and an enemy is not.
        a.add_site_spot(&id, At::Out, at(3.0), 0.0);
        a.world.view.cell = "Yard".into();
        a.add_site_spot(&id, At::Foe, at(3.0), 0.0);
        assert!(a.book.sites[&id].exit.is_empty() && a.book.points.len() == 3);
        a.add_site_spot(&id, At::Out, at(4.0), 0.0);
        a.add_site_spot(&id, At::Out, at(5.0), 0.0);
        let s = a.book.sites[&id].clone();
        assert_eq!((s.cell.as_str(), s.spawns.len(), a.book.points[&s.exit].x, a.book.points.len()), ("Cellar", 2, 5.0, 4), "the one before is gone");
        assert_eq!(a.site_spots(&s.spawns[1])[0].0, At::Foe);
        // The first of the enemies' goes by Delete, as a point does.
        a.world.picked = Some(Picked::point(&s.spawns[0]));
        a.take_away();
        assert_eq!((a.book.sites[&id].spawns.as_slice(), a.book.points.len()), (&s.spawns[1..], 3));
        a.drop_site(&id);
        assert!(a.book.sites.contains_key(&id), "a dungeon is there");
        a.book.quests.clear();
        a.drop_site(&id);
        assert!(a.book.sites.is_empty() && a.book.points.is_empty());
        a.world.view.cell = "wastelandnv".into();
        a.add_site(at(0.0), 0.0);
        assert!(a.book.sites.is_empty(), "nobody closes the Mojave");
    }

    #[test]
    fn a_new_place_is_named_and_kept_with_its_dungeon() {
        let dir = std::env::temp_dir().join(format!("nvf-editor-site-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut a = App::new(dir.clone());
        a.settings.author = "Anna".into();
        a.world.view.cell = "Cellar".into();
        a.add_dungeon(None);
        let quest = a.selected.clone().unwrap();
        a.site_for(&quest);
        a.add_site(Vec3::ZERO, 0.0);
        let id = a.world.site.clone().unwrap();
        a.add_site_spot(&id, At::Foe, Vec3::X, 0.0);
        let s = a.book.sites.get_mut(&id).unwrap();
        s.name = " Старый дом ".into();
        s.doors = vec![" CellarExit01".into(), String::new()];
        let q = a.book.quests.get_mut(&quest).unwrap();
        q.name = nvf_quests::model::Words::new("The cellar", "Подвал");
        q.dungeon.as_mut().unwrap().tiers[0].packs = vec![vec!["NVCrGecko".into()]];
        a.save();
        assert!(a.said.as_ref().unwrap().0, "{:?} {:?}", a.said, a.problems);
        let id = a.world.site.clone().unwrap();
        let s = &a.folder.kept.sites[&id];
        assert_eq!((id.as_str(), s.name.as_str(), s.author.as_str(), s.doors.as_slice()), ("staryy_dom", "Старый дом", "Anna", ["CellarExit01".to_string()].as_slice()));
        assert!(s.points().all(|p| a.folder.kept.points.contains_key(p)));
        assert_eq!(a.folder.kept.quests["the_cellar"].dungeon.as_ref().unwrap().places, [id]);
        assert!(!a.changed());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_plugin_s_markers_are_taken_by_their_names() {
        let there = ["WareEnter", "WareSpawn01", "WareSpawn02", "WareSpawn04", "WareExit01", "WareLoot01"];
        assert_eq!(find("Ware", |n| (n != "WareSpawn03").then(|| there.contains(&n))), None, "one is still looked for");
        let f = || find("Ware", |n| Some(there.contains(&n))).unwrap();
        let mut s = Site { cell: "Ware".into(), enter: "mine".into(), ..Default::default() };
        assert_eq!(take_found(&mut s, f()), 4);
        assert_eq!((s.enter.as_str(), s.exit.as_str(), s.loot.as_str()), ("mine", "", "WareLoot"));
        assert_eq!((s.spawns.as_slice(), s.doors.as_slice()), (["ref:WareSpawn01".to_string(), "ref:WareSpawn02".into()].as_slice(), ["WareExit01".to_string()].as_slice()));
        assert_eq!(take_found(&mut s, f()), 0, "once");
    }
}
