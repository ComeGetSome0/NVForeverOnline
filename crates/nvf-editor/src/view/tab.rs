//! The page «World» (docs/design/online-server.md §26.270): the view with its tools, the
//! places to go to on its left, and what is picked on its right. All it changes are the
//! book's points and where the author's own NPCs stand; saving and publishing are the
//! editor's, as for quests.

use super::gl::Stood;
use super::{Kind, Place, Source, Viewport, FLAG};
use crate::app::{App, AMBER, GREEN, RED};
use crate::form::{head, row};
use crate::remote;
use crate::windows::{For, Picker, Window};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Key, Modifiers, PointerButton, Pos2, Rect, RichText, Sense, Stroke};
use glam::{Affine3A, Vec3};
use nvf_quests::data;
use nvf_quests::model::{now, By, Npc};
use nvf_quests::folder::Thing;
use nvf_quests::points::{Point, MOST};
use std::collections::BTreeMap;

/// What a click in the view does.
#[derive(Debug, Clone, PartialEq, Default)]
enum Tool {
    #[default]
    Pick,
    Point,
    NewNpc,
    /// Give an NPC of the book its place.
    Put(String),
}

/// What the held button does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    /// Move what is picked over what the pointer is on; how far the pointer took it from.
    Move(egui::Vec2),
    Turn,
    /// Lift it: the height it had, and the pointer's then.
    Lift(f32, f32),
}

/// What is picked: a point, and the NPC standing there when it was picked by its body.
#[derive(Debug, Clone, PartialEq)]
struct Picked {
    point: String,
    npc: Option<String>,
}

type State = (BTreeMap<String, Point>, BTreeMap<String, Npc>);

pub struct World {
    pub on: bool,
    pub view: Viewport,
    /// The game's folders are looked at anew: they may have changed.
    pub anew: bool,
    /// The camera has had its first place.
    begun: bool,
    tool: Tool,
    picked: Option<Picked>,
    hold: Option<Hold>,
    find: String,
    /// The spot a new NPC is chosen for.
    spot: Option<(Vec3, f32)>,
    /// What was clicked that is not the author's.
    about: Option<String>,
    /// The game's own speed of flight, times this.
    speed: f32,
    /// The book as it was before what is being done now.
    calm: Option<State>,
    past: Vec<State>,
    again: Vec<State>,
    /// Where on the window the picture is, for the test aid.
    pub rect: Option<Rect>,
}

impl Default for World {
    fn default() -> Self {
        World {
            on: false,
            view: Viewport::default(),
            anew: true,
            begun: false,
            tool: Tool::Pick,
            picked: None,
            hold: None,
            find: String::new(),
            spot: None,
            about: None,
            speed: 1.0,
            calm: None,
            past: Vec::new(),
            again: Vec::new(),
            rect: None,
        }
    }
}

impl World {
    /// What was done is done: the steps back are forgotten.
    pub fn settle(&mut self) {
        (self.calm, self.hold) = (None, None);
        self.past.clear();
        self.again.clear();
    }

    /// The point `from` has another id.
    pub fn renamed(&mut self, from: &str, to: &str) {
        if let Some(p) = self.picked.as_mut().filter(|p| p.point == from) {
            p.point = to.to_string();
        }
    }
}

fn round(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

/// The same turn between 0 and 360 degrees.
fn turn(yaw: f32) -> f32 {
    round(yaw.rem_euclid(360.0)) % 360.0
}

fn spot(p: &Point) -> Vec3 {
    Vec3::new(p.x, p.y, p.z)
}

fn put(p: &mut Point, at: Vec3) {
    (p.x, p.y, p.z) = (round(at.x), round(at.y), round(at.z));
}

/// Someone at `at` facing `yaw`.
fn stood(at: Vec3, yaw: f32, over: [f32; 4]) -> Stood {
    Stood { at: Affine3A::from_mat3_translation(glam::Mat3::from_rotation_z(-yaw.to_radians()), at), over }
}

/// The ring's size close by; far off it grows, to stay big enough to take.
const RING: f32 = 46.0;
const RING_FAR: f32 = 0.05;
/// How near the pointer has to be to a line to take it.
const TOUCH: f32 = 7.0;

fn apart(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let k = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * k)
}

impl App {
    /// Quests, or the world.
    pub fn tabs(&mut self, ui: &mut egui::Ui) {
        let was = self.world.on;
        let mut on = if was { 1 } else if self.rules.on { 2 } else { 0 };
        ui.selectable_value(&mut on, 0, self.t("Quests", "Квесты"));
        ui.selectable_value(&mut on, 1, self.t("World", "Мир")).on_hover_text(self.t("The game's places as they are: put points and your NPCs there with the mouse", "Места игры как они есть: точки и свои NPC ставятся туда мышью"));
        ui.selectable_value(&mut on, 2, self.t("Server", "Сервер")).on_hover_text(self.t("The server's rules: loot, merchants, events, safe zones, respawn points", "Правила сервера: лут, торговцы, события, safe zones, точки respawn"));
        self.rules.on = on == 2;
        self.world.on = on == 1;
        if was != self.world.on {
            self.world.settle();
            self.world.tool = Tool::Pick;
            if was {
                self.keep_place();
            }
        }
    }

    /// Remember where the camera is, for the next time.
    pub fn keep_place(&mut self) {
        let v = &self.world.view;
        if v.cell.is_empty() || !v.ready() {
            return;
        }
        let c = v.camera;
        let here = format!("{} {:.0} {:.0} {:.0} {:.0} {:.0}", v.cell, c.eye.x, c.eye.y, c.eye.z, c.yaw, c.pitch);
        if self.settings.place != here {
            self.settings.place = here;
            self.keep_settings();
        }
    }

    /// Where the camera first is: where it was the last time, else at a point of the book.
    fn begin(&mut self) {
        if self.world.begun || !self.world.view.ready() {
            return;
        }
        self.world.begun = true;
        let w: Vec<&str> = self.settings.place.split(' ').collect();
        let n: Vec<f32> = w.iter().skip(1).filter_map(|n| n.parse().ok()).filter(|n: &f32| n.is_finite()).collect();
        if let (Some(cell), [x, y, z, yaw, pitch]) = (w.first().filter(|c| self.world.view.knows(c)), n.as_slice()) {
            self.world.view.enter(cell);
            self.world.view.camera = super::Camera { eye: Vec3::new(*x, *y, *z), yaw: *yaw, pitch: pitch.clamp(-89.0, 89.0) };
        } else if let Some(p) = self.book.points.values().find(|p| self.world.view.knows(&p.cell)).cloned() {
            self.world.view.look_at(&p.cell, spot(&p));
        }
    }

    /// The page, and the place of that name or Editor ID (the test aid).
    pub fn show_world(&mut self, place: &str) {
        self.world.on = true;
        let same = |t: &str| !t.is_empty() && t.eq_ignore_ascii_case(place);
        if let Some(p) = self.world.view.places.iter().find(|p| same(&p.name) || same(&p.edid) || same(&p.cell)).cloned() {
            self.world.begun = true;
            self.world.view.open(&p);
        }
    }

    /// Show the point in the view.
    pub fn show_point(&mut self, id: &str) {
        self.world.on = true;
        self.world.begun = true;
        self.go_to(Picked { point: id.to_string(), npc: None });
    }

    fn go_to(&mut self, p: Picked) {
        if let Some(at) = self.book.points.get(&p.point) {
            self.world.view.look_at(&at.cell, spot(at));
        }
        self.world.picked = Some(p);
    }

    /// Where the world is read from.
    fn source(&self) -> Option<Source> {
        let data = self.data()?;
        let mods = self.mods();
        let plugins = data::plugins(&data, mods.as_deref(), self.folder.place.plugins.as_deref());
        let stamp = plugins.iter().map(|p| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()))).collect();
        Some(Source { data, mods, plugins, stamp })
    }

    pub fn mods(&self) -> Option<std::path::PathBuf> {
        // A server's plugins on an author's computer are where the game fetched them.
        if self.remote() { remote::fetched(&self.home, &self.settings.address) } else { Some(self.folder.place.mods.clone()) }
    }

    /// The page, in place of the quests'.
    pub fn world_page(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // The names in the plugins are read in the language the first reading found.
        if self.world.anew && self.game.is_some() {
            self.world.anew = false;
            let source = self.source();
            self.world.view.read(source, ui.ctx());
        }
        if self.world.view.heard() {
            ui.ctx().request_repaint();
        }
        self.begin();
        self.steps(ui);
        if self.world.picked.as_ref().is_some_and(|p| !self.book.points.contains_key(&p.point)) {
            self.world.picked = None;
        }
        if self.window.is_none() {
            self.world.spot = None;
        }
        egui::Panel::left("places").default_size(270.0).show(ui, |ui| self.places(ui));
        egui::Panel::right("picked").default_size(270.0).show(ui, |ui| self.picked_form(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            self.tools(ui);
            self.picture(ui, frame);
        });
    }

    /// Note what was done, once it is done, and go back or on by the keys.
    fn steps(&mut self, ui: &egui::Ui) {
        let now = (self.book.points.clone(), self.book.npcs.clone());
        let writes = ui.ctx().text_edit_focused();
        let busy = writes || self.world.hold.is_some() || ui.input(|i| i.pointer.any_down());
        let w = &mut self.world;
        match &w.calm {
            Some(calm) if !busy && *calm != now => {
                w.past.push(calm.clone());
                w.again.clear();
                w.calm = Some(now);
            }
            None => w.calm = Some(now),
            _ => {}
        }
        if writes {
            return;
        }
        let ctrl = |k: Key, m: Modifiers| ui.input_mut(|i| i.consume_key(m, k));
        if ctrl(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT) || ctrl(Key::Y, Modifiers::COMMAND) {
            self.step(false);
        } else if ctrl(Key::Z, Modifiers::COMMAND) {
            self.step(true);
        }
    }

    fn step(&mut self, back: bool) {
        let w = &mut self.world;
        let Some(to) = (if back { &mut w.past } else { &mut w.again }).pop() else { return };
        let from = w.calm.replace(to.clone());
        (if back { &mut w.again } else { &mut w.past }).extend(from);
        (self.book.points, self.book.npcs) = to;
    }

    fn tools(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let can = self.world.view.ready() && !self.world.view.cell.is_empty();
            ui.add_enabled_ui(can, |ui| {
                let tool = self.world.tool.clone();
                for (is, name, about) in [
                    (Tool::Pick, self.t("Select", "Выбор"), self.t("Click one to pick it, drag it to move it (Esc)", "Клик выбирает, с зажатой кнопкой переносит (Esc)")),
                    (Tool::Point, self.t("+ Point", "+ Точка"), self.t("Click where it goes", "Кликни туда, где она нужна")),
                    (Tool::NewNpc, self.t("+ NPC", "+ NPC"), self.t("Click where they stand, then choose whom they look like", "Кликни, где он стоит, потом выбери, на кого похож")),
                ] {
                    if ui.selectable_label(tool == is, name).on_hover_text(about).clicked() {
                        self.world.tool = is;
                    }
                }
            });
            ui.separator();
            for (back, name, key, on) in [(true, self.t("Undo", "Отменить"), "Ctrl+Z", !self.world.past.is_empty()), (false, self.t("Redo", "Вернуть"), "Ctrl+Y", !self.world.again.is_empty())] {
                if ui.add_enabled(on, egui::Button::new(name)).on_hover_text(key).clicked() {
                    self.step(back);
                }
            }
            ui.separator();
            let mut reach = self.world.view.reach;
            ui.label(self.t("seen", "видно"));
            ui.add(egui::DragValue::new(&mut reach).range(1..=5).speed(0.05).suffix(self.t(" cells", " cells"))).on_hover_text(self.t("How many cells each way are brought with everything in them. More is slower", "Сколько cells во все стороны грузить целиком. Больше значит медленнее"));
            self.world.view.reach = reach;
            let mut people = self.world.view.people;
            if ui.checkbox(&mut people, self.t("the game's NPCs", "NPC игры")).changed() {
                self.world.view.show_people(people);
            }
            ui.menu_button("?", |ui| {
                for (key, what) in [
                    (self.t("right button + mouse", "правая кнопка + мышь"), self.t("look around", "смотреть вокруг")),
                    ("W A S D, Q E", self.t("fly, down and up", "лететь, вниз и вверх")),
                    ("Shift", self.t("faster", "быстрее")),
                    (self.t("wheel", "колесо"), self.t("nearer and further; with the right button held: the speed", "ближе и дальше; с зажатой правой кнопкой: скорость")),
                    (self.t("middle button", "средняя кнопка"), self.t("move the camera sideways", "двигать камеру вбок")),
                    ("F", self.t("the camera to what is picked", "камера к выбранному")),
                    ("End", self.t("put it on the floor", "поставить на пол")),
                    ("Delete", self.t("take it away", "удалить")),
                    ("Ctrl+Z, Ctrl+Y", self.t("a step back, a step on", "отменить, вернуть")),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(key).strong());
                        ui.label(what);
                    });
                }
            });
        });
        ui.add_space(2.0);
    }

    /// The author's points and NPCs, and all the places of the game.
    fn places(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let hint = self.t("a place, a point, an NPC", "место, точка, NPC");
        ui.add(egui::TextEdit::singleline(&mut self.world.find).hint_text(hint).desired_width(f32::INFINITY));
        ui.separator();
        let words: Vec<String> = self.world.find.to_lowercase().split_whitespace().map(str::to_string).collect();
        let fits = |t: &str| {
            let t = t.to_lowercase();
            words.iter().all(|w| t.contains(w))
        };
        let mut go = None;
        let mut place_it = None;
        let picked = self.world.picked.clone();
        let half = ui.available_height() * 0.45;
        egui::ScrollArea::vertical().id_salt("own places").max_height(half).auto_shrink([false, true]).show(ui, |ui| {
            ui.label(RichText::new(self.t("Your NPCs", "Свои NPC")).small().strong());
            let mut any = false;
            for n in self.book.npcs.values().filter(|n| n.own() && fits(&format!("{} {}", self.called(&n.key), n.key))) {
                any = true;
                let point = n.body.as_ref().map(|b| b.point.clone()).unwrap_or_default();
                let here = self.book.points.get(&point);
                let on = picked.as_ref().is_some_and(|p| p.npc.as_ref() == Some(&n.key));
                ui.horizontal(|ui| {
                    if let Some(p) = here {
                        if ui.selectable_label(on, self.called(&n.key)).on_hover_text(self.world.view.name_of(&p.cell)).clicked() {
                            go = Some(Picked { point, npc: Some(n.key.clone()) });
                        }
                    } else {
                        ui.label(RichText::new(self.called(&n.key)).weak());
                        if ui.small_button(self.t("put", "поставить")).on_hover_text(self.t("They have no place yet: press, then click where they stand", "У него ещё нет места: нажми и кликни, где он стоит")).clicked() {
                            place_it = Some(n.key.clone());
                        }
                    }
                });
            }
            if !any {
                ui.label(RichText::new(self.t("none", "нет")).weak().small());
            }
            ui.add_space(4.0);
            ui.label(RichText::new(self.t("Points", "Точки")).small().strong());
            let mut any = false;
            // Where one of the NPCs above stands is told by them.
            let theirs: Vec<&String> = self.book.npcs.values().filter_map(|n| Some(&n.body.as_ref()?.point)).collect();
            for p in self.book.points.values().filter(|p| !theirs.contains(&&p.id) && fits(&format!("{} {} {}", p.name, p.place, p.cell))) {
                any = true;
                let on = picked.as_ref().is_some_and(|s| s.point == p.id && s.npc.is_none());
                let lost = self.world.view.ready() && !self.world.view.knows(&p.cell);
                let text = RichText::new(&p.name);
                let about = format!("{} ({})\n{} {}", self.world.view.name_of(&p.cell), p.cell, p.author, p.made);
                if ui.selectable_label(on, if lost { text.color(RED) } else { text }).on_hover_text(if lost { self.t("The game has no such place", "В игре нет такого места").to_string() } else { about }).clicked() {
                    go = Some(Picked { point: p.id.clone(), npc: None });
                }
            }
            if !any {
                ui.label(RichText::new(self.t("none", "нет")).weak().small());
            }
        });
        ui.separator();
        ui.label(RichText::new(self.t("Places of the game", "Места игры")).small().strong());
        let shown: Vec<&Place> = self.world.view.places.iter().filter(|p| !words.is_empty() || p.kind != Kind::Outdoors).filter(|p| fits(&format!("{} {} {}", p.name, p.edid, p.cell))).collect();
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("game places").auto_shrink([false, false]).show_rows(ui, ui.spacing().interact_size.y, shown.len(), |ui, rows| {
            for p in &shown[rows] {
                let edid = if p.edid.is_empty() { &p.cell } else { &p.edid };
                let kind = match p.kind {
                    Kind::Marker => self.t("a mark of the map", "метка карты"),
                    Kind::Outdoors => self.t("a cell outdoors", "cell снаружи"),
                    Kind::Interior => self.t("an interior", "interior"),
                    Kind::World => self.t("a world", "мир"),
                };
                ui.horizontal(|ui| {
                    let name = if p.name.is_empty() { edid } else { &p.name };
                    if ui.add(egui::Button::selectable(false, name).truncate()).on_hover_text(format!("{kind}\n{edid}\n{}", p.cell)).clicked() {
                        open = Some((*p).clone());
                    }
                });
            }
        });
        if let Some(p) = open {
            self.world.begun = true;
            self.world.picked = None;
            self.world.view.open(&p);
        }
        if let Some(p) = go {
            self.go_to(p);
        }
        if let Some(key) = place_it {
            self.world.tool = Tool::Put(key);
        }
    }

    /// What is picked, by its numbers.
    fn picked_form(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let Some(picked) = self.world.picked.clone() else {
            ui.label(RichText::new(self.t("Nothing is picked", "Ничего не выбрано")).weak());
            ui.add_space(6.0);
            ui.label(RichText::new(self.t("Choose a place on the left. Hold the right button to look around, fly with W A S D. «+ Point» and «+ NPC» above put one where you click; then drag it, turn it by its ring, lift it by its arrow.", "Выбери место слева. С зажатой правой кнопкой смотри вокруг, летай на W A S D. «+ Точка» и «+ NPC» сверху ставят их туда, куда кликнешь; потом переноси мышью, крути за кольцо, поднимай за стрелку.")).weak());
            if let Some(a) = &self.world.about {
                ui.add_space(8.0);
                ui.label(self.t("There is", "Там"));
                ui.label(RichText::new(a).monospace());
            }
            return;
        };
        let Some(mut p) = self.book.points.get(&picked.point).cloned() else { return };
        egui::ScrollArea::vertical().id_salt("picked form").auto_shrink([false, false]).show(ui, |ui| {
            if let Some(key) = &picked.npc {
                ui.heading(self.called(key));
                ui.label(RichText::new(format!("NPC {key}")).weak().small());
                let (edid, wear) = self.seen_as(key);
                let name = super::world::own_body(&edid, &wear);
                if let Some(why) = self.world.view.body_problem(&name) {
                    ui.label(RichText::new(format!("{}: {why}", self.t("Its body is not shown", "Тело не показать"))).color(AMBER).small());
                }
                if ui.button(self.t("Open its card", "Открыть карточку")).clicked() {
                    self.npc = Some(key.clone());
                    self.world.on = false;
                    self.world.settle();
                }
                ui.add_space(4.0);
            }
            head(ui, self.t("Point", "Точка"));
            row(ui, self.t("Name", "Имя"), |ui| ui.add(egui::TextEdit::singleline(&mut p.name).id_salt(&p.id).desired_width(170.0)));
            row(ui, self.t("Place", "Место"), |ui| ui.label(self.world.view.name_of(&p.cell)).on_hover_text(&p.cell));
            for (name, v) in [("X", &mut p.x), ("Y", &mut p.y), ("Z", &mut p.z)] {
                row(ui, name, |ui| ui.add(egui::DragValue::new(v).speed(1.0).max_decimals(1)));
            }
            row(ui, self.t("Faces", "Смотрит"), |ui| ui.add(egui::DragValue::new(&mut p.yaw).speed(1.0).suffix("°").max_decimals(1)));
            p.yaw = turn(p.yaw);
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(self.t("On the floor", "На пол")).on_hover_text("End").clicked() {
                    self.drop_down(&mut p);
                }
                if ui.button(self.t("Look at it", "Показать")).on_hover_text("F").clicked() {
                    self.world.view.look_at(&p.cell, spot(&p));
                }
                let away = if picked.npc.is_some() { self.t("Take away from here", "Убрать отсюда") } else { self.t("Delete", "Удалить") };
                if ui.button(RichText::new(away).color(RED)).on_hover_text("Delete").clicked() {
                    self.take_away();
                }
            });
            ui.add_space(6.0);
            head(ui, self.t("Who goes by it", "Кто ею пользуется"));
            let users: Vec<(Thing, String)> = self
                .book
                .by_point(&picked.point)
                .map(|by| match by {
                    By::Quest(q) => (Thing::Quest(q.id.clone()), self.quest_name(&q.id, None)),
                    By::Npc(n) => (Thing::Npc(n.key.clone()), format!("NPC {}", self.called(&n.key))),
                    By::Row(id) => (Thing::Row(id.clone()), self.rule_called(id)),
                })
                .collect();
            if users.is_empty() {
                ui.label(RichText::new(self.t("nobody yet: choose it in a step of a quest or in an NPC's card", "пока никто: выбери её в шаге квеста или в карточке NPC")).weak().small());
            }
            for (what, name) in users {
                if ui.link(name).clicked() {
                    match what {
                        Thing::Quest(id) => (self.selected, self.npc) = (Some(id), None),
                        Thing::Npc(key) => self.npc = Some(key),
                        Thing::Row(id) => self.show_rule(&id),
                        _ => {}
                    }
                    self.world.on = false;
                    self.world.settle();
                }
            }
        });
        if p.fits() {
            if let Some(there) = self.book.points.get_mut(&picked.point).filter(|t| **t != p) {
                *there = p;
            }
        }
    }

    fn drop_down(&self, p: &mut Point) {
        if let Some(z) = self.world.view.floor(spot(p), 40.0) {
            p.z = round(z);
        }
    }

    /// Take away what is picked: a point nobody goes by, or an NPC from its place (and the
    /// place with it when no one else needs it).
    fn take_away(&mut self) {
        let Some(p) = self.world.picked.clone() else { return };
        if let Some(b) = p.npc.as_ref().and_then(|k| self.book.npcs.get_mut(k)).and_then(|n| n.body.as_mut()) {
            b.point.clear();
        }
        let used = self.book.by_point(&p.point).next().is_some();
        if !used {
            self.book.points.remove(&p.point);
        } else if p.npc.is_none() {
            self.said = Some((false, self.t("The point is in use: see on the right by whom", "Точкой пользуются: справа видно, кто").to_string()));
            return;
        }
        self.world.picked = None;
    }

    /// A new point there; `None`: there are too many.
    fn add_point(&mut self, name: &str, at: Vec3, yaw: f32) -> Option<String> {
        if self.book.points.len() >= MOST {
            self.said = Some((false, format!("{MOST} {}", self.t("points at most", "точек самое большее"))));
            return None;
        }
        let cell = self.world.view.cell.clone();
        let mut p = Point { id: self.book.free_point(name), name: name.to_string(), place: self.world.view.name_of(&cell).to_string(), cell, yaw: turn(yaw), author: self.settings.author.trim().to_string(), made: now(), ..Default::default() };
        put(&mut p, at);
        let id = p.id.clone();
        self.book.points.insert(id.clone(), p);
        Some(id)
    }

    /// The NPC `key`, whose looks were just chosen, stands where the view was clicked.
    pub fn stands_there(&mut self, key: &str) {
        let Some((at, yaw)) = self.world.spot.take().filter(|_| self.world.on) else { return };
        self.stand_at(key, at, yaw);
        self.npc = None;
    }

    fn stand_at(&mut self, key: &str, at: Vec3, yaw: f32) {
        let name = self.called(key);
        let Some(id) = self.add_point(&name, at, yaw) else { return };
        if let Some(b) = self.book.npcs.get_mut(key).and_then(|n| n.body.as_mut()) {
            b.point.clone_from(&id);
        }
        self.world.picked = Some(Picked { point: id, npc: Some(key.to_string()) });
    }

    /// Whom an NPC of the book looks like, and what it has on.
    fn seen_as(&self, key: &str) -> (String, Vec<String>) {
        let b = self.book.npcs.get(key).and_then(|n| n.body.as_ref());
        b.map(|b| (b.like.edid.clone(), b.items.iter().map(|i| i.edid.clone()).collect())).unwrap_or_default()
    }

    /// What of the author's is where the camera is: each point with the NPCs standing at it.
    fn own_here(&mut self) -> Vec<Own> {
        let mut out: Vec<Own> = Vec::new();
        let npcs: Vec<(String, String)> = self.book.npcs.values().filter_map(|n| Some((n.key.clone(), n.body.as_ref()?.point.clone()))).collect();
        for p in self.book.points.values().filter(|p| p.cell.eq_ignore_ascii_case(&self.world.view.cell)).cloned().collect::<Vec<_>>() {
            let who: Vec<&String> = npcs.iter().filter(|(_, at)| *at == p.id).map(|(k, _)| k).collect();
            if who.is_empty() {
                out.push(Own { point: p.id.clone(), npc: None, name: p.name.clone(), at: spot(&p), yaw: p.yaw, model: FLAG.into(), tall: 132.0 });
            }
            for key in who {
                let (edid, wear) = self.seen_as(key);
                let body = self.world.view.body(&edid, &wear);
                let (model, tall) = self.world.view.model(&body).map_or((FLAG.to_string(), 132.0), |m| (body, m.high.z.max(20.0) + 6.0));
                out.push(Own { point: p.id.clone(), npc: Some(key.clone()), name: self.called(key), at: spot(&p), yaw: p.yaw, model, tall });
            }
        }
        out
    }

    /// The view itself, and the mouse in it.
    fn picture(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let (rect, r) = ui.allocate_exact_size(ui.available_size().max(vec2(64.0, 64.0)), Sense::click_and_drag());
        self.world.rect = Some(rect);
        let own = self.own_here();
        self.mouse(ui, rect, &r, &own);
        // As the mouse has just left it.
        let own = self.own_here();
        let picked = self.world.picked.clone();
        let is_picked = |o: &Own| picked.as_ref().is_some_and(|p| p.point == o.point && (p.npc.is_none() || p.npc == o.npc));
        let mut stand: Vec<(String, Stood)> = own
            .iter()
            .map(|o| {
                let over = match (o.model == FLAG, is_picked(o)) {
                    (true, true) => [0.45, 1.0, 0.45, 1.0],
                    (true, false) => [1.0, 0.72, 0.2, 1.0],
                    (false, true) => [0.45, 1.0, 0.45, 0.25],
                    _ => [0.0; 4],
                };
                (o.model.clone(), stood(o.at, o.yaw, over))
            })
            .collect();
        // Where the click would put it.
        let pointer = r.hover_pos().filter(|_| self.world.tool != Tool::Pick && !r.dragged());
        if let Some(at) = pointer.and_then(|p| self.under(rect, p)) {
            let (at, yaw) = (self.world.view.stand(&at), turn(self.world.view.camera.yaw + 180.0));
            stand.push((FLAG.into(), stood(at, yaw, [1.0, 1.0, 1.0, 1.0])));
        }
        let paint = ui.painter_at(rect);
        let shown = if self.world.view.cell.is_empty() { Ok(None) } else { self.world.view.draw(frame, ui.ctx(), rect.size(), &stand).map(Some) };
        match shown {
            // The card's picture begins at the bottom.
            Ok(Some(id)) => _ = paint.image(id, rect, Rect::from_min_max(pos2(0.0, 1.0), pos2(1.0, 0.0)), Color32::WHITE),
            Ok(None) => _ = paint.rect_filled(rect, 0.0, Color32::from_gray(28)),
            Err(e) => {
                paint.rect_filled(rect, 0.0, Color32::from_gray(28));
                let why = format!("{}\n{e}", self.t("The world cannot be drawn on this computer: OpenGL 3.3 is needed", "На этом компьютере мир не нарисовать: нужен OpenGL 3.3"));
                paint.text(rect.center(), Align2::CENTER_CENTER, why, FontId::proportional(15.0), RED);
                return;
            }
        }
        if !self.world.view.cell.is_empty() {
            self.handles(&paint, rect, &own, r.hover_pos());
            for o in &own {
                self.name_over(&paint, rect, o, is_picked(o));
            }
        }
        self.words_over(&paint, rect);
    }

    fn name_over(&self, paint: &egui::Painter, rect: Rect, o: &Own, picked: bool) {
        let c = self.world.view.camera;
        let away = o.at.distance(c.eye);
        if !picked && away > 9000.0 {
            return;
        }
        let Some(at) = c.seen(rect, o.at + Vec3::Z * (o.tall + 14.0)).filter(|p| rect.contains(*p)) else { return };
        let colour = if picked { GREEN } else if o.npc.is_some() { Color32::from_rgb(150, 205, 255) } else { AMBER };
        let text = paint.layout_no_wrap(o.name.clone(), FontId::proportional(13.0), colour);
        let place = Align2::CENTER_BOTTOM.anchor_size(at, text.size());
        paint.rect_filled(place.expand2(vec2(4.0, 1.0)), 3.0, Color32::from_black_alpha(150));
        paint.galley(place.min, text, colour);
    }

    /// What the reader is at, and where the camera is.
    fn words_over(&self, paint: &egui::Painter, rect: Rect) {
        let say = |at: Pos2, to: Align2, text: String, colour: Color32| {
            let text = paint.layout(text, FontId::proportional(13.0), colour, rect.width() - 40.0);
            let place = to.anchor_size(at, text.size());
            paint.rect_filled(place.expand2(vec2(6.0, 3.0)), 4.0, Color32::from_black_alpha(150));
            paint.galley(place.min, text, colour);
        };
        let v = &self.world.view;
        let middle = if let Some(why) = &v.failed {
            Some((format!("{}\n{why}", self.t("The world cannot be read", "Мир не прочитать")), RED))
        } else if self.data().is_none() {
            Some((self.t("The game's folder is not known: name it in the settings", "Папка игры не указана: впиши её в настройках").to_string(), AMBER))
        } else if let Some((en, ru)) = v.stage {
            Some((format!("{}: {}…", self.t("Reading the game", "Читаю игру"), self.t(en, ru)), Color32::LIGHT_GRAY))
        } else if self.game.is_none() {
            Some((format!("{}…", self.t("Reading the game", "Читаю игру")), Color32::LIGHT_GRAY))
        } else if v.cell.is_empty() {
            Some((self.t("Choose a place on the left", "Выбери место слева").to_string(), Color32::LIGHT_GRAY))
        } else {
            None
        };
        if let Some((text, colour)) = middle {
            return say(rect.center(), Align2::CENTER_CENTER, text, colour);
        }
        let e = v.camera.eye;
        let mut here = v.name_of(&v.cell).to_string();
        if !v.inside {
            let (x, y) = fnv_world::cell_of(e.x, e.y);
            here = format!("{here}, cell {x}, {y}");
        }
        say(rect.left_top() + vec2(12.0, 8.0), Align2::LEFT_TOP, format!("{here}   {:.0}, {:.0}, {:.0}", e.x, e.y, e.z), Color32::LIGHT_GRAY);
        let below = match &self.world.tool {
            Tool::Pick => None,
            Tool::Point => Some(self.t("Click where the point goes. Esc: never mind", "Кликни, где нужна точка. Esc: отмена").to_string()),
            Tool::NewNpc => Some(self.t("Click where the NPC stands. Esc: never mind", "Кликни, где стоит NPC. Esc: отмена").to_string()),
            Tool::Put(k) => Some(format!("{}: {}", self.called(k), self.t("click where they stand. Esc: never mind", "кликни, где он стоит. Esc: отмена"))),
        };
        if let Some(t) = below {
            say(rect.center_bottom() - vec2(0.0, 12.0), Align2::CENTER_BOTTOM, t, Color32::WHITE);
        }
        if v.left > 0 {
            say(rect.right_top() + vec2(-12.0, 8.0), Align2::RIGHT_TOP, format!("{}: {}", self.t("models to come", "осталось моделей"), v.left), Color32::LIGHT_GRAY);
        }
    }

    /// The ring that turns what is picked and the arrow that lifts it.
    fn handles(&self, paint: &egui::Painter, rect: Rect, own: &[Own], pointer: Option<Pos2>) {
        let Some(o) = self.chosen(own) else { return };
        let on = self.world.hold.or_else(|| self.handle_at(rect, o, pointer?));
        let colour = |mine: bool| if mine { Color32::WHITE } else { GREEN };
        let turns = matches!(on, Some(Hold::Turn));
        for pair in self.ring(rect, o).windows(2) {
            if let [Some(a), Some(b)] = pair {
                paint.line_segment([*a, *b], Stroke::new(if turns { 3.5 } else { 2.0 }, colour(turns)));
            }
        }
        let c = self.world.view.camera;
        let (s, k) = o.yaw.to_radians().sin_cos();
        let r = self.wide(o);
        if let (Some(a), Some(b)) = (c.seen(rect, o.at + Vec3::new(s, k, 0.0) * r), c.seen(rect, o.at + Vec3::new(s, k, 0.0) * (r * 1.5))) {
            paint.arrow(a, b - a, Stroke::new(2.5, colour(turns)));
        }
        if let Some([a, b]) = self.arrow(rect, o) {
            let lifts = matches!(on, Some(Hold::Lift(..)));
            paint.arrow(a, b - a, Stroke::new(if lifts { 4.0 } else { 2.5 }, if lifts { Color32::WHITE } else { Color32::from_rgb(110, 170, 255) }));
        }
    }

    fn chosen<'a>(&self, own: &'a [Own]) -> Option<&'a Own> {
        let p = self.world.picked.as_ref()?;
        own.iter().find(|o| o.point == p.point && (p.npc.is_none() || o.npc == p.npc))
    }

    fn wide(&self, o: &Own) -> f32 {
        RING.max(o.at.distance(self.world.view.camera.eye) * RING_FAR)
    }

    fn ring(&self, rect: Rect, o: &Own) -> Vec<Option<Pos2>> {
        let r = self.wide(o);
        (0..=48).map(|i| (i as f32 / 48.0 * std::f32::consts::TAU).sin_cos()).map(|(s, c)| self.world.view.camera.seen(rect, o.at + Vec3::new(s * r, c * r, 2.0))).collect()
    }

    fn arrow(&self, rect: Rect, o: &Own) -> Option<[Pos2; 2]> {
        let c = self.world.view.camera;
        // Above the name.
        let a = c.seen(rect, o.at + Vec3::Z * (o.tall + 14.0))? - vec2(0.0, 20.0);
        let b = c.seen(rect, o.at + Vec3::Z * (o.tall + 14.0 + self.wide(o)))? - vec2(0.0, 20.0);
        Some([a, if a.distance(b) < 26.0 { a - vec2(0.0, 26.0) } else { b }])
    }

    fn handle_at(&self, rect: Rect, o: &Own, p: Pos2) -> Option<Hold> {
        if self.arrow(rect, o).is_some_and(|[a, b]| apart(p, a, b) < TOUCH) {
            return Some(Hold::Lift(o.at.z, p.y));
        }
        let ring = self.ring(rect, o);
        ring.windows(2).any(|w| matches!(w, [Some(a), Some(b)] if apart(p, *a, *b) < TOUCH)).then_some(Hold::Turn)
    }

    /// What of the game is under the spot of the picture.
    fn under(&self, rect: Rect, p: Pos2) -> Option<super::Hit> {
        let v = &self.world.view;
        v.hit(v.camera.eye, v.camera.through(rect, p), 60_000.0)
    }

    /// Which of the author's is under the pointer. A flag is thin: near it will do.
    fn mine_at(&self, rect: Rect, own: &[Own], p: Pos2) -> Option<Picked> {
        let v = &self.world.view;
        let ahead = v.camera.through(rect, p);
        let wall = self.under(rect, p).map_or(f32::INFINITY, |h| h.at.distance(v.camera.eye));
        let met = own.iter().filter_map(|o| {
            let away = o.at.distance(v.camera.eye);
            let d = if o.model == FLAG {
                let (a, b) = (v.camera.seen(rect, o.at)?, v.camera.seen(rect, o.at + Vec3::Z * o.tall)?);
                (apart(p, a, b) < 10.0).then_some(away)?
            } else {
                super::meet(v.model(&o.model)?, &stood(o.at, o.yaw, [0.0; 4]).at, v.camera.eye, ahead, 60_000.0)?.0
            };
            (d < wall + 60.0).then_some((d, o))
        });
        met.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, o)| Picked { point: o.point.clone(), npc: o.npc.clone() })
    }

    fn mouse(&mut self, ui: &egui::Ui, rect: Rect, r: &egui::Response, own: &[Own]) {
        if self.world.view.cell.is_empty() || !self.world.view.ready() {
            return;
        }
        if r.is_pointer_button_down_on() {
            // What was written in the form is done.
            ui.memory_mut(|m| {
                if let Some(f) = m.focused() {
                    m.surrender_focus(f);
                }
            });
        }
        self.fly(ui, rect, r);
        let pointer = r.interact_pointer_pos().or(r.hover_pos());
        if self.window.is_some() {
            return;
        }
        if r.drag_started_by(PointerButton::Primary) && self.world.tool == Tool::Pick {
            // From where the button went down, not from where it was first seen to move.
            let from = ui.input(|i| i.pointer.press_origin()).or(pointer);
            self.world.hold = from.and_then(|p| {
                let handle = self.chosen(own).and_then(|o| self.handle_at(rect, o, p));
                handle.or_else(|| {
                    let mine = self.mine_at(rect, own, p)?;
                    let at = spot(self.book.points.get(&mine.point)?);
                    self.world.picked = Some(mine);
                    Some(Hold::Move(self.world.view.camera.seen(rect, at)? - p))
                })
            });
        }
        if let (Some(hold), Some(p)) = (self.world.hold, pointer) {
            self.held(rect, hold, p);
        }
        if self.world.hold.is_some() && !ui.input(|i| i.pointer.primary_down()) {
            self.world.hold = None;
        }
        if r.clicked() {
            if let Some(p) = pointer {
                self.click(rect, own, p, ui.input(|i| i.modifiers.shift));
            }
        }
        if ui.ctx().text_edit_focused() {
            return;
        }
        let key = |k: Key| ui.input(|i| i.key_pressed(k) && i.modifiers.is_none());
        if key(Key::Escape) {
            (self.world.tool, self.world.hold) = (Tool::Pick, None);
        }
        let Some(p) = self.world.picked.as_ref().and_then(|p| self.book.points.get(&p.point)).cloned() else { return };
        if key(Key::F) {
            self.world.view.look_at(&p.cell, spot(&p));
        }
        if key(Key::End) {
            let mut q = p.clone();
            self.drop_down(&mut q);
            self.book.points.insert(q.id.clone(), q);
        }
        if key(Key::Delete) {
            self.take_away();
        }
    }

    /// Move, turn or lift what is picked by the held button.
    fn held(&mut self, rect: Rect, hold: Hold, p: Pos2) {
        let Some(id) = self.world.picked.as_ref().map(|p| p.point.clone()) else { return };
        let Some(mut point) = self.book.points.get(&id).cloned() else { return };
        let c = self.world.view.camera;
        match hold {
            Hold::Move(from) => {
                let Some(hit) = self.under(rect, p + from) else { return };
                put(&mut point, self.world.view.stand(&hit));
            }
            Hold::Turn => {
                // Where the pointer is on the ring's own level.
                let ahead = c.through(rect, p);
                let k = (point.z - c.eye.z) / ahead.z;
                if !k.is_finite() || k <= 0.0 {
                    return;
                }
                let to = c.eye + ahead * k - spot(&point);
                point.yaw = turn(to.x.atan2(to.y).to_degrees());
            }
            Hold::Lift(z, y) => {
                let away = (spot(&point) - c.eye).dot(c.ahead()).max(1.0);
                let dot = 2.0 * (super::SEES.to_radians() * 0.5).tan() * away / rect.height();
                point.z = round(z + (y - p.y) * dot);
            }
        }
        if point.fits() {
            self.book.points.insert(id, point);
        }
    }

    fn click(&mut self, rect: Rect, own: &[Own], p: Pos2, more: bool) {
        let tool = self.world.tool.clone();
        let v = &self.world.view;
        if tool == Tool::Pick {
            self.world.picked = self.mine_at(rect, own, p);
            let hit = self.under(rect, p);
            let far = hit.as_ref().map_or(60_000.0, |h| h.at.distance(v.camera.eye));
            let whom = v.whom(v.camera.eye, v.camera.through(rect, p), far).map(|t| t.what.clone());
            self.world.about = whom.or(hit.and_then(|h| h.what)).filter(|w| !w.is_empty());
            return;
        }
        let Some(at) = self.under(rect, p).map(|h| v.stand(&h)) else { return };
        let yaw = turn(v.camera.yaw + 180.0);
        match &tool {
            Tool::NewNpc => {
                self.world.spot = Some((at, yaw));
                self.window = Some(Window::Pick(Picker::new(For::NewNpc)));
            }
            Tool::Put(key) => self.stand_at(key, at, yaw),
            _ => {
                let word = self.t("Point", "Точка");
                let name = (1..).map(|n| format!("{word} {n}")).find(|n| !self.book.points.values().any(|p| p.name.eq_ignore_ascii_case(n))).expect("a number is free");
                if let Some(id) = self.add_point(&name, at, yaw) {
                    self.world.picked = Some(Picked { point: id, npc: None });
                }
            }
        }
        // With Shift one puts several.
        if !(more && tool == Tool::Point) {
            self.world.tool = Tool::Pick;
        }
    }

    /// The camera by the mouse and the keys.
    fn fly(&mut self, ui: &egui::Ui, rect: Rect, r: &egui::Response) {
        let ctx = ui.ctx();
        let looks = r.dragged_by(PointerButton::Secondary) || (r.is_pointer_button_down_on() && ui.input(|i| i.pointer.secondary_down()));
        let inside = self.world.view.inside;
        let c = &mut self.world.view.camera;
        let moved = r.drag_delta();
        if looks {
            c.yaw = (c.yaw + moved.x * 0.18).rem_euclid(360.0);
            c.pitch = (c.pitch - moved.y * 0.18).clamp(-89.0, 89.0);
        }
        if r.dragged_by(PointerButton::Middle) {
            let k = if inside { 0.8 } else { 2.5 };
            c.eye += -c.right() * moved.x * k + c.right().cross(c.ahead()) * moved.y * k;
        }
        if r.hovered() {
            let wheel = ui.input(|i| i.smooth_scroll_delta.y);
            if wheel != 0.0 && looks {
                self.world.speed = (self.world.speed * (wheel * 0.004).exp()).clamp(0.1, 10.0);
            } else if wheel != 0.0 {
                let to = r.hover_pos().map_or(c.ahead(), |p| c.through(rect, p));
                c.eye += to * wheel * if inside { 1.0 } else { 4.0 };
            }
        }
        if !(looks || r.hovered() && !ctx.text_edit_focused()) || self.window.is_some() {
            return;
        }
        let (to, fast, dt) = ui.input(|i| {
            let on = |k: Key| f32::from(u8::from(i.key_down(k)));
            let free = !i.modifiers.command;
            ((Vec3::new(on(Key::D) - on(Key::A), on(Key::W) - on(Key::S), on(Key::E) - on(Key::Q))) * f32::from(u8::from(free)), i.modifiers.shift, i.stable_dt.min(0.05))
        });
        if to != Vec3::ZERO {
            let speed = self.world.speed * if inside { 350.0 } else { 1400.0 } * if fast { 4.0 } else { 1.0 };
            let way = (c.right() * to.x + c.ahead() * to.y + Vec3::Z * to.z).normalize_or_zero();
            c.eye += way * speed * dt;
            ctx.request_repaint();
        }
    }
}

/// One of the author's in the view.
struct Own {
    point: String,
    npc: Option<String>,
    name: String,
    at: Vec3,
    yaw: f32,
    model: String,
    tall: f32,
}
