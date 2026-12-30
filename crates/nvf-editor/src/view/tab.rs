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
use fnv_world::transform::{ref_angles, ref_rotation};
use glam::{Affine3A, Mat3, Vec3};
use nvf_quests::data;
use nvf_quests::model::{now, By, Npc, Record, ROUTE_MAX};
use nvf_quests::chests::Chest;
use nvf_quests::folder::Thing;
use nvf_quests::points::{Point, MOST};
use nvf_quests::graph::{Use, USED, USES_MAX};
use nvf_quests::rows::{self, Id, Row, Sort};
use nvf_quests::sites::Site;
use super::captures::{self, Part};
use super::chests::COLOUR as CHEST;
use super::sites::At;
use std::collections::BTreeMap;

/// What a click in the view does.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) enum Tool {
    #[default]
    Pick,
    Point,
    NewNpc,
    /// A new safe zone or respawn point.
    Rule(Sort),
    /// A part of the capture of that name, put by the click or taken from the game's things
    /// (`true`); no name: a new one.
    Capture(Option<String>, Part, bool),
    /// Give an NPC of the book its place.
    Put(String),
    /// One more point of an NPC's route.
    Stop(String),
    /// A new place for closed dungeons: where one comes in.
    Site,
    /// A spot of the place.
    Spot(String, At),
    /// A new container; one more like that of the book; one of the book that stands nowhere.
    NewChest,
    SameChest(String),
    PutChest(String),
    /// A thing of the game's for a quest's node to use.
    Use(String, String),
}

/// What the held button does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Hold {
    /// Move what is picked over what the pointer is on; how far the pointer took it from.
    Move(egui::Vec2),
    /// Move it along an axis: where it was, and how far along the pointer took it.
    Along(usize, Vec3, f32),
    /// Turn it about an axis: its three turns before, and how the pointer tells the new one.
    About(usize, [f32; 3], Grip),
    /// The edge of a safe zone, or a capture's.
    Edge,
}

impl Hold {
    fn handle(self) -> Option<Handle> {
        match self {
            Hold::Move(_) => None,
            Hold::Along(i, ..) => Some(Handle::Along(i)),
            Hold::About(i, ..) => Some(Handle::About(i)),
            Hold::Edge => Some(Handle::Edge),
        }
    }
}

/// What of the picked thing the pointer can take, by its axis.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Handle {
    Along(usize),
    About(usize),
    Edge,
}

/// How a ring is held.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Grip {
    /// By the pointer's place on the ring's level: the angle there when it was taken.
    Round(f32),
    /// The ring is seen from its edge: by the pointer's way along it, from where it was
    /// taken; so many points of the picture are a radian.
    Line(Pos2, egui::Vec2),
}

/// What is picked: a point, and the NPC standing there (or whose route goes there) when it
/// was picked by its body or name, or
/// the safe zone, respawn point or capture that is there. One of those on a reference of the
/// game has no point.
#[derive(Debug, Clone, PartialEq, Default)]
pub(super) struct Picked {
    pub point: String,
    pub npc: Option<String>,
    pub row: Option<Id>,
    /// The container that stands there.
    pub chest: Option<String>,
}

impl Picked {
    pub fn point(id: impl Into<String>) -> Picked {
        Picked { point: id.into(), ..Default::default() }
    }

    /// Whether this is what `o` shows.
    pub(super) fn is(&self, o: &Own) -> bool {
        self.point == o.point && (self.npc.is_none() || self.npc == o.npc) && (self.row.is_none() || self.row == o.row) && (self.chest.is_none() || self.chest == o.chest)
    }
}

/// The colour of the NPCs' names and routes.
const ROUTE: Color32 = Color32::from_rgb(150, 205, 255);

/// The rules that have a spot in the world, with what they are called here.
const SPOTS: [Sort; 3] = [Sort::Zone, Sort::Respawn, Sort::Capture];

type State = (BTreeMap<String, Point>, BTreeMap<String, Npc>, BTreeMap<Id, Row>, BTreeMap<String, Site>, BTreeMap<String, Chest>);

pub struct World {
    pub on: bool,
    pub view: Viewport,
    /// The game's folders are looked at anew: they may have changed.
    pub anew: bool,
    /// The camera has had its first place.
    pub(super) begun: bool,
    pub(super) tool: Tool,
    pub(super) picked: Option<Picked>,
    /// The place of dungeons whose card is on the right while no point is picked.
    pub site: Option<String>,
    /// The dungeon the next new place is for.
    pub(super) site_for: Option<String>,
    /// The place whose cell is looked through for a plugin's markers.
    pub(super) seeks: Option<String>,
    /// The marker the camera goes to once it is found.
    pub(super) marker: Option<String>,
    hold: Option<Hold>,
    /// How far the held handle has gone: units, or degrees.
    by: f32,
    find: String,
    /// The spot a new NPC or container is chosen for.
    pub(super) spot: Option<(Vec3, f32)>,
    /// The loot preset last given to a container: the next new one has it too.
    pub(super) loot: Option<String>,
    /// What was clicked that is not the author's.
    pub(super) about: Option<String>,
    /// The game's own speed of flight, times this.
    speed: f32,
    /// Where the camera goes once its place is known.
    later: Option<Picked>,
    /// The book as it was before what is being done now.
    pub(super) calm: Option<State>,
    pub(super) past: Vec<State>,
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
            site: None,
            site_for: None,
            seeks: None,
            marker: None,
            hold: None,
            by: 0.0,
            find: String::new(),
            spot: None,
            loot: None,
            about: None,
            speed: 1.0,
            later: None,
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

    /// The container that is picked.
    pub fn chest(&self) -> Option<&String> {
        self.picked.as_ref()?.chest.as_ref()
    }

    /// The container `from` has another id.
    pub fn chest_renamed(&mut self, from: &str, to: &str) {
        if let Some(c) = self.picked.as_mut().and_then(|p| p.chest.as_mut()).filter(|c| *c == from) {
            *c = to.to_string();
        }
    }

    /// The place `from` has another id.
    pub fn site_renamed(&mut self, from: &str, to: &str) {
        if let Some(s) = self.site.as_mut().filter(|s| *s == from) {
            *s = to.to_string();
        }
    }
}

fn round(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

/// The same turn between 0 and 360 degrees.
fn turn(yaw: f32) -> f32 {
    // The sum makes a minus nought (a ring turned back) plain nought: the card shows it.
    round(yaw.rem_euclid(360.0)) % 360.0 + 0.0
}

pub(super) fn spot(p: &Point) -> Vec3 {
    Vec3::new(p.x, p.y, p.z)
}

fn put(p: &mut Point, at: Vec3) {
    (p.x, p.y, p.z) = (round(at.x), round(at.y), round(at.z));
}

/// Something at `at` with a reference's three turns, in degrees; the last is the way it faces.
fn stood(at: Vec3, turns: [f32; 3], over: [f32; 4]) -> Stood {
    Stood { at: Affine3A::from_mat3_translation(turned(turns), at), over, near: None }
}

/// The turn a reference with these angles (degrees) has.
fn turned(turns: [f32; 3]) -> Mat3 {
    Mat3::from_cols_array(&ref_rotation(turns.map(f32::to_radians))).transpose()
}

/// The angles of what had the turns `was` and is turned by `by` degrees about the world's
/// axis `i`, clockwise as the game counts.
fn turn_by(was: [f32; 3], i: usize, by: f32) -> [f32; 3] {
    let m = Mat3::from_axis_angle(AXES[i], -by.to_radians()) * turned(was);
    let [x, y, z] = ref_angles(&m.transpose().to_cols_array()).map(f32::to_degrees);
    [lean(x), lean(y), turn(z)]
}

/// The same lean between -180 and 180 degrees.
fn lean(v: f32) -> f32 {
    let v = turn(v);
    if v > 180.0 { round(v - 360.0) } else { v }
}

/// The world's axes: east, north, up.
const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];
const NAMES: [&str; 3] = ["X", "Y", "Z"];
const AXIS: [Color32; 3] = [Color32::from_rgb(240, 85, 80), Color32::from_rgb(110, 215, 85), Color32::from_rgb(95, 155, 255)];

/// The two axes a ring about axis `i` goes through, right-handed.
fn across(i: usize) -> [Vec3; 2] {
    [AXES[(i + 1) % 3], AXES[(i + 2) % 3]]
}

/// How far along `axis` from `at` the way `ahead` from `eye` passes it nearest; `None`: they
/// go the same way, or that is behind the eye.
fn along(eye: Vec3, ahead: Vec3, at: Vec3, axis: Vec3) -> Option<f32> {
    let (w, b) = (at - eye, axis.dot(ahead));
    let t = (b * ahead.dot(w) - axis.dot(w)) / (1.0 - b * b);
    (1.0 - b * b > 0.001 && ahead.dot(w) + t * b > 0.0).then_some(t)
}

/// The angle (radians, right-handed about axis `i`) at which the way `ahead` from `eye` meets
/// the level of the ring round `at`.
fn about(eye: Vec3, ahead: Vec3, at: Vec3, i: usize) -> Option<f32> {
    let k = (at - eye).dot(AXES[i]) / ahead.dot(AXES[i]);
    let ([x, y], to) = (across(i), eye + ahead * k - at);
    (k.is_finite() && k > 0.0).then(|| to.dot(y).atan2(to.dot(x)))
}

/// The rings' size close by; far off they grow, to stay big enough to take. An arrow is so
/// many times as long.
const RING: f32 = 46.0;
const RING_FAR: f32 = 0.09;
const LONG: f32 = 1.5;
/// A ring whose level leans less than this to the way the pointer looks (the sine) is held
/// along its line.
const EDGE_ON: f32 = 0.25;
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
        ui.selectable_value(&mut on, 2, self.t("Server", "Сервер")).on_hover_text(self.t("The server's rules: loot, merchants, events, safe zones, respawn and capture points", "Правила сервера: лут, торговцы, события, safe zones, точки respawn и захвата"));
        self.rules.on = on == 2;
        self.world.on = on == 1;
        if was != self.world.on {
            self.world.settle();
            self.world.tool = Tool::Pick;
            self.world.site_for = None;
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
        self.go_to(Picked::point(id));
    }

    pub(super) fn go_to(&mut self, p: Picked) {
        match self.place_of(&p) {
            Some(Some((cell, at))) => self.world.view.look_at(&cell, at),
            // The reader is still looking for it.
            None => self.world.later = Some(p.clone()),
            Some(None) => {}
        }
        self.world.picked = Some(p);
    }

    /// Where the picked is, once that is known; `Some(None)`: nowhere.
    fn place_of(&mut self, p: &Picked) -> Option<Option<(String, Vec3)>> {
        if let Some(at) = self.book.points.get(&p.point) {
            return Some(Some((at.cell.clone(), spot(at))));
        }
        let r = p.row.as_ref().and_then(|id| Some((id.0, self.book.rows.get(id)?)));
        let place = r.and_then(|(sort, r)| if sort == Sort::Capture { App::capture_reference(r) } else { Some(r.text("place").trim()).filter(|p| !p.is_empty()) });
        let Some(place) = place else { return Some(None) };
        let at = self.world.view.stands(place)?;
        Some(at.map(|(cell, at)| (cell.clone(), Vec3::from(*at))))
    }

    /// The safe zones, respawn points and captures of the book.
    fn spots(&self) -> BTreeMap<Id, Row> {
        self.book.rows.iter().filter(|((s, _), _)| SPOTS.contains(s)).map(|(i, r)| (i.clone(), r.clone())).collect()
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
            self.world.view.sights = super::Sights { grass: self.shows("grass"), far: self.shows("far"), shade: self.shows("shade") };
            self.world.view.show_people(self.shows("people"));
            let source = self.source();
            self.world.view.read(source, ui.ctx());
        }
        if self.world.view.heard() {
            ui.ctx().request_repaint();
        }
        self.begin();
        self.steps(ui);
        self.still_there();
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

    /// Whether the author has it shown.
    fn shows(&self, what: &str) -> bool {
        !self.settings.hidden.split(' ').any(|w| w == what)
    }

    fn show(&mut self, what: &str, on: bool) {
        let mut hidden: Vec<&str> = self.settings.hidden.split(' ').filter(|w| !w.is_empty() && *w != what).collect();
        if !on {
            hidden.push(what);
        }
        self.settings.hidden = hidden.join(" ");
        self.keep_settings();
    }

    /// What is picked may be gone, or stand elsewhere; the camera may have to go there yet.
    fn still_there(&mut self) {
        if let Some(mut p) = self.world.picked.take() {
            let row = p.row.as_ref().map(|id| self.book.rows.get(id));
            match (row, &p.row) {
                // Any of its parts may be the one.
                (Some(Some(r)), Some(id)) if id.0 == Sort::Capture => {
                    if !r.points().any(|at| at == p.point) {
                        p = self.capture_picked(id);
                    }
                }
                (Some(Some(r)), _) => p.point = r.text("point").to_string(),
                _ => {}
            }
            let row = p.row.as_ref().map(|id| self.book.rows.get(id));
            // One taken away by a step back leaves its point no better.
            p.chest = p.chest.filter(|c| self.book.chests.contains_key(c));
            let gone = matches!(row, Some(None)) || (p.row.is_none() && !self.book.points.contains_key(&p.point));
            self.world.picked = (!gone).then_some(p);
        }
        self.sites_still_there();
        if let Some(p) = self.world.later.take() {
            if self.world.picked.as_ref() == Some(&p) {
                self.go_to(p);
            }
        }
    }

    /// What the steps back and on are between.
    pub(super) fn state(&self) -> State {
        (self.book.points.clone(), self.book.npcs.clone(), self.spots(), self.book.sites.clone(), self.book.chests.clone())
    }

    /// Note what was done, once it is done, and go back or on by the keys.
    fn steps(&mut self, ui: &egui::Ui) {
        let now = self.state();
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

    pub(super) fn step(&mut self, back: bool) {
        let w = &mut self.world;
        let Some(to) = (if back { &mut w.past } else { &mut w.again }).pop() else { return };
        let from = w.calm.replace(to.clone());
        (if back { &mut w.again } else { &mut w.past }).extend(from);
        (self.book.points, self.book.npcs, self.book.sites, self.book.chests) = (to.0, to.1, to.3, to.4);
        self.book.rows.retain(|(s, _), _| !SPOTS.contains(s));
        self.book.rows.extend(to.2);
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
                for (sort, name, about) in [
                    (Sort::Zone, self.t("+ Safe zone", "+ Safe zone"), self.t("Click its middle, then drag its edge", "Кликни, где середина, потом потяни за край")),
                    (Sort::Respawn, self.t("+ Respawn", "+ Respawn"), self.t("Click where a killed player comes back", "Кликни, где появится убитый игрок")),
                ] {
                    let kept = self.kept_there(sort);
                    let r = ui.add_enabled(kept, egui::Button::selectable(tool == Tool::Rule(sort), name));
                    let r = r.on_disabled_hover_text(self.t("The server keeps no such rules yet: the page Server tells how to turn them on", "Сервер пока не ведёт такие правила: на странице «Сервер» написано, как включить"));
                    if r.on_hover_text(about).clicked() {
                        self.world.tool = Tool::Rule(sort);
                    }
                }
                let kept = self.kept_there(Sort::Capture);
                let r = ui.add_enabled(kept, egui::Button::selectable(matches!(tool, Tool::Capture(..)), self.t("+ Capture point", "+ Точка захвата")));
                let r = r.on_disabled_hover_text(self.t("The server keeps no such rules yet: the page Server tells how to turn them on", "Сервер пока не ведёт такие правила: на странице «Сервер» написано, как включить"));
                if r.on_hover_text(self.t("For factions: click where its terminal stands, then its chest, then drag the zone's edge", "Для фракций: кликни, где терминал, потом где ящик, затем потяни край зоны")).clicked() {
                    self.world.tool = Tool::Capture(None, Part::Terminal, false);
                }
                let (kept, games) = (self.kept_there(Sort::Loot), self.game.is_some());
                let r = ui.add_enabled(kept && games, egui::Button::selectable(matches!(tool, Tool::NewChest | Tool::SameChest(_) | Tool::PutChest(_)), self.t("+ Container", "+ Контейнер")));
                let r = r.on_disabled_hover_text(if kept { self.t("The game's data is not read: set its folder in the settings", "Данные игры не прочитаны: укажи папку в настройках") } else { self.t("The server keeps no loot presets yet: the page Server tells how to turn them on", "Сервер пока не ведёт loot presets: на странице «Сервер» написано, как включить") });
                if r.on_hover_text(self.t("Click where it stands, choose the container, then its loot preset on the right", "Кликни, где он стоит, выбери контейнер, а справа его loot preset")).clicked() {
                    self.world.tool = Tool::NewChest;
                }
                // The route of whom is picked.
                let who = self.world.picked.as_ref().and_then(|p| p.npc.clone()).filter(|k| self.book.npcs.get(k).and_then(|n| n.body.as_ref()).is_some_and(|b| b.route.len() < ROUTE_MAX));
                let r = ui.add_enabled(who.is_some(), egui::Button::selectable(matches!(tool, Tool::Stop(_)), self.t("+ Patrol", "+ Патруль")));
                let r = r.on_disabled_hover_text(self.t("Pick an NPC of yours first", "Сначала выбери своего NPC"));
                if r.on_hover_text(self.t("Click where the NPC goes next; with Shift several points one after another", "Кликни, куда NPC идёт дальше; с Shift несколько точек подряд")).clicked() {
                    self.world.tool = who.map_or(Tool::Pick, Tool::Stop);
                }
                let about = self.t("A place for closed dungeons: open its cell and click where one comes in", "Место для закрытого данжа: открой его cell и кликни, где вход");
                if ui.selectable_label(tool == Tool::Site, self.t("+ Dungeon place", "+ Место данжа")).on_hover_text(about).clicked() {
                    self.world.tool = Tool::Site;
                }
            });
            ui.separator();
            for (back, name, key, on) in [(true, self.t("Undo", "Отменить"), "Ctrl+Z", !self.world.past.is_empty()), (false, self.t("Redo", "Вернуть"), "Ctrl+Y", !self.world.again.is_empty())] {
                if ui.add_enabled(on, egui::Button::new(name)).on_hover_text(key).clicked() {
                    self.step(back);
                }
            }
            ui.separator();
            let stays = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            egui::containers::menu::MenuButton::new(self.t("Shown", "Вид")).config(stays).ui(ui, |ui| self.sights(ui));
            ui.menu_button("?", |ui| {
                for (key, what) in [
                    (self.t("right button + mouse", "правая кнопка + мышь"), self.t("look around", "смотреть вокруг")),
                    ("W A S D, Q E", self.t("fly, down and up", "лететь, вниз и вверх")),
                    ("Shift", self.t("faster", "быстрее")),
                    (self.t("wheel", "колесо"), self.t("nearer and further; with the right button held: the speed", "ближе и дальше; с зажатой правой кнопкой: скорость")),
                    (self.t("middle button", "средняя кнопка"), self.t("move the camera sideways", "двигать камеру вбок")),
                    (self.t("arrows X, Y, Z", "стрелки X, Y, Z"), self.t("move what is picked along one axis: east, north, up", "двигать выбранное по одной оси: восток, север, вверх")),
                    (self.t("rings", "кольца"), self.t("turn it about the axis of that colour; people and points only about Z", "крутить вокруг оси того же цвета; людей и точки только вокруг Z")),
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

    /// What of the world is shown, and how far.
    fn sights(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let mut reach = self.world.view.reach;
            ui.add(egui::DragValue::new(&mut reach).range(1..=5).speed(0.05).suffix(" cells"));
            self.world.view.reach = reach;
            ui.label(self.t("each way with everything in them", "во все стороны целиком"));
        })
        .response
        .on_hover_text(self.t("More is slower", "Больше значит медленнее"));
        let v = &mut self.world.view;
        let (mut s, mut people) = (v.sights, v.people);
        let mut changed = None;
        for (what, on, name) in [
            ("grass", &mut s.grass, self.t("grass", "трава")),
            ("far", &mut s.far, self.t("the land far off", "дальняя земля")),
            ("shade", &mut s.shade, self.t("shadows", "тени")),
            ("people", &mut people, self.t("the game's NPCs", "NPC игры")),
        ] {
            if ui.checkbox(on, name).changed() {
                changed = Some((what, *on));
            }
        }
        if let Some((what, on)) = changed {
            self.world.view.sights = s;
            self.world.view.show_people(people);
            self.show(what, on);
        }
    }

    pub(super) fn sort_colour(sort: Sort) -> Color32 {
        match sort {
            Sort::Zone => Color32::from_rgb(90, 215, 235),
            Sort::Capture => Color32::from_rgb(255, 205, 80),
            _ => Color32::from_rgb(225, 140, 255),
        }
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
        let mut site = None;
        let mut put_chest = None;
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
                            go = Some(Picked { point, npc: Some(n.key.clone()), ..Default::default() });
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
            let kept: Vec<Sort> = SPOTS.into_iter().filter(|s| self.kept_there(*s)).collect();
            for sort in kept {
                ui.add_space(4.0);
                ui.label(RichText::new(self.sort_name(sort)).small().strong());
                let mut any = false;
                for (name, r) in rows::of(&self.book.rows, sort).filter(|(n, _)| fits(n)) {
                    any = true;
                    let id = (sort, name.clone());
                    let on = picked.as_ref().is_some_and(|p| p.row.as_ref() == Some(&id));
                    if sort == Sort::Capture {
                        let wrong = self.problems.iter().any(|p| p.error && p.row.as_ref() == Some(&id));
                        let text = RichText::new(self.capture_called(name));
                        if ui.push_id(("capture", name), |ui| ui.selectable_label(on, if wrong { text.color(RED) } else { text })).inner.on_hover_text(name).clicked() {
                            go = Some(self.capture_picked(&id));
                        }
                        continue;
                    }
                    let place = r.text("place").trim();
                    let lost = if r.has("point") { !self.book.points.contains_key(r.text("point")) } else { r.has("place") && self.world.view.stands(place) == Some(None) };
                    let about = if lost {
                        self.t("The game has no such place", "В игре нет такого места").to_string()
                    } else if r.has("cell") {
                        format!("{} {}", self.t("the whole cell", "вся ячейка"), r.text("cell"))
                    } else {
                        place.to_string()
                    };
                    let text = RichText::new(name);
                    let b = ui.selectable_label(on, if lost { text.color(RED) } else { text });
                    if (if about.is_empty() { b } else { b.on_hover_text(about) }).clicked() {
                        go = Some(Picked { point: r.text("point").to_string(), row: Some(id), ..Default::default() });
                    }
                }
                if !any {
                    ui.label(RichText::new(self.t("none", "нет")).weak().small());
                }
            }
            ui.add_space(4.0);
            let (to, put) = self.chest_list(ui, &fits);
            go = to.or(go.take());
            put_chest = put;
            ui.add_space(4.0);
            site = self.site_list(ui, &fits);
            ui.add_space(4.0);
            ui.label(RichText::new(self.t("Points", "Точки")).small().strong());
            let mut any = false;
            // Where one of those above stands is told by them.
            let theirs = self.book.npcs.values().filter_map(|n| n.body.as_ref()).flat_map(|b| b.points()).map(String::as_str);
            let theirs: Vec<&str> = theirs.chain(self.book.rows.iter().filter(|((s, _), _)| SPOTS.contains(s)).flat_map(|(_, r)| r.points())).chain(self.book.sites.values().flat_map(Site::points)).chain(self.book.chests.values().map(|c| c.point.as_str())).collect();
            for p in self.book.points.values().filter(|p| !theirs.contains(&p.id.as_str()) && fits(&format!("{} {} {}", p.name, p.place, p.cell))) {
                any = true;
                let on = picked.as_ref().is_some_and(|s| s.point == p.id && s.npc.is_none() && s.row.is_none());
                let lost = self.world.view.ready() && !self.world.view.knows(&p.cell);
                let text = RichText::new(&p.name);
                let about = format!("{} ({})\n{} {}", self.world.view.name_of(&p.cell), p.cell, p.author, p.made);
                if ui.selectable_label(on, if lost { text.color(RED) } else { text }).on_hover_text(if lost { self.t("The game has no such place", "В игре нет такого места").to_string() } else { about }).clicked() {
                    go = Some(Picked::point(&p.id));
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
            let cell = p.row.as_ref().and_then(|id| self.book.rows.get(id)).filter(|r| r.has("cell")).map(|r| r.text("cell").trim().to_lowercase());
            let place = cell.and_then(|c| self.world.view.places.iter().find(|p| p.edid.to_lowercase() == c || p.cell.to_lowercase() == c)).cloned();
            self.go_to(p);
            if let Some(p) = place {
                self.world.view.open(&p);
            }
        }
        if let Some(id) = site {
            self.show_site(&id);
        }
        if let Some(key) = place_it {
            self.world.tool = Tool::Put(key);
        }
        if let Some(id) = put_chest {
            self.world.tool = Tool::PutChest(id);
        }
    }

    /// What is picked, by its numbers.
    fn picked_form(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let Some(picked) = self.world.picked.clone() else {
            if let Some(id) = self.world.site.clone() {
                return self.site_form(ui, &id);
            }
            ui.label(RichText::new(self.t("Nothing is picked", "Ничего не выбрано")).weak());
            ui.add_space(6.0);
            ui.label(RichText::new(self.t("Choose a place on the left. Hold the right button to look around, fly with W A S D. The buttons with a plus above put one where you click; then drag it, or move it by its arrows X, Y, Z and turn it by its rings. A safe zone is made wider by its edge.", "Выбери место слева. С зажатой правой кнопкой смотри вокруг, летай на W A S D. Кнопки с плюсом сверху ставят туда, куда кликнешь; потом переноси мышью или двигай за стрелки X, Y, Z и крути за кольца. Safe zone растягивается за край.")).weak());
            if let Some(a) = &self.world.about {
                ui.add_space(8.0);
                ui.label(self.t("There is", "Там"));
                ui.label(RichText::new(a).monospace());
            }
            return;
        };
        let there = self.book.points.get(&picked.point).cloned();
        if let Some(id) = picked.row.clone().filter(|id| id.0 == Sort::Capture) {
            return self.capture_card(ui, &id, there);
        }
        if picked.row.is_some() {
            self.row_form(ui, &picked);
        }
        let Some(mut p) = there else { return };
        egui::ScrollArea::vertical().id_salt("picked form").auto_shrink([false, false]).show(ui, |ui| {
            if let Some(key) = &picked.npc {
                ui.heading(self.called(key));
                ui.label(RichText::new(format!("NPC {key}")).weak().small());
                if let Some(b) = self.book.npcs.get(key).and_then(|n| n.body.as_ref()).filter(|b| !b.route.is_empty()) {
                    let at: Vec<String> = b.points().enumerate().filter(|(_, p)| **p == picked.point).map(|(i, _)| (i + 1).to_string()).collect();
                    ui.label(format!("{} {} / {}, {} {} {}", self.t("Point of its route", "Точка маршрута"), at.join(", "), b.points().count(), self.t("stands", "стоит"), b.wait, self.t("s", "с")));
                }
                let (edid, wear) = self.seen_as(key);
                let name = super::world::own_body(&edid, &wear);
                if let Some(why) = self.world.view.body_problem(&name) {
                    ui.label(RichText::new(format!("{}: {why}", self.t("Its body is not shown", "Тело не показать"))).color(AMBER).small());
                }
                if ui.button(self.t("Open its card", "Открыть карточку")).clicked() {
                    (self.npc, self.item) = (Some(key.clone()), None);
                    self.world.on = false;
                    self.world.settle();
                }
                ui.add_space(4.0);
            }
            if let Some(id) = &picked.chest {
                self.chest_form(ui, id, &mut p);
            }
            self.site_of_point(ui, &p.id);
            head(ui, self.t("Point", "Точка"));
            // Where only the rule or the container goes by the point, its name is theirs.
            let lone = picked.row.is_none() && picked.chest.is_none();
            if lone || self.book.by_point(&p.id).nth(1).is_some() {
                row(ui, self.t("Name", "Имя"), |ui| ui.add(egui::TextEdit::singleline(&mut p.name).id_salt(&p.id).desired_width(170.0)));
            }
            self.point_numbers(ui, &mut p, !picked.row.as_ref().is_some_and(|r| r.0 == Sort::Zone), picked.chest.is_some());
            ui.horizontal_wrapped(|ui| {
                self.point_moves(ui, &mut p);
                let away = if picked.npc.is_some() { self.t("Take away from here", "Убрать отсюда") } else { self.t("Delete", "Удалить") };
                if ui.button(RichText::new(away).color(RED)).on_hover_text("Delete").clicked() {
                    self.take_away();
                }
            });
            ui.add_space(6.0);
            let users: Vec<(Thing, String)> = self
                .book
                .by_point(&picked.point)
                .filter(|by| !matches!(by, By::Row(id) if picked.row.as_ref() == Some(*id)))
                .filter(|by| !matches!(by, By::Chest(c) if picked.chest.as_ref() == Some(&c.id)))
                .map(|by| match by {
                    By::Quest(q) => (Thing::Quest(q.id.clone()), self.quest_name(&q.id, None)),
                    By::Npc(n) => (Thing::Npc(n.key.clone()), format!("NPC {}", self.called(&n.key))),
                    By::Row(id) => (Thing::Row(id.clone()), self.rule_called(id)),
                    By::Site(s) => (Thing::Site(s.id.clone()), format!("{} {}", self.t("place", "место"), self.site_called(&s.id))),
                    By::Chest(c) => (Thing::Chest(c.id.clone()), format!("{} {}", self.t("container", "контейнер"), self.chest_called(&c.id))),
                })
                .collect();
            if lone || !users.is_empty() {
                head(ui, self.t("Who goes by it", "Кто ею пользуется"));
            }
            if users.is_empty() && lone {
                ui.label(RichText::new(self.t("nobody yet: choose it in a step of a quest or in an NPC's card", "пока никто: выбери её в шаге квеста или в карточке NPC")).weak().small());
            }
            for (what, name) in users {
                if ui.link(name).clicked() {
                    if let Thing::Site(id) = &what {
                        self.world.site = Some(id.clone());
                        self.world.picked = None;
                        continue;
                    }
                    if let Thing::Chest(id) = &what {
                        self.world.picked = Some(Picked { chest: Some(id.clone()), ..Picked::point(&picked.point) });
                        continue;
                    }
                    match what {
                        Thing::Quest(id) => (self.selected, self.npc, self.item) = (Some(id), None, None),
                        Thing::Npc(key) => (self.npc, self.item) = (Some(key), None),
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

    fn point_numbers(&self, ui: &mut egui::Ui, p: &mut Point, faces: bool, leans: bool) {
        row(ui, self.t("Place", "Место"), |ui| ui.label(self.world.view.name_of(&p.cell)).on_hover_text(&p.cell));
        for (name, v) in [("X", &mut p.x), ("Y", &mut p.y), ("Z", &mut p.z)] {
            row(ui, name, |ui| ui.add(egui::DragValue::new(v).speed(1.0).max_decimals(1)));
        }
        if faces {
            row(ui, self.t("Faces", "Смотрит"), |ui| ui.add(egui::DragValue::new(&mut p.yaw).speed(1.0).suffix("°").max_decimals(1)));
        }
        p.yaw = turn(p.yaw);
        if leans {
            for (name, v) in [(self.t("Leans about X", "Наклон по X"), &mut p.lean_x), (self.t("Leans about Y", "Наклон по Y"), &mut p.lean_y)] {
                row(ui, name, |ui| ui.add(egui::DragValue::new(v).speed(1.0).suffix("°").max_decimals(1)));
                *v = lean(*v);
            }
            if (p.lean_x != 0.0 || p.lean_y != 0.0) && ui.button(self.t("Set upright", "Выпрямить")).clicked() {
                (p.lean_x, p.lean_y) = (0.0, 0.0);
            }
        }
        ui.add_space(4.0);
    }

    fn point_moves(&mut self, ui: &mut egui::Ui, p: &mut Point) {
        if ui.button(self.t("On the floor", "На пол")).on_hover_text("End").clicked() {
            self.drop_down(p);
        }
        if ui.button(self.t("Look at it", "Показать")).on_hover_text("F").clicked() {
            self.world.view.look_at(&p.cell, spot(p));
        }
    }

    /// The card of the capture that is picked, with the numbers of the part at the point.
    fn capture_card(&mut self, ui: &mut egui::Ui, id: &Id, there: Option<Point>) {
        let Some(was) = self.book.rows.get(id).cloned() else { return };
        let (mut r, mut act, mut to, mut p) = (was.clone(), None, None, there.clone());
        egui::ScrollArea::vertical().id_salt(("capture card", &id.1)).auto_shrink([false, false]).show(ui, |ui| {
            ui.push_id(&id.1, |ui| {
                ui.label(RichText::new(self.sort_name(id.0)).color(Self::sort_colour(id.0)).strong());
                self.capture_fields(ui, &mut r, &mut act);
                to = self.rule_name(ui, id);
                if let Some(p) = &mut p {
                    head(ui, &p.name);
                    self.point_numbers(ui, p, true, captures::chest_at(&r, &p.id));
                    ui.horizontal_wrapped(|ui| self.point_moves(ui, p));
                }
                ui.add_space(8.0);
                if ui.button(RichText::new(self.t("Delete the capture point", "Удалить точку захвата")).color(RED)).clicked() {
                    self.drop_capture(id);
                    self.world.picked = None;
                }
            });
        });
        // It may have been deleted, and its place chosen anew.
        if r != was && self.book.rows.get(id) == Some(&was) {
            self.book.rows.insert(id.clone(), r);
        }
        if let (Some(p), Some(was)) = (p, there) {
            if let Some(at) = self.book.points.get_mut(&p.id).filter(|at| p != was && **at == was && p.fits()) {
                *at = p;
            }
        }
        if let Some(act) = act {
            self.capture_act(id, act);
        }
        if let Some(to) = to {
            let name = self.book.rename_row(id, &to);
            if let Some(p) = self.world.picked.as_mut().filter(|p| p.row.as_ref() == Some(id)) {
                p.row = Some((id.0, name));
            }
        }
    }

    /// The safe zone or respawn point that is picked.
    fn row_form(&mut self, ui: &mut egui::Ui, picked: &Picked) {
        let Some(id) = picked.row.clone() else { return };
        let Some(mut r) = self.book.rows.get(&id).cloned() else { return };
        ui.label(RichText::new(self.sort_name(id.0)).color(Self::sort_colour(id.0)).strong());
        ui.add_space(2.0);
        let to = ui.push_id(&id.1, |ui| self.rule_name(ui, &id)).inner;
        if let Some(mut wide) = radius(&id, &r) {
            row(ui, self.t("Radius", "Радиус"), |ui| {
                if ui.add(egui::DragValue::new(&mut wide).range(1.0..=100_000.0).speed(10.0).max_decimals(0)).on_hover_text(self.t("In the game's units: 100 is about a metre and a half. Its edge in the view can be dragged", "В единицах игры: 100 это примерно полтора метра. Край в окне можно тянуть мышью")).changed() {
                    r.set("radius", &format!("{wide:.0}"));
                }
            });
        }
        let on = |key: &str| r.has(key).then(|| r.text(key).to_string());
        if let Some(cell) = on("cell") {
            ui.label(format!("{} {cell}", self.t("It is the whole cell", "Это вся ячейка")));
        } else if let Some(place) = on("place") {
            ui.label(format!("{} {place}", self.t("It is where the game's reference is:", "Она там, где ссылка игры:")));
            match self.world.view.stands(place.trim()) {
                Some(None) => _ = ui.label(RichText::new(self.t("The game has no such place", "В игре нет такого места")).color(RED)),
                None => _ = ui.label(RichText::new(self.t("looking for it…", "ищу её…")).weak()),
                _ if id.0 == Sort::Zone && !r.has("radius") => _ = ui.label(RichText::new(self.t("Its size is the reference's own, not shown here", "Размер у неё свой, от ссылки, здесь его не видно")).weak().small()),
                _ => {}
            }
        } else if !self.book.points.contains_key(&picked.point) {
            ui.label(RichText::new(self.t("It has no place yet: choose one in its card", "У неё ещё нет места: выбери его в карточке")).color(AMBER));
        }
        let mut card = false;
        ui.horizontal_wrapped(|ui| {
            card = ui.button(self.t("Open its card", "Открыть карточку")).clicked();
            // With a point the buttons below do.
            if picked.point.is_empty() {
                if ui.button(self.t("Look at it", "Показать")).on_hover_text("F").clicked() {
                    self.go_to(picked.clone());
                }
                if ui.button(RichText::new(self.t("Delete", "Удалить")).color(RED)).on_hover_text("Delete").clicked() {
                    self.take_away();
                }
            }
        });
        ui.add_space(4.0);
        if let Some(there) = self.book.rows.get_mut(&id).filter(|t| **t != r) {
            *there = r;
        }
        if let Some(to) = to {
            let name = self.book.rename_row(&id, &to);
            if self.book.by_point(&picked.point).count() == 1 {
                if let Some(p) = self.book.points.get_mut(&picked.point) {
                    p.name.clone_from(&name);
                }
            }
            self.world.picked = Some(Picked { row: Some((id.0, name)), ..picked.clone() });
        }
        if card {
            self.show_rule(&id);
            self.world.settle();
        }
    }

    fn drop_down(&self, p: &mut Point) {
        if let Some(z) = self.world.view.floor(spot(p), 40.0) {
            p.z = round(z);
        }
    }

    /// Take away what is picked: a point nobody goes by, or an NPC from its place (and the
    /// place with it when no one else needs it); a rule or a container goes with its point
    /// likewise.
    pub(super) fn take_away(&mut self) {
        let Some(p) = self.world.picked.clone() else { return };
        if let Some(id) = p.row.as_ref().filter(|id| id.0 == Sort::Capture) {
            self.capture_away(id, &p.point);
            self.world.picked = self.book.rows.contains_key(id).then(|| self.capture_picked(id));
            return;
        }
        if let Some(b) = p.npc.as_ref().and_then(|k| self.book.npcs.get_mut(k)).and_then(|n| n.body.as_mut()) {
            // One point of its route goes, and what comes after it is next; without a route
            // it is put away.
            b.route.retain(|r| *r != p.point);
            if b.point == p.point {
                b.point = if b.route.is_empty() { String::new() } else { b.route.remove(0) };
            }
        }
        if let Some(id) = &p.row {
            self.book.rows.remove(id);
        }
        if let Some(id) = &p.chest {
            self.book.chests.remove(id);
        }
        // A spot of a place alone goes from it too.
        let lone = p.npc.is_none() && p.row.is_none() && p.chest.is_none();
        if lone && self.book.by_point(&p.point).all(|by| matches!(by, By::Site(_))) {
            self.book.sites.values_mut().for_each(|s| s.forget(&p.point));
        }
        let used = self.book.by_point(&p.point).next().is_some();
        if !used {
            self.book.points.remove(&p.point);
        } else if lone {
            self.said = Some((false, self.t("The point is in use: see on the right by whom", "Точкой пользуются: справа видно, кто").to_string()));
            return;
        }
        self.world.picked = None;
    }

    /// A new point there; `None`: there are too many.
    pub(super) fn add_point(&mut self, name: &str, at: Vec3, yaw: f32) -> Option<String> {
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
        (self.npc, self.item) = (None, None);
    }

    fn stand_at(&mut self, key: &str, at: Vec3, yaw: f32) {
        let name = self.called(key);
        let Some(id) = self.add_point(&name, at, yaw) else { return };
        if let Some(b) = self.book.npcs.get_mut(key).and_then(|n| n.body.as_mut()) {
            b.point.clone_from(&id);
        }
        self.world.picked = Some(Picked { point: id, npc: Some(key.to_string()), ..Default::default() });
    }

    /// A new point of the route of `key`: after the one that is picked, or the last.
    fn add_stop(&mut self, key: &str, at: Vec3, yaw: f32) {
        let after = self.world.picked.as_ref().filter(|p| p.npc.as_deref() == Some(key)).map(|p| p.point.clone());
        let Some(n) = self.book.npcs.get(key).and_then(|n| n.body.as_ref()).map(|b| b.route.len()).filter(|n| *n < ROUTE_MAX) else { return };
        let Some(id) = self.add_point(&format!("{} {}", self.called(key), n + 2), at, yaw) else { return };
        let Some(b) = self.book.npcs.get_mut(key).and_then(|n| n.body.as_mut()) else { return };
        if b.route.is_empty() {
            (b.wander, b.wait) = (0, if b.wait > 0 { b.wait } else { crate::npc::WAIT });
        }
        let i = after.and_then(|a| b.route.iter().rposition(|r| *r == a)).map_or(n, |i| i + 1);
        b.route.insert(i, id.clone());
        self.world.picked = Some(Picked { point: id, npc: Some(key.to_string()), ..Default::default() });
    }

    /// A new safe zone or respawn point there.
    fn add_spot(&mut self, sort: Sort, at: Vec3, yaw: f32) {
        let name = self.new_rule_name(sort);
        let Some(point) = self.add_point(&name, at, yaw) else { return };
        let mut r = Row::with(&[("point", &[&point]), ("name", &[&name])]);
        if sort == Sort::Zone {
            // A room is small, a camp is not.
            r.set("radius", if self.world.view.inside { "500" } else { "1000" });
        }
        let id = (sort, name);
        self.book.rows.insert(id.clone(), r);
        self.world.picked = Some(Picked { point, row: Some(id), ..Default::default() });
    }

    /// Whom an NPC of the book looks like, and what it has on.
    fn seen_as(&self, key: &str) -> (String, Vec<String>) {
        let b = self.book.npcs.get(key).and_then(|n| n.body.as_ref());
        b.map(|b| (b.like.edid.clone(), b.items.iter().map(|i| i.edid.clone()).collect())).unwrap_or_default()
    }

    /// What of the author's is where the camera is: each point with the NPCs standing at it,
    /// the safe zones, the respawn points and the containers.
    pub(super) fn own_here(&mut self) -> Vec<Own> {
        let mut out: Vec<Own> = Vec::new();
        let npcs: Vec<(String, String)> = self.book.npcs.values().filter_map(|n| Some((n.key.clone(), n.body.as_ref()?.point.clone()))).collect();
        for p in self.book.points.values().filter(|p| p.cell.eq_ignore_ascii_case(&self.world.view.cell)).cloned().collect::<Vec<_>>() {
            let who: Vec<&String> = npcs.iter().filter(|(_, at)| *at == p.id).map(|(k, _)| k).collect();
            let rules: Vec<(&Id, &Row)> = self.book.rows.iter().filter(|((s, _), r)| SPOTS.contains(s) && r.text("point") == p.id).collect();
            // Those of the captures are told below.
            let captured = self.book.by_point(&p.id).any(|by| matches!(by, By::Row(id) if id.0 == Sort::Capture));
            let flag = Own { point: p.id.clone(), name: p.name.clone(), at: spot(&p), yaw: p.yaw, model: FLAG.into(), tall: 132.0, faces: true, ..Default::default() };
            for (id, r) in &rules {
                out.push(Own { row: Some(Id::clone(id)), wide: radius(id, r), name: id.1.clone(), faces: id.0 != Sort::Zone, ..flag.clone() });
            }
            // Whose routes go there: which point of them it is.
            let stops: Vec<(String, String)> = self.book.npcs.values().filter_map(|n| {
                let b = n.body.as_ref().filter(|b| b.point != p.id)?;
                let at: Vec<String> = b.points().enumerate().filter(|(_, r)| **r == p.id).map(|(i, _)| (i + 1).to_string()).collect();
                (!at.is_empty()).then(|| (n.key.clone(), at.join(", ")))
            }).collect();
            let spots = self.site_spots(&p.id);
            let chests: Vec<(String, String)> = self.book.chests.values().filter(|c| c.point == p.id).map(|c| (c.id.clone(), c.like.edid.clone())).collect();
            let nobody = who.is_empty() && rules.is_empty() && stops.is_empty() && chests.is_empty();
            if nobody && !spots.is_empty() {
                let tint = spots.first().map(|(at, _)| at.colour());
                out.push(Own { name: spots.into_iter().map(|(_, name)| name).collect::<Vec<_>>().join(", "), tint, ..flag.clone() });
            } else if nobody && !captured {
                out.push(flag.clone());
            }
            for (id, edid) in chests {
                let body = self.world.view.chest(&edid);
                let (model, tall) = self.world.view.model(&body).map_or((FLAG.to_string(), 132.0), |m| (body, m.high.z.max(20.0) + 6.0));
                out.push(Own { name: self.chest_called(&id), chest: Some(id), model, tall, tint: Some(CHEST), leans: true, lean: [p.lean_x, p.lean_y], ..flag.clone() });
            }
            for (key, at) in stops {
                out.push(Own { name: format!("{}: {at}", self.called(&key)), npc: Some(key), ..flag.clone() });
            }
            for key in who {
                let (edid, wear) = self.seen_as(key);
                let body = self.world.view.body(&edid, &wear);
                let (model, tall) = self.world.view.model(&body).map_or((FLAG.to_string(), 132.0), |m| (body, m.high.z.max(20.0) + 6.0));
                out.push(Own { point: p.id.clone(), npc: Some(key.clone()), name: self.called(key), at: spot(&p), yaw: p.yaw, model, tall, faces: true, ..Default::default() });
            }
        }
        // Those at a reference of the game: seen, but not moved here.
        for (id, r) in self.spots().into_iter().filter(|(_, r)| r.has("place")) {
            let here = self.world.view.cell.clone();
            let Some(Some((_, at))) = self.world.view.stands(r.text("place").trim()).map(|s| s.filter(|(cell, _)| cell.eq_ignore_ascii_case(&here))) else { continue };
            let at = Vec3::from(*at);
            out.push(Own { wide: radius(&id, &r), name: id.1.clone(), row: Some(id), at, model: FLAG.into(), tall: 132.0, ..Default::default() });
        }
        for (name, at, tint) in self.site_markers() {
            out.push(Own { name, at, model: FLAG.into(), tall: 132.0, tint: Some(tint), ..Default::default() });
        }
        out.extend(self.captures_here());
        // Names of several at one spot are one over another.
        for i in 1..out.len() {
            out[i].under = out[..i].iter().filter(|o| o.at.distance_squared(out[i].at) < 100.0).count();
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
        let is_picked = |o: &Own| picked.as_ref().is_some_and(|p| p.is(o));
        let mut stand: Vec<(String, Stood)> = own
            .iter()
            .flat_map(|o| {
                let over = match (o.model == FLAG, is_picked(o)) {
                    (true, true) => [0.45, 1.0, 0.45, 1.0],
                    (true, false) if o.npc.is_some() => ROUTE.to_normalized_gamma_f32(),
                    (true, false) => o.tint.or(o.row.as_ref().map(|r| Self::sort_colour(r.0))).map_or([1.0, 0.72, 0.2, 1.0], |c| c.to_normalized_gamma_f32()),
                    (false, true) => [0.45, 1.0, 0.45, 0.25],
                    _ => [0.0; 4],
                };
                let table = o.under_it.as_ref().map(|(model, turned)| (model.clone(), stood(o.at, [0.0, 0.0, o.yaw + turned], over)));
                table.into_iter().chain([(o.model.clone(), o.stood(over))])
            })
            .collect();
        // Where the click would put it.
        let pointer = r.hover_pos().filter(|_| !matches!(self.world.tool, Tool::Pick | Tool::Use(..)) && !r.dragged());
        if let Some(at) = pointer.and_then(|p| self.under(rect, p)) {
            let (at, yaw) = (self.world.view.stand(&at), turn(self.world.view.camera.yaw + 180.0));
            stand.push((FLAG.into(), stood(at, [0.0, 0.0, yaw], [1.0, 1.0, 1.0, 1.0])));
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
            for o in &own {
                self.edge_shown(&paint, rect, o, is_picked(o), r.hover_pos());
            }
            self.routes(&paint, rect);
            self.handles(&paint, rect, &own, r.hover_pos());
            for o in &own {
                self.name_over(&paint, rect, o, is_picked(o));
            }
        }
        self.words_over(&paint, rect);
    }

    /// The routes of the NPCs from point to point and back, as straight lines: how one goes
    /// round what stands between is the game's.
    fn routes(&self, paint: &egui::Painter, rect: Rect) {
        let v = &self.world.view;
        let picked = self.world.picked.as_ref().and_then(|p| p.npc.as_ref());
        for n in self.book.npcs.values() {
            let Some(b) = n.body.as_ref().filter(|b| !b.route.is_empty()) else { continue };
            let spots: Vec<Option<Vec3>> = b.points().map(|p| self.book.points.get(p).filter(|p| p.cell.eq_ignore_ascii_case(&v.cell)).map(|p| spot(p) + Vec3::Z * 12.0)).collect();
            let line = if picked == Some(&n.key) { Stroke::new(3.0, GREEN) } else { Stroke::new(1.5, ROUTE.gamma_multiply(0.7)) };
            for (i, from) in spots.iter().enumerate() {
                // Two points are one line there and back.
                let to = spots[(i + 1) % spots.len()];
                let (Some(a), Some(b)) = (*from, to) else { continue };
                if spots.len() == 2 && i == 1 {
                    continue;
                }
                // In pieces: a part of it may be behind the camera.
                let at: Vec<Option<Pos2>> = (0..=24).map(|k| v.camera.seen(rect, a.lerp(b, k as f32 / 24.0))).collect();
                for pair in at.windows(2) {
                    if let [Some(a), Some(b)] = pair {
                        paint.line_segment([*a, *b], line);
                    }
                }
                if let (Some(a), Some(b)) = (at[12], at[13]) {
                    let to = (b - a).normalized();
                    if spots.len() > 2 && to.is_finite() {
                        paint.arrow(a, to * 14.0, line);
                    }
                }
            }
        }
    }

    fn name_over(&self, paint: &egui::Painter, rect: Rect, o: &Own, picked: bool) {
        let c = self.world.view.camera;
        let away = o.at.distance(c.eye);
        if !picked && away > 9000.0 {
            return;
        }
        // Over the head of its own arrow.
        let high = if picked && !o.point.is_empty() { (o.tall + 14.0).max(self.wide(o) * (LONG + 0.5)) } else { o.tall + 14.0 };
        let Some(at) = c.seen(rect, o.at + Vec3::Z * high).map(|p| p - vec2(0.0, o.under as f32 * 19.0)).filter(|p| rect.contains(*p)) else { return };
        let colour = if picked { GREEN } else if o.npc.is_some() { ROUTE } else { o.tint.or(o.row.as_ref().map(|r| Self::sort_colour(r.0))).unwrap_or(AMBER) };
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
            Tool::Rule(Sort::Zone) => Some(self.t("Click the middle of the safe zone. Esc: never mind", "Кликни, где середина safe zone. Esc: отмена").to_string()),
            Tool::Capture(name, part, take) => Some(format!("{}: {}", name.as_ref().map_or(self.t("A new capture point", "Новая точка захвата").to_string(), |n| self.capture_called(n)), self.capture_hint(*part, *take))),
            Tool::Rule(_) => Some(self.t("Click where a killed player comes back. Esc: never mind", "Кликни, где появится убитый игрок. Esc: отмена").to_string()),
            Tool::Stop(k) => Some(format!("{}: {}", self.called(k), self.t("click where they go next, with Shift several. Esc: never mind", "кликни, куда он идёт дальше, с Shift несколько. Esc: отмена"))),
            Tool::Site => Some(self.t("Click where one comes into the dungeon. Esc: never mind", "Кликни, где вход в данж. Esc: отмена").to_string()),
            Tool::Spot(id, at) => Some(format!("{}: {}", self.site_called(id), self.site_hint(*at))),
            Tool::NewChest => Some(self.t("Click where the container stands. Esc: never mind", "Кликни, где стоит контейнер. Esc: отмена").to_string()),
            Tool::SameChest(id) => Some(format!("{}: {}", self.chest_called(id), self.t("click where one more like it goes, with Shift several. Esc: never mind", "кликни, куда поставить ещё такой же, с Shift несколько. Esc: отмена"))),
            Tool::PutChest(id) => Some(format!("{}: {}", self.chest_called(id), self.t("click where it stands. Esc: never mind", "кликни, где он стоит. Esc: отмена"))),
            Tool::Use(q, _) => Some(format!("{}: {}", self.quest_name(q, None), self.t("click a terminal, a door, a container or a switch, with Shift several. Esc: never mind", "кликни терминал, дверь, контейнер или рычаг, с Shift несколько. Esc: отмена"))),
            Tool::Put(k) => Some(format!("{}: {}", self.called(k), self.t("click where they stand. Esc: never mind", "кликни, где он стоит. Esc: отмена"))),
        };
        if let Some(t) = below {
            say(rect.center_bottom() - vec2(0.0, 12.0), Align2::CENTER_BOTTOM, t, Color32::WHITE);
        }
        if v.left > 0 {
            say(rect.right_top() + vec2(-12.0, 8.0), Align2::RIGHT_TOP, format!("{}: {}", self.t("models to come", "осталось моделей"), v.left), Color32::LIGHT_GRAY);
        }
    }

    /// The handles of what is picked: an arrow along each axis, and a ring about each it can
    /// be turned about.
    fn handles(&self, paint: &egui::Painter, rect: Rect, own: &[Own], pointer: Option<Pos2>) {
        // What is at a reference of the game stays there.
        let Some(o) = self.chosen(own).filter(|o| !o.point.is_empty()) else { return };
        let held = self.world.hold.and_then(|h| h.handle());
        let on = match self.world.hold {
            Some(_) => held,
            None => pointer.filter(|_| self.world.tool == Tool::Pick).and_then(|p| self.handle_at(rect, o, p)),
        };
        // While one is held the others step back.
        let look = |h: Handle, i: usize| match (on == Some(h), held.is_some()) {
            (true, _) => (Color32::WHITE, 4.0),
            (false, true) => (AXIS[i].gamma_multiply(0.3), 2.0),
            (false, false) => (AXIS[i], 2.5),
        };
        let eye = self.world.view.camera.eye - o.at;
        for i in o.rings() {
            let (colour, wide) = look(Handle::About(i), i);
            for pair in self.ring(rect, o, i).windows(2) {
                if let [(Some(a), from), (Some(b), _)] = pair {
                    // The far half is fainter: which way the ring lies is seen so.
                    let far = from.dot(eye) < 0.0;
                    paint.line_segment([*a, *b], Stroke::new(wide, if far { colour.gamma_multiply(0.35) } else { colour }));
                }
            }
        }
        if o.turns() {
            self.front(paint, rect, o);
        }
        for (i, name) in NAMES.into_iter().enumerate() {
            let Some([a, b]) = self.arrow(rect, o, i) else { continue };
            let (colour, wide) = look(Handle::Along(i), i);
            paint.line_segment([a, b], Stroke::new(wide, colour));
            let to = (b - a).normalized();
            if to.is_finite() {
                let side = to.rot90() * 6.0;
                paint.add(egui::Shape::convex_polygon(vec![b + to * 13.0, b + side, b - side], colour, Stroke::NONE));
                paint.text(b + to * 22.0, Align2::CENTER_CENTER, name, FontId::proportional(14.0), colour);
            }
        }
        if let (Some(h), Some(p)) = (on, pointer) {
            self.handle_words(paint, h, held.is_some(), p);
        }
    }

    /// What the handle under the pointer does, or how far it has gone.
    fn handle_words(&self, paint: &egui::Painter, h: Handle, held: bool, p: Pos2) {
        let by = self.world.by;
        let text = match (h, held) {
            (Handle::Along(i), true) => format!("{} {by:+.1}", NAMES[i]),
            (Handle::Along(i), false) => format!("{} {}", self.t("Move along", "Двигать по"), NAMES[i]),
            (Handle::About(i), true) => format!("{} {by:+.1}°", NAMES[i]),
            (Handle::About(i), false) => format!("{} {}", self.t("Turn about", "Крутить вокруг"), NAMES[i]),
            (Handle::Edge, _) => return,
        };
        let text = paint.layout_no_wrap(text, FontId::proportional(13.0), Color32::WHITE);
        let place = Rect::from_min_size(p + vec2(18.0, 14.0), text.size());
        paint.rect_filled(place.expand2(vec2(5.0, 2.0)), 3.0, Color32::from_black_alpha(190));
        paint.galley(place.min, text, Color32::WHITE);
    }

    /// A wedge at the ring: the way it faces.
    fn front(&self, paint: &egui::Painter, rect: Rect, o: &Own) {
        let r = self.wide(o);
        let as_it_stands = turned([o.lean[0], o.lean[1], o.yaw]);
        let seen = |x: f32, y: f32| self.world.view.camera.seen(rect, o.at + as_it_stands * Vec3::new(x, y, 0.0) * r);
        if let (Some(a), Some(b), Some(c)) = (seen(0.0, 1.28), seen(0.13, 1.03), seen(-0.13, 1.03)) {
            paint.add(egui::Shape::convex_polygon(vec![a, b, c], Color32::from_rgb(255, 220, 90), Stroke::NONE));
        }
    }

    fn chosen<'a>(&self, own: &'a [Own]) -> Option<&'a Own> {
        let p = self.world.picked.as_ref()?;
        own.iter().find(|o| p.is(o))
    }

    fn wide(&self, o: &Own) -> f32 {
        RING.max(o.at.distance(self.world.view.camera.eye) * RING_FAR)
    }

    /// The ring about axis `i`: where each spot of it is seen, and where it is from the middle.
    fn ring(&self, rect: Rect, o: &Own, i: usize) -> Vec<(Option<Pos2>, Vec3)> {
        let (r, [x, y]) = (self.wide(o), across(i));
        (0..=64)
            .map(|k| (k as f32 / 64.0 * std::f32::consts::TAU).sin_cos())
            .map(|(s, c)| (x * c + y * s) * r)
            .map(|v| (self.world.view.camera.seen(rect, o.at + v), v))
            .collect()
    }

    /// The circle round `at` by two of its radii, as it is seen.
    fn round(&self, rect: Rect, at: Vec3, x: Vec3, y: Vec3) -> Vec<Option<Pos2>> {
        (0..=64).map(|i| (i as f32 / 64.0 * std::f32::consts::TAU).sin_cos()).map(|(s, c)| self.world.view.camera.seen(rect, at + x * s + y * c)).collect()
    }

    /// The edge of a safe zone: a ball, as the server has it.
    fn edge_shown(&self, paint: &egui::Painter, rect: Rect, o: &Own, picked: bool, pointer: Option<Pos2>) {
        let Some(r) = o.wide else { return };
        let taken = picked && (self.world.hold == Some(Hold::Edge) || self.world.hold.is_none() && pointer.and_then(|p| self.handle_at(rect, o, p)) == Some(Handle::Edge));
        let colour = if taken { Color32::WHITE } else if picked { GREEN } else { Self::sort_colour(o.row.as_ref().map_or(Sort::Zone, |r| r.0)) };
        let line = |to: Vec<Option<Pos2>>, s: Stroke| {
            for pair in to.windows(2) {
                if let [Some(a), Some(b)] = pair {
                    paint.line_segment([*a, *b], s);
                }
            }
        };
        let thin = Stroke::new(1.0, colour.gamma_multiply(0.35));
        line(self.round(rect, o.at, Vec3::X * r, Vec3::Z * r), thin);
        line(self.round(rect, o.at, Vec3::Y * r, Vec3::Z * r), thin);
        line(self.round(rect, o.at, Vec3::X * r, Vec3::Y * r), Stroke::new(if taken { 4.0 } else if picked { 2.5 } else { 1.5 }, colour));
    }

    /// The arrow along axis `i`. It begins off the middle, where the thing itself is taken.
    fn arrow(&self, rect: Rect, o: &Own, i: usize) -> Option<[Pos2; 2]> {
        let (c, r) = (self.world.view.camera, self.wide(o));
        Some([c.seen(rect, o.at + AXES[i] * r * 0.3)?, c.seen(rect, o.at + AXES[i] * r * LONG)?])
    }

    /// The handle nearest to the pointer, of those it is on.
    fn handle_at(&self, rect: Rect, o: &Own, p: Pos2) -> Option<Handle> {
        let mut best: Option<(f32, Handle)> = None;
        let mut near = |d: f32, h: Handle| {
            if d < TOUCH && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, h));
            }
        };
        if !o.point.is_empty() {
            for i in 0..3 {
                if let Some([a, b]) = self.arrow(rect, o, i) {
                    // To the end of its head. Where a ring crosses it, the arrow is meant.
                    let head = (b - a).normalized() * 13.0;
                    near(apart(p, a, if head.is_finite() { b + head } else { b }) - 2.0, Handle::Along(i));
                }
            }
        }
        for i in o.rings() {
            for pair in self.ring(rect, o, i).windows(2) {
                if let [(Some(a), _), (Some(b), _)] = pair {
                    near(apart(p, *a, *b), Handle::About(i));
                }
            }
        }
        if let Some(r) = o.wide {
            for pair in self.round(rect, o.at, Vec3::X * r, Vec3::Y * r).windows(2) {
                if let [Some(a), Some(b)] = pair {
                    near(apart(p, *a, *b), Handle::Edge);
                }
            }
        }
        best.map(|(_, h)| h)
    }

    /// Take the handle `h` of `o` at `p`.
    fn grip(&self, rect: Rect, o: &Own, h: Handle, p: Pos2) -> Option<Hold> {
        let c = self.world.view.camera;
        let ahead = c.through(rect, p);
        match h {
            Handle::Edge => Some(Hold::Edge),
            Handle::Along(i) => Some(Hold::Along(i, o.at, along(c.eye, ahead, o.at, AXES[i])?)),
            Handle::About(i) => {
                let was = if o.leans { [o.lean[0], o.lean[1], o.yaw] } else { [0.0, 0.0, o.yaw] };
                let grip = if ahead.dot(AXES[i]).abs() > EDGE_ON {
                    Grip::Round(about(c.eye, ahead, o.at, i)?)
                } else {
                    // Seen from its edge the ring is a line: along it, as at its nearest spot.
                    let ([x, y], eye) = (across(i), c.eye - o.at);
                    let (s, k) = eye.dot(y).atan2(eye.dot(x)).sin_cos();
                    let spot = o.at + (x * k + y * s) * self.wide(o);
                    let step = (y * k - x * s) * self.wide(o) * 0.05;
                    Grip::Line(p, (c.seen(rect, spot + step)? - c.seen(rect, spot)?) / 0.05)
                };
                Some(Hold::About(i, was, grip))
            }
        }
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
                super::meet(v.model(&o.model)?, &o.stood([0.0; 4]).at, v.camera.eye, ahead, 60_000.0)?.0
            };
            (d < wall + 60.0).then_some((d, o))
        });
        met.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, o)| Picked { point: o.point.clone(), npc: o.npc.clone(), row: o.row.clone(), chest: o.chest.clone() })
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
            self.world.by = 0.0;
            // From where the button went down, not from where it was first seen to move.
            let from = ui.input(|i| i.pointer.press_origin()).or(pointer);
            self.world.hold = from.and_then(|p| {
                let handle = self.chosen(own).and_then(|o| self.grip(rect, o, self.handle_at(rect, o, p)?, p));
                handle.or_else(|| {
                    let mine = self.mine_at(rect, own, p)?;
                    let at = self.book.points.get(&mine.point).map(spot);
                    self.world.picked = Some(mine);
                    let at = at?;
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
        let Some(picked) = self.world.picked.clone() else { return };
        if key(Key::F) {
            self.go_to(picked.clone());
        }
        if let Some(mut p) = self.book.points.get(&picked.point).filter(|_| key(Key::End)).cloned() {
            self.drop_down(&mut p);
            self.book.points.insert(p.id.clone(), p);
        }
        if key(Key::Delete) {
            self.take_away();
        }
    }

    /// Move or turn what is picked by the held button.
    fn held(&mut self, rect: Rect, hold: Hold, p: Pos2) {
        let Some(picked) = self.world.picked.clone() else { return };
        let c = self.world.view.camera;
        // Where the pointer is on the level of `at`, from there.
        let level = |at: Vec3| {
            let ahead = c.through(rect, p);
            let k = (at.z - c.eye.z) / ahead.z;
            (k.is_finite() && k > 0.0).then(|| c.eye + ahead * k - at)
        };
        if hold == Hold::Edge {
            let Some(Some((_, at))) = self.place_of(&picked) else { return };
            let wide = level(at).map(|to| to.length().round()).filter(|w| (1.0..=100_000.0).contains(w));
            if let (Some(wide), Some(id)) = (wide, picked.row.as_ref()) {
                match self.book.rows.get_mut(id) {
                    Some(r) if id.0 == Sort::Capture => captures::widen(r, wide),
                    Some(r) => r.set("radius", &format!("{wide:.0}")),
                    None => {}
                }
            }
            return;
        }
        let id = picked.point;
        let Some(mut point) = self.book.points.get(&id).cloned() else { return };
        match hold {
            Hold::Move(from) => {
                let Some(hit) = self.under(rect, p + from) else { return };
                put(&mut point, self.world.view.stand(&hit));
            }
            Hold::Along(i, was, from) => {
                let Some(to) = along(c.eye, c.through(rect, p), was, AXES[i]) else { return };
                self.world.by = to - from;
                // The other two stay as they were written.
                *[&mut point.x, &mut point.y, &mut point.z][i] = round(was[i] + to - from);
            }
            Hold::About(i, was, grip) => {
                let by = match grip {
                    Grip::Round(from) => match about(c.eye, c.through(rect, p), spot(&point), i) {
                        Some(to) => to - from,
                        None => return,
                    },
                    Grip::Line(from, way) => (p - from).dot(way) / way.length_sq().max(1.0),
                };
                // Clockwise, as the game counts.
                let by = lean(-by.to_degrees());
                self.world.by = by;
                if i == 2 && was[0] == 0.0 && was[1] == 0.0 {
                    point.yaw = turn(was[2] + by);
                } else {
                    [point.lean_x, point.lean_y, point.yaw] = turn_by(was, i, by);
                }
            }
            Hold::Edge => {}
        }
        if point.fits() {
            self.book.points.insert(id, point);
        }
    }

    fn click(&mut self, rect: Rect, own: &[Own], p: Pos2, more: bool) {
        let tool = self.world.tool.clone();
        let v = &self.world.view;
        if tool == Tool::Pick {
            // On a handle: what it is of stays picked.
            if self.chosen(own).is_some_and(|o| self.handle_at(rect, o, p).is_some()) {
                return;
            }
            self.world.picked = self.mine_at(rect, own, p);
            let hit = self.under(rect, p);
            let far = hit.as_ref().map_or(60_000.0, |h| h.at.distance(v.camera.eye));
            let whom = v.whom(v.camera.eye, v.camera.through(rect, p), far).map(|t| t.what.clone());
            self.world.about = whom.or(hit.and_then(|h| h.what)).filter(|w| !w.is_empty());
            return;
        }
        if let Tool::Capture(Some(name), part, true) = &tool {
            let thing = v.thing_at(v.camera.eye, v.camera.through(rect, p), 60_000.0).cloned();
            if self.take_part(name, *part, thing.as_ref()) {
                self.world.tool = Tool::Pick;
            }
            return;
        }
        if let Tool::Use(quest, node) = &tool {
            let thing = v.thing_at(v.camera.eye, v.camera.through(rect, p), 60_000.0).cloned();
            if self.take_use(quest, node, thing.as_ref()) && !more {
                // Back to where it was asked for.
                self.world.tool = Tool::Pick;
                (self.world.on, self.npc, self.item, self.selected) = (false, None, None, Some(quest.clone()));
                self.view.go(quest, node);
            }
            return;
        }
        let Some(hit) = self.under(rect, p) else { return };
        let at = v.stand(&hit);
        let yaw = turn(v.camera.yaw + 180.0);
        if let Tool::Capture(name, part, _) = &tool {
            let name_of = self.put_part(name.as_deref(), *part, at, yaw, hit.what.as_deref());
            // A new one's chest comes next.
            self.world.tool = match name_of {
                Some(n) if name.is_none() => Tool::Capture(Some(n), Part::Chest, false),
                _ => Tool::Pick,
            };
            return;
        }
        match &tool {
            Tool::NewNpc => {
                self.world.spot = Some((at, yaw));
                self.window = Some(Window::Pick(Picker::new(For::NewNpc)));
            }
            Tool::NewChest => {
                self.world.spot = Some((at, yaw));
                self.window = Some(Window::Pick(Picker::new(For::NewChest)));
            }
            Tool::SameChest(id) => {
                if let Some(like) = self.book.chests.get(id).cloned() {
                    self.add_chest(like, at, yaw);
                }
            }
            Tool::PutChest(id) => self.put_chest(id, at, yaw),
            Tool::Put(key) => self.stand_at(key, at, yaw),
            Tool::Stop(key) => self.add_stop(key, at, yaw),
            Tool::Site => self.add_site(at, yaw),
            Tool::Spot(id, what) => self.add_site_spot(id, *what, at, yaw),
            Tool::Rule(sort) => self.add_spot(*sort, at, yaw),
            _ => {
                let word = self.t("Point", "Точка");
                let name = (1..).map(|n| format!("{word} {n}")).find(|n| !self.book.points.values().any(|p| p.name.eq_ignore_ascii_case(n))).expect("a number is free");
                if let Some(id) = self.add_point(&name, at, yaw) {
                    self.world.picked = Some(Picked::point(id));
                }
            }
        }
        // With Shift one puts several.
        if !(more && matches!(tool, Tool::Point | Tool::Rule(_) | Tool::Stop(_) | Tool::SameChest(_) | Tool::Spot(_, At::Foe))) {
            self.world.tool = Tool::Pick;
        }
    }

    /// The World tab, to click what node `node` of `quest` is to use.
    pub fn use_from_world(&mut self, quest: &str, node: &str) {
        (self.world.on, self.rules.on) = (true, false);
        self.world.tool = Tool::Use(quest.into(), node.into());
    }

    /// Put the thing of the game's that was clicked on the node's list; whether it can be.
    fn take_use(&mut self, quest: &str, node: &str, thing: Option<&super::world::Thing>) -> bool {
        let Some(t) = thing.filter(|t| USED.contains(&&t.sig)) else {
            self.said = Some((false, self.t("That is nothing a player can use: a terminal, a door, a container or a switch is", "Это игрок активировать не может: нужен терминал, дверь, контейнер или рычаг").to_string()));
            return false;
        };
        let called = self.game.as_ref().and_then(|g| g.find(&t.what)).map(|e| e.name.trim().to_string()).filter(|n| !n.is_empty());
        let thing = Record { edid: t.name.clone().unwrap_or_default(), plugin: t.plugin.clone(), form: t.reference & 0xFF_FFFF };
        let Some(n) = self.book.quests.get_mut(quest).and_then(|q| q.node_mut(node)) else { return true };
        if n.uses.iter().any(|u| u.thing == thing) {
            return true;
        }
        if n.uses.len() >= USES_MAX {
            self.said = Some((false, format!("{USES_MAX} {}", self.t("things at most", "предметов самое большее"))));
            return true;
        }
        // An empty line of the list is what was to be chosen.
        n.uses.retain(|u| *u != Use::default());
        n.uses.push(Use { thing, name: called.map(|c| crate::form::game_words(&c)).unwrap_or_default(), ..Default::default() });
        true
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

/// How wide a safe zone round a spot is; one that is a whole cell, or as big as the
/// reference's own box, has no radius.
fn radius((sort, _): &Id, r: &Row) -> Option<f32> {
    // The server's own when a point's has none (its zones.rs).
    let own = r.has("point").then_some(500.0);
    (*sort == Sort::Zone && !r.has("cell")).then(|| r.text("radius").trim().parse().ok().filter(|r: &f32| r.is_finite() && *r > 0.0).or(own)).flatten()
}

/// One of the author's in the view.
#[derive(Clone, Default)]
pub(super) struct Own {
    /// Empty: it is at a reference of the game.
    pub point: String,
    pub npc: Option<String>,
    pub chest: Option<String>,
    pub row: Option<Id>,
    /// A safe zone's radius, or a capture's.
    pub wide: Option<f32>,
    pub name: String,
    pub at: Vec3,
    pub yaw: f32,
    pub model: String,
    pub tall: f32,
    /// Whether the way it faces means something.
    pub faces: bool,
    /// Whether it may lean, and how it does (degrees about x and y): a thing, not a person.
    pub leans: bool,
    pub lean: [f32; 2],
    /// How far over the spot the model stands, and its turn from the way the spot faces.
    pub lift: f32,
    pub turned: f32,
    /// What stands under it, turned so.
    pub under_it: Option<(String, f32)>,
    /// How many names of others at the same spot are under its own.
    pub under: usize,
    /// The colour of a dungeon's spot.
    pub tint: Option<Color32>,
}

impl Own {
    /// Whether it can be turned: what is at a reference of the game cannot.
    fn turns(&self) -> bool {
        !self.point.is_empty() && self.faces
    }

    /// The axes it can be turned about.
    fn rings(&self) -> std::ops::Range<usize> {
        match (self.turns(), self.leans) {
            (false, _) => 0..0,
            (true, false) => 2..3,
            (true, true) => 0..3,
        }
    }

    fn stood(&self, over: [f32; 4]) -> Stood {
        stood(self.at + Vec3::Z * self.lift, [self.lean[0], self.lean[1], self.yaw + self.turned], over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §26.299: along an axis by the pointer, and about each.
    #[test]
    fn the_handles_move_along_and_turn_about_their_axis() {
        let eye = Vec3::new(300.0, -400.0, 200.0);
        for (i, axis) in AXES.into_iter().enumerate() {
            let to = Vec3::new(5.0, 6.0, 7.0) + axis * 40.0;
            assert!((along(eye, (to - eye).normalize(), Vec3::new(5.0, 6.0, 7.0), axis).unwrap() - 40.0).abs() < 0.1);
            assert_eq!(along(eye, axis, Vec3::ZERO, axis), None);
            let [x, y] = across(i);
            assert!((about(eye, (x + y - eye).normalize(), Vec3::ZERO, i).unwrap() - std::f32::consts::FRAC_PI_4).abs() < 0.01);
            assert!((x.cross(y) - axis).length() < 1e-6);
        }
        // About one axis from upright it is that angle alone; there and back is as it was.
        assert_eq!((turn_by([0.0; 3], 0, 30.0), turn_by([0.0; 3], 1, -30.0), turn_by([0.0, 0.0, 350.0], 2, 20.0)), ([30.0, 0.0, 0.0], [0.0, -30.0, 0.0], [0.0, 0.0, 10.0]));
        let was = [20.0, -10.0, 45.0];
        for (i, axis) in AXES.into_iter().enumerate() {
            let there = turned(turn_by(was, i, 70.0));
            assert!((Mat3::from_axis_angle(axis, -70f32.to_radians()) * turned(was) - there).to_cols_array().iter().all(|v| v.abs() < 0.01));
        }
        assert_eq!((lean(190.0), lean(-0.0), lean(-190.0)), (-170.0, 0.0, 170.0));
    }
    use nvf_quests::model::{Record, Words};

    /// §26.280: an NPC's route by clicks: each point after the one before, one put between,
    /// and taken away one by one.
    #[test]
    fn a_route_is_put_and_taken_away_point_by_point() {
        let mut a = App::new(std::env::temp_dir().join(format!("nvf-editor-route-{}", std::process::id())));
        a.world.view.cell = "Yard".into();
        let key = a.book.new_npc(Record { edid: "Pete".into(), plugin: "FalloutNV.esm".into(), form: 7 }, Words::new("Ivan", "Иван"));
        let at = |x: f32| Vec3::new(x, 0.0, 0.0);
        a.stand_at(&key, at(0.0), 0.0);
        a.book.npcs.get_mut(&key).unwrap().body.as_mut().unwrap().wander = 300;
        let route = |a: &App| -> Vec<f32> { a.book.npcs[&key].body.as_ref().unwrap().points().map(|p| a.book.points[p].x).collect() };
        a.add_stop(&key, at(1.0), 0.0);
        a.add_stop(&key, at(2.0), 0.0);
        assert_eq!(route(&a), [0.0, 1.0, 2.0]);
        let b = a.book.npcs[&key].body.clone().unwrap();
        assert_eq!((b.wander, b.wait), (0, crate::npc::WAIT));
        // The NPC itself picked: at the end; the first point picked: after it.
        let pick = |p: &str| Some(Picked { point: p.into(), npc: Some(key.clone()), ..Default::default() });
        a.world.picked = pick(&b.point);
        a.add_stop(&key, at(3.0), 0.0);
        a.world.picked = pick(&b.route[0]);
        a.add_stop(&key, at(1.5), 0.0);
        assert_eq!(route(&a), [0.0, 1.0, 1.5, 2.0, 3.0]);
        let own = a.own_here();
        let names: Vec<&str> = own.iter().map(|o| o.name.rsplit(": ").next().unwrap()).collect();
        assert_eq!((own.len(), names.iter().filter(|n| n.parse::<u8>().is_ok()).count()), (5, 4), "{names:?}");
        // One of the route goes, then its own place: the next is where it stands.
        a.take_away();
        assert_eq!(route(&a), [0.0, 1.0, 2.0, 3.0]);
        a.world.picked = pick(&b.point);
        a.take_away();
        assert_eq!((route(&a), a.book.points.len()), (vec![1.0, 2.0, 3.0], 3));
        for _ in 0..3 {
            a.world.picked = pick(&a.book.npcs[&key].body.as_ref().unwrap().point.clone());
            a.take_away();
        }
        assert!(route(&a).is_empty() && a.book.points.is_empty());
    }
}
