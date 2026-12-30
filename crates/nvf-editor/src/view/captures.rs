//! The points the players' factions capture (docs/design/online-server.md §26.294): on the
//! page «World» each is put by clicks (its terminal, then its chest) with the zone as a ring
//! to drag, and its card is one here and on the page «Server». A part is a point of the book,
//! where the server itself puts a terminal or a chest, or what the game has there already.

use super::tab::{Own, Picked, Tool};
use super::{Kind, Thing, FLAG};
use crate::app::{App, AMBER, RED};
use crate::form::{head, row};
use crate::rules::yes;
use eframe::egui::{self, RichText};
use glam::Vec3;
use nvf_quests::model::{id_of, Lang};
use nvf_quests::rows::{self, Id, Row, Sort, PLACES, POINT};

/// A part of a capture that has a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Terminal,
    Chest,
    Zone,
    Map,
}

const PARTS: [Part; 4] = [Part::Terminal, Part::Chest, Part::Zone, Part::Map];

impl Part {
    fn key(self) -> &'static str {
        PLACES[PARTS.iter().position(|p| *p == self).unwrap_or(0)]
    }

    /// What of the game's it may be.
    fn kind(self) -> Option<&'static [u8; 4]> {
        match self {
            Part::Terminal => Some(b"TERM"),
            Part::Chest => Some(b"CONT"),
            _ => None,
        }
    }
}

/// What the server puts at a point (its captures.rs, `Part`): a terminal, whose screen looks a
/// quarter clockwise of its turn, the table under it, and a chest.
const TERMINAL: &str = "DefaultDeskTerminalUnlocked";
const TABLE: &str = "militarytable01";
const TABLE_TOP: f32 = 55.5;
const CHEST: &str = "LootSafeEmpty";

/// A zone's radius when a point names none (the server's zones.rs).
const RADIUS: f32 = 500.0;

/// Where a part is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stands<'a> {
    /// A point of the book.
    Point(&'a str),
    /// A reference of the game: its Editor ID or its number.
    Ref(&'a str),
    /// The whole cell (a zone).
    Cell(&'a str),
    /// `x y` of the map.
    Numbers,
}

/// Whether the capture's chest stands at the point `id`.
pub(super) fn chest_at(r: &Row, id: &str) -> bool {
    matches!(stands(r, Part::Chest), Some((Stands::Point(p), _)) if p == id)
}

/// Where the part is, as the row says, and a zone's radius there.
fn stands(r: &Row, part: Part) -> Option<(Stands<'_>, Option<f32>)> {
    let text = Some(r.text(part.key()).trim()).filter(|t| !t.is_empty())?;
    if let Some(cell) = text.strip_prefix("cell:") {
        return Some((Stands::Cell(cell.trim()), None));
    }
    if part == Part::Map && text.split_whitespace().all(|w| w.parse::<f32>().is_ok()) {
        return Some((Stands::Numbers, None));
    }
    let wide = |t: &str| t.trim().parse().ok().filter(|r: &f32| r.is_finite() && *r > 0.0);
    if let Some((p, rest)) = r.point_in(part.key()) {
        return Some((Stands::Point(p), (part == Part::Zone).then(|| wide(rest).unwrap_or(RADIUS))));
    }
    let (name, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    Some((Stands::Ref(name), wide(rest)))
}

/// The first word of the part's value: what it stands on, without a radius.
fn on(r: &Row, part: Part) -> &str {
    r.text(part.key()).split_whitespace().next().unwrap_or_default()
}

/// How wide the zone is, when it is round.
pub(super) fn wide(r: &Row) -> Option<f32> {
    stands(r, Part::Zone)?.1
}

/// Make the round zone so wide.
pub(super) fn widen(r: &mut Row, wide: f32) {
    let new = format!("{} {wide:.0}", on(r, Part::Zone));
    r.set(Part::Zone.key(), &new);
}

/// Give the part another place; a zone round the terminal goes with it.
fn put(r: &mut Row, part: Part, place: &str, wide: f32) {
    let was = on(r, Part::Terminal).to_string();
    match part {
        Part::Zone => {
            let wide = self::wide(r).unwrap_or(wide);
            r.set(part.key(), &format!("{place} {wide:.0}"));
        }
        _ => r.set(part.key(), place),
    }
    let zone = on(r, Part::Zone);
    if part == Part::Terminal && !place.is_empty() && (zone.is_empty() || zone == was) {
        let wide = self::wide(r).unwrap_or(wide);
        r.set(Part::Zone.key(), &format!("{place} {wide:.0}"));
    }
}

/// What the card's buttons ask for, done once the card's fields are written.
pub enum Act {
    Go(Part),
    /// Put it by a click, or take what the game has there.
    Put(Part),
    Take(Part),
    Away(Part),
    Loot(String),
}

impl App {
    fn part_name(&self, part: Part) -> &'static str {
        match part {
            Part::Terminal => self.t("Terminal", "Терминал"),
            Part::Chest => self.t("Chest", "Ящик"),
            Part::Zone => self.t("Zone", "Зона"),
            Part::Map => self.t("On the map", "На карте"),
        }
    }

    pub(super) fn capture_hint(&self, part: Part, take: bool) -> &'static str {
        match (part, take) {
            (Part::Terminal, false) => self.t("click where the terminal stands. Esc: never mind", "кликни, где стоит терминал. Esc: отмена"),
            (Part::Terminal, true) => self.t("click a terminal of the game. Esc: never mind", "кликни по терминалу игры. Esc: отмена"),
            (Part::Chest, false) => self.t("click where the chest stands. Esc: later", "кликни, где стоит ящик. Esc: потом"),
            (_, true) => self.t("click a container of the game. Esc: never mind", "кликни по контейнеру игры. Esc: отмена"),
            (Part::Zone, _) => self.t("click the middle of the zone. Esc: never mind", "кликни, где середина зоны. Esc: отмена"),
            (Part::Map, _) => self.t("open the Mojave on the left and click where the point is on the map. Esc: never mind", "открой слева Пустошь и кликни, где точка на карте. Esc: отмена"),
        }
    }

    pub(super) fn capture_called(&self, name: &str) -> String {
        let r = self.book.rows.get(&(Sort::Capture, name.to_string()));
        r.map(|r| r.text("title")).filter(|t| !t.is_empty()).unwrap_or(name).to_string()
    }

    /// The preset a new point gives: one made for such points, else any.
    pub fn capture_loot(&self) -> Option<String> {
        let all: Vec<&String> = rows::of(&self.book.rows, Sort::Loot).map(|(n, _)| n).collect();
        all.iter().find(|n| n.to_lowercase().starts_with("capture")).or_else(|| all.first()).map(|n| n.to_string())
    }

    /// What a new point has before its places are chosen.
    pub fn new_capture(&self, title: &str) -> Row {
        let mut r = Row::with(&[("title", &[title]), ("table", &["on"]), ("players", &["5"]), ("minutes", &["15"]), ("hold-minutes", &["60"])]);
        r.set("loot", &self.capture_loot().unwrap_or_default());
        r
    }

    /// The radius of a new zone: a room is small, a camp is not.
    fn new_radius(&self) -> f32 {
        if self.world.view.inside { 800.0 } else { 1500.0 }
    }

    /// A part put where the view was clicked, `on` a thing of that Editor ID; no name: a new
    /// capture, begun by its terminal. The capture's name.
    pub(super) fn put_part(&mut self, name: Option<&str>, part: Part, at: Vec3, yaw: f32, on: Option<&str>) -> Option<String> {
        let place = self.world.view.name_of(&self.world.view.cell).to_string();
        let title = match name {
            Some(n) => self.capture_called(n),
            None => (1..).map(|n| if n == 1 { place.clone() } else { format!("{place} {n}") }).find(|t| !rows::of(&self.book.rows, Sort::Capture).any(|(_, r)| r.text("title").eq_ignore_ascii_case(t)))?,
        };
        let point = self.add_point(&format!("{title}: {}", self.part_name(part)), at, yaw)?;
        let name = match name {
            Some(n) => n.to_string(),
            None => {
                let name = self.book.free_row(Sort::Capture, &id_of(&title).replace('_', "-"));
                self.book.rows.insert((Sort::Capture, name.clone()), self.new_capture(&title));
                name
            }
        };
        if part == Part::Terminal {
            // One put on a desk of the game needs no table.
            let desk = on.is_some_and(|o| ["table", "desk", "counter"].iter().any(|w| o.to_lowercase().contains(w)));
            if let Some(r) = self.book.rows.get_mut(&(Sort::Capture, name.clone())) {
                r.set("table", if desk { "off" } else { "on" });
            }
        }
        self.place_part(&name, part, &format!("{POINT}{point}"));
        self.world.picked = Some(Picked { point, npc: None, chest: None, row: Some((Sort::Capture, name.clone())) });
        Some(name)
    }

    /// The part is what of the game's was clicked.
    pub(super) fn take_part(&mut self, name: &str, part: Part, thing: Option<&Thing>) -> bool {
        let Some(t) = thing.filter(|t| Some(&t.sig) == part.kind()) else {
            let what = if part == Part::Terminal { self.t("That is no terminal", "Это не терминал") } else { self.t("That is no container", "Это не контейнер") };
            self.said = Some((false, what.to_string()));
            return false;
        };
        // The numbers of the game's own file are the same in every load order.
        let Some(place) = t.name.clone().or_else(|| (t.reference >> 24 == 0).then(|| format!("0x{:08X}", t.reference))) else {
            self.said = Some((false, self.t("It has no Editor ID: give it one in GECK, or put one here", "У неё нет Editor ID: дай его в GECK или поставь здесь свой").to_string()));
            return false;
        };
        self.place_part(name, part, &place);
        true
    }

    /// Give the part its place; the point it had goes when nobody else goes by it.
    fn place_part(&mut self, name: &str, part: Part, place: &str) {
        let wide = self.new_radius();
        let Some(r) = self.book.rows.get_mut(&(Sort::Capture, name.to_string())) else { return };
        let was: Vec<String> = r.points().map(str::to_string).collect();
        put(r, part, place, wide);
        for p in was {
            self.drop_unused(&p);
        }
    }

    /// Take away the part at the point: with the terminal the whole capture goes, a zone goes
    /// back round the terminal.
    pub(super) fn capture_away(&mut self, id: &Id, point: &str) {
        let Some(r) = self.book.rows.get(id) else { return };
        let of: Vec<Part> = PARTS.into_iter().filter(|p| !point.is_empty() && matches!(stands(r, *p), Some((Stands::Point(at), _)) if at == point)).collect();
        if of.is_empty() || of.contains(&Part::Terminal) {
            self.drop_capture(id);
        } else {
            for p in of {
                self.clear_part(&id.1, p);
            }
        }
    }

    fn clear_part(&mut self, name: &str, part: Part) {
        let terminal = self.book.rows.get(&(Sort::Capture, name.to_string())).map(|r| on(r, Part::Terminal).to_string()).unwrap_or_default();
        self.place_part(name, part, if part == Part::Zone { &terminal } else { "" });
    }

    /// The capture and its points.
    pub fn drop_capture(&mut self, id: &Id) {
        let Some(r) = self.book.rows.remove(id) else { return };
        for p in r.points() {
            self.drop_unused(p);
        }
    }

    /// Its terminal as what is picked.
    pub(super) fn capture_picked(&self, id: &Id) -> Picked {
        let point = self.book.rows.get(id).and_then(|r| r.point_in(Part::Terminal.key())).map(|p| p.0.to_string());
        Picked { point: point.unwrap_or_default(), npc: None, chest: None, row: Some(id.clone()) }
    }

    /// The reference of the game the ring of its zone is round, or its terminal.
    pub(super) fn capture_reference(r: &Row) -> Option<&str> {
        [Part::Zone, Part::Terminal].into_iter().find_map(|p| match stands(r, p)?.0 {
            Stands::Ref(name) => Some(name),
            _ => None,
        })
    }

    /// The parts of the captures that are where the camera is.
    pub(super) fn captures_here(&mut self) -> Vec<Own> {
        let all: Vec<(String, Row)> = rows::of(&self.book.rows, Sort::Capture).map(|(n, r)| (n.clone(), r.clone())).collect();
        let here = self.world.view.cell.clone();
        let mut out = Vec::new();
        for (name, r) in all {
            let id = (Sort::Capture, name);
            let open = self.world.picked.as_ref().and_then(|p| p.row.as_ref()) == Some(&id);
            let centre = on(&r, Part::Zone).to_string();
            for part in PARTS {
                let round = !centre.is_empty() && on(&r, part) == centre;
                // Round the terminal it is the terminal's own.
                if part == Part::Zone && centre == on(&r, Part::Terminal) {
                    continue;
                }
                let (point, at, yaw, lean) = match stands(&r, part) {
                    Some((Stands::Point(p), _)) => match self.book.points.get(p).filter(|p| p.cell.eq_ignore_ascii_case(&here)) {
                        Some(p) => (p.id.clone(), super::tab::spot(p), p.yaw, [p.lean_x, p.lean_y]),
                        None => continue,
                    },
                    Some((Stands::Ref(n), _)) => match self.world.view.stands(n) {
                        Some(Some((cell, at))) if cell.eq_ignore_ascii_case(&here) => (String::new(), Vec3::from(*at), 0.0, [0.0; 2]),
                        _ => continue,
                    },
                    _ => continue,
                };
                let name = if open { self.part_name(part).to_string() } else { format!("{}: {}", self.capture_called(&id.1), self.part_name(part)) };
                let wide = if round && matches!(part, Part::Terminal | Part::Zone) { wide(&r) } else { None };
                let mut o = Own { point, row: Some(id.clone()), wide, name, at, yaw, model: FLAG.into(), tall: 132.0, faces: matches!(part, Part::Terminal | Part::Chest), ..Default::default() };
                if !o.point.is_empty() && o.faces {
                    let model = self.world.view.thing(if part == Part::Chest { CHEST } else { TERMINAL });
                    let table = (part == Part::Terminal && yes(&r, "table", false)).then(|| self.world.view.thing(TABLE));
                    if part == Part::Chest {
                        (o.leans, o.lean) = (true, lean);
                    }
                    if let Some(high) = self.world.view.model(&model).map(|m| m.high.z) {
                        (o.lift, o.turned) = if part == Part::Chest { (0.0, 0.0) } else { (if table.is_some() { TABLE_TOP } else { 0.0 }, -90.0) };
                        (o.model, o.tall) = (model, high + o.lift + 6.0);
                        o.under_it = table.map(|t| (t, -180.0));
                    }
                }
                out.push(o);
            }
        }
        out
    }

    /// Do what a button of the card asked for.
    pub fn capture_act(&mut self, id: &Id, act: Act) {
        let show = |a: &mut App| (a.world.on, a.world.begun, a.rules.on, a.world.site) = (true, true, false, None);
        let place = |a: &App, part: Part| match a.book.rows.get(id).and_then(|r| stands(r, part)) {
            Some((Stands::Point(p), _)) => Some((p.to_string(), String::new())),
            Some((Stands::Ref(n), _)) => Some((String::new(), n.to_string())),
            _ => None,
        };
        match act {
            Act::Loot(name) => {
                self.world.settle();
                self.show_rule(&(Sort::Loot, name));
            }
            Act::Go(part) => {
                let Some((point, reference)) = place(self, part) else { return };
                show(self);
                if point.is_empty() {
                    self.world.picked = Some(self.capture_picked(id));
                    self.world.marker = Some(reference);
                } else {
                    self.go_to(Picked { point, npc: None, chest: None, row: Some(id.clone()) });
                }
            }
            Act::Put(part) | Act::Take(part) => {
                let was_here = self.world.on;
                show(self);
                // From the other page: where its terminal is.
                if !was_here && place(self, Part::Terminal).is_some() {
                    self.go_to(self.capture_picked(id));
                } else if !was_here {
                    self.world.picked = Some(self.capture_picked(id));
                }
                self.world.tool = Tool::Capture(Some(id.1.clone()), part, matches!(act, Act::Take(_)));
            }
            Act::Away(part) => self.clear_part(&id.1, part),
        }
    }

    /// The card of a capture: the same beside the view and on the page «Server».
    pub fn capture_fields(&mut self, ui: &mut egui::Ui, r: &mut Row, act: &mut Option<Act>) {
        row(ui, self.t("Players see", "Игроки видят"), |ui| {
            let mut t = r.text("title").to_string();
            if ui.add(egui::TextEdit::singleline(&mut t).char_limit(60).desired_width(200.0)).on_hover_text(self.t("The name on the terminal, in the chat and on the factions' map", "Название на терминале, в чате и на карте фракций")).changed() {
                // Its spaces stay while it is typed.
                r.put("title", vec![t]);
            }
        });
        head(ui, self.t("Places", "Места"));
        self.part_row(ui, r, Part::Terminal, act);
        if matches!(stands(r, Part::Terminal), Some((Stands::Point(_), _))) {
            row(ui, "", |ui| {
                let mut on = yes(r, "table", false);
                if ui.checkbox(&mut on, self.t("on a table of its own", "на своём столике")).on_hover_text(self.t("Off: the terminal stands right where the point is, on a desk of the game for one", "Выключи, если терминал стоит на столе самой игры: он встанет прямо в точку")).changed() {
                    r.set("table", if on { "on" } else { "off" });
                }
            });
        }
        self.part_row(ui, r, Part::Chest, act);
        self.zone_rows(ui, r, act);
        self.part_row(ui, r, Part::Map, act);
        if r.text(Part::Map.key()).is_empty() && self.terminal_indoors(r) {
            ui.label(RichText::new(self.t("The terminal is inside: put where the point is on the map, else the factions' map has no mark of it", "Терминал в помещении: укажи место на карте, иначе на карте фракций не будет метки")).color(AMBER).small());
        }
        head(ui, self.t("The capture", "Захват"));
        self.how_many(ui, r, "players", (self.t("Players needed", "Нужно игроков"), self.t("of one faction, in the zone the whole time", "из одной фракции, в зоне всё время")), (5, 1, 64));
        self.minutes(ui, r, "minutes", (self.t("It lasts", "Длится"), ""), 15.0, 0.1);
        head(ui, self.t("What it gives", "Что даёт"));
        row(ui, self.t("Loot preset", "Пресет лута"), |ui| {
            let now = r.text("loot").to_string();
            if let Some(p) = self.preset(ui, "capture loot", &now) {
                r.set("loot", &p);
            }
            if self.book.rows.contains_key(&(Sort::Loot, now.clone())) && ui.button(self.t("Open", "Открыть")).clicked() {
                *act = Some(Act::Loot(now));
            }
        });
        ui.label(RichText::new(self.t("Put into the chest once, as the point is captured", "Кладётся в ящик один раз, когда точку захватили")).weak().small());
        self.minutes(ui, r, "hold-minutes", (self.t("Held for", "Точка у фракции"), self.t("then it is nobody's again", "потом она снова ничья")), 60.0, 0.1);
        self.how_many(ui, r, "open-seconds", (self.t("Chest open for", "Ящик открыт"), self.t("seconds, once a member opens it at the terminal", "секунд, когда свой открыл его через терминал")), (60, 5, 3600));
        // What a point of before §26.300 had instead; the server passes over it.
        if r.has("hold-minutes") || r.has("open-seconds") {
            r.drop_key("loot-minutes");
            r.drop_key("stack");
        }
    }

    fn how_many(&self, ui: &mut egui::Ui, r: &mut Row, key: &str, (before, after): (&str, &str), (or, least, most): (u32, u32, u32)) {
        row(ui, before, |ui| {
            let mut n: u32 = r.text(key).parse().unwrap_or(or);
            if ui.add(egui::DragValue::new(&mut n).range(least..=most).speed(0.1)).changed() {
                r.set(key, &n.to_string());
            }
            ui.label(RichText::new(after).weak().small());
        });
    }

    fn terminal_indoors(&mut self, r: &Row) -> bool {
        let cell = match stands(r, Part::Terminal) {
            Some((Stands::Point(p), _)) => self.book.points.get(p).map(|p| p.cell.clone()),
            Some((Stands::Ref(n), _)) => self.world.view.stands(n).flatten().map(|s| s.0.clone()),
            _ => None,
        };
        cell.is_some_and(|c| self.world.view.places.iter().any(|p| p.kind == Kind::Interior && p.cell.eq_ignore_ascii_case(&c)))
    }

    fn part_row(&mut self, ui: &mut egui::Ui, r: &mut Row, part: Part, act: &mut Option<Act>) {
        let now = r.text(part.key()).to_string();
        let at = r.clone();
        let at = stands(&at, part).map(|s| s.0);
        let lost = match at {
            Some(Stands::Point(p)) => !self.book.points.contains_key(p),
            Some(Stands::Ref(n)) => self.world.view.stands(n) == Some(None),
            _ => false,
        };
        row(ui, self.part_name(part), |ui| {
            match at {
                None if part == Part::Map => _ = ui.label(RichText::new(self.t("by its terminal", "по терминалу")).weak()),
                None => _ = ui.label(RichText::new(self.t("none", "нет")).color(RED)),
                Some(Stands::Point(_) | Stands::Ref(_)) => {
                    let name = if let Some(Stands::Ref(n)) = at { n } else { self.t("see it", "показать") };
                    let text = RichText::new(name);
                    if ui.link(if lost { text.color(RED) } else { text }).on_hover_text(if lost { self.t("There is no such place", "Такого места нет") } else { self.t("Show it in the world", "Показать в мире") }).clicked() {
                        *act = Some(Act::Go(part));
                    }
                }
                Some(_) => _ = ui.label(&now),
            }
            if ui.small_button(if now.is_empty() { self.t("put", "поставить") } else { self.t("elsewhere", "в другом месте") }).on_hover_text(self.capture_hint(part, false)).clicked() {
                *act = Some(Act::Put(part));
            }
            if part.kind().is_some() && ui.small_button(self.t("take the game's", "взять из игры")).on_hover_text(self.capture_hint(part, true)).clicked() {
                *act = Some(Act::Take(part));
            }
            if !now.is_empty() && ui.small_button("x").clicked() {
                *act = Some(Act::Away(part));
            }
        });
        if now.is_empty() {
            let (list, hint) = match part {
                Part::Terminal => ("capture terminal", "MyTerminalREF"),
                Part::Chest => ("capture chest", "MyChestREF"),
                _ => ("capture map", "NellisMapMarker"),
            };
            let typed = row_of(ui, |ui| self.type_in(ui, list, hint));
            if let Some(t) = typed {
                let wide = self.new_radius();
                put(r, part, t.split_whitespace().next().unwrap_or_default(), wide);
            }
        }
    }

    /// The zone: round something, a whole cell, or a trigger box of a plugin.
    fn zone_rows(&mut self, ui: &mut egui::Ui, r: &mut Row, act: &mut Option<Act>) {
        let key = Part::Zone.key();
        let kind = match stands(r, Part::Zone) {
            Some((Stands::Cell(_), _)) => 1,
            Some((Stands::Ref(_), None)) => 2,
            _ => 0,
        };
        let mut new = kind;
        row(ui, self.part_name(Part::Zone), |ui| {
            ui.selectable_value(&mut new, 0, self.t("round", "круг"));
            ui.selectable_value(&mut new, 1, self.t("whole cell", "вся cell"));
            ui.selectable_value(&mut new, 2, "trigger box").on_hover_text(self.t("One put in GECK, by its Editor ID", "Поставленный в GECK, по его Editor ID"));
        });
        if new != kind {
            let terminal = on(r, Part::Terminal).to_string();
            let cell = r.point_in(Part::Terminal.key()).and_then(|(p, _)| self.book.points.get(p)).map(|p| p.cell.clone());
            match new {
                1 => r.set(key, &format!("cell:{}", cell.unwrap_or_else(|| self.world.view.cell.clone()))),
                2 => r.set(key, "MyTriggerREF"),
                _ if terminal.is_empty() => r.drop_key(key),
                _ => r.set(key, &format!("{terminal} {:.0}", self.new_radius())),
            }
            return;
        }
        if kind > 0 {
            row(ui, "Editor ID", |ui| {
                let head = if kind == 1 { "cell:" } else { "" };
                let mut t = r.text(key).trim_start_matches(head).to_string();
                if ui.add(egui::TextEdit::singleline(&mut t).desired_width(200.0)).changed() && !t.trim().is_empty() {
                    r.set(key, &format!("{head}{}", t.split_whitespace().next().unwrap_or_default()));
                }
                if kind == 2 && self.world.view.stands(on(r, Part::Zone)) == Some(None) {
                    ui.label(RichText::new(self.t("no such one", "такого нет")).color(RED).small());
                }
            });
            return;
        }
        let Some(mut w) = wide(r) else { return };
        row(ui, self.t("Radius", "Радиус"), |ui| {
            if ui.add(egui::DragValue::new(&mut w).range(1.0..=100_000.0).speed(10.0).max_decimals(0)).on_hover_text(self.t("In the game's units: 100 is about a metre and a half. Its edge in the view can be dragged", "В единицах игры: 100 это примерно полтора метра. Край в окне можно тянуть мышью")).changed() {
                widen(r, w);
            }
            if on(r, Part::Zone) == on(r, Part::Terminal) {
                ui.label(RichText::new(self.t("round the terminal", "вокруг терминала")).weak().small());
                if ui.small_button(self.t("elsewhere", "в другом месте")).on_hover_text(self.capture_hint(Part::Zone, false)).clicked() {
                    *act = Some(Act::Put(Part::Zone));
                }
            } else {
                if ui.small_button(self.t("see it", "показать")).clicked() {
                    *act = Some(Act::Go(Part::Zone));
                }
                if ui.small_button(self.t("round the terminal", "вокруг терминала")).clicked() {
                    *act = Some(Act::Away(Part::Zone));
                }
            }
        });
    }

    /// The words under a capture's name on its card.
    pub fn capture_about(&self) -> &'static str {
        if self.words() == Lang::Ru { "Одно слово, для команд `capture give|free|loot <имя>`. С новым именем точка станет ничьей" } else { "One word, for the commands `capture give|free|loot <name>`. Under a new name the point is nobody's" }
    }
}

/// A row with no words before it, and what it gives.
fn row_of<T>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> Option<T>) -> Option<T> {
    let mut out = None;
    row(ui, "", |ui| out = add(ui));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str) -> App {
        let mut a = App::new(std::env::temp_dir().join(format!("nvf-editor-{name}-{}", std::process::id())));
        a.world.view.cell = "Dam".into();
        a.book.rows.insert((Sort::Loot, "caps".into()), Row::with(&[("items", &["Caps001 5"])]));
        a.book.rows.insert((Sort::Loot, "capture-dam".into()), Row::with(&[("items", &["Caps001 500"])]));
        a
    }

    /// §26.294: a point by two clicks is whole: nothing is left to be said against it.
    #[test]
    fn a_capture_is_made_by_two_clicks() {
        let mut a = app("capture");
        let at = |x: f32| Vec3::new(x, 0.0, 0.0);
        let name = a.put_part(None, Part::Terminal, at(1.0), 90.0, None).unwrap();
        assert_eq!(name, "dam");
        assert_eq!(a.put_part(Some(&name), Part::Chest, at(2.0), 0.0, None).as_ref(), Some(&name));
        let id = (Sort::Capture, name.clone());
        let r = a.book.rows[&id].clone();
        assert_eq!((r.text("title"), r.text("loot"), r.text("table"), r.text("players")), ("Dam", "capture-dam", "on", "5"));
        assert_eq!((on(&r, Part::Zone), wide(&r)), (on(&r, Part::Terminal), Some(1500.0)));
        let wrong = nvf_quests::check::check(&a.book, &Default::default(), Lang::En, None);
        assert!(!wrong.iter().any(|p| p.row.is_some()), "{wrong:?}");
        // Seen: the terminal with the zone's edge, and the chest.
        let own = a.captures_here();
        assert_eq!(own.iter().map(|o| (o.at.x, o.wide)).collect::<Vec<_>>(), [(1.0, Some(1500.0)), (2.0, None)]);
        // The terminal elsewhere, on a desk: the zone goes with it, its old point goes.
        a.put_part(Some(&name), Part::Terminal, at(5.0), 0.0, Some("OfficeDesk01"));
        let r = &a.book.rows[&id];
        assert_eq!((on(r, Part::Zone), r.text("table"), a.book.points.len()), (on(r, Part::Terminal), "off", 2));
        // A zone of its own, and back round the terminal.
        a.put_part(Some(&name), Part::Zone, at(7.0), 0.0, None);
        assert_eq!((a.captures_here().len(), a.book.points.len()), (3, 3));
        widen(a.book.rows.get_mut(&id).unwrap(), 700.0);
        let zone = a.world.picked.clone().unwrap().point;
        a.capture_away(&id, &zone);
        let r = &a.book.rows[&id];
        assert_eq!((on(r, Part::Zone), wide(r), a.book.points.len()), (on(r, Part::Terminal), Some(700.0), 2));
        // Another of the same place has a name of its own; without its terminal it is gone.
        assert_eq!(a.put_part(None, Part::Terminal, at(9.0), 0.0, None).as_deref(), Some("dam-2"));
        let picked = a.world.picked.clone().unwrap();
        a.take_away();
        assert!(!a.book.points.contains_key(&picked.point) && a.book.rows.len() == 3);
        a.drop_capture(&id);
        assert!(a.book.points.is_empty());
    }

    #[test]
    fn what_the_game_has_there_is_taken() {
        let mut a = app("capture-take");
        let name = a.put_part(None, Part::Terminal, Vec3::ZERO, 0.0, None).unwrap();
        let mut t = Thing { model: String::new(), at: Default::default(), reference: 0x0100_0A00, plugin: "Fake.esp".into(), name: None, what: "Term".into(), sig: *b"TERM", alive: false };
        assert!(!a.take_part(&name, Part::Chest, Some(&t)) && !a.take_part(&name, Part::Terminal, None));
        assert!(!a.take_part(&name, Part::Terminal, Some(&t)), "a plugin's, with no name");
        t.reference = 0x0001_0A00;
        assert!(a.take_part(&name, Part::Terminal, Some(&t)));
        let id = (Sort::Capture, name.clone());
        assert_eq!((a.book.rows[&id].text("terminal"), a.book.rows[&id].text("zone"), a.book.points.len()), ("0x00010A00", "0x00010A00 1500", 0));
        (t.name, t.sig) = (Some("DamBoxREF".into()), *b"CONT");
        assert!(a.take_part(&name, Part::Chest, Some(&t)));
        assert_eq!(a.book.rows[&id].text("chest"), "DamBoxREF");
        assert_eq!(App::capture_reference(&a.book.rows[&id]), Some("0x00010A00"));
    }

    #[test]
    fn a_part_is_read_as_the_server_reads_it() {
        let r = Row::with(&[("terminal", &["T"]), ("zone", &["cell:Dam"]), ("map", &["100 -200.5"])]);
        assert_eq!(stands(&r, Part::Terminal), Some((Stands::Ref("T"), None)));
        assert_eq!((stands(&r, Part::Zone), stands(&r, Part::Map), stands(&r, Part::Chest)), (Some((Stands::Cell("Dam"), None)), Some((Stands::Numbers, None)), None));
        let r = Row::with(&[("zone", &["point:gate"])]);
        assert_eq!(wide(&r), Some(RADIUS), "the server's own");
        assert_eq!(wide(&Row::with(&[("zone", &["MyBox"])])), None);
        for (p, key) in PARTS.into_iter().zip(["terminal", "chest", "zone", "map"]) {
            assert_eq!(p.key(), key);
        }
    }
}
