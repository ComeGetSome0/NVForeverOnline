//! A quest or a dialogue as a diagram (docs/design/online-server.md §26.266): its nodes on
//! a canvas that is dragged and zoomed, wires drawn with the mouse from an answer or a goal
//! to where it leads, the picked node's fields beside it, and a talk through it.
//!
//! What a node is and means: `nvf_quests::graph`. Where a node is drawn is in its file, in
//! units of the canvas at zoom 1.

use crate::app::{App, AMBER, GREEN, RED};
use crate::form::{self, head, line, lines, row};
use crate::windows::{For, Picker, Window};
use eframe::egui::epaint::CubicBezierShape;
use eframe::egui::text::{LayoutJob, TextFormat, TextWrapping};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use nvf_quests::graph::{Answer, Node, Step, Use, ANSWERS_MAX, NODES_MAX, SKILLS, USES_MAX};
use nvf_quests::model::{Book, Quest, Words};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WIDE: f32 = 240.0;
const HEAD: f32 = 24.0;
const PAD: f32 = 8.0;
const PIN: f32 = 6.0;
const ZOOM: std::ops::RangeInclusive<f32> = 0.3..=1.6;
/// The least zoom a diagram is opened at: its lines are read.
const READ: f32 = 0.7;
const ALL: f32 = -1.0;
/// Changes made closer together than this are undone together.
const TOGETHER: Duration = Duration::from_millis(900);
const UNDO_MAX: usize = 100;

/// Where a wire begins: its node, and which of its answers (none: a goal's own).
type Out = (String, Option<usize>);

/// The diagram on the screen.
#[derive(Default)]
pub struct View {
    quest: String,
    /// The canvas's point in the middle of the screen, and its zoom (0: it is just opened;
    /// [`ALL`]: show all of it).
    at: Vec2,
    zoom: f32,
    /// Where the canvas was drawn: as it changes its size, the nodes stay where they are.
    area: Option<Rect>,
    node: Option<String>,
    /// The node to be brought to the middle.
    show: bool,
    /// A node being dragged: how far, unrounded.
    moving: Option<(String, Vec2)>,
    /// A wire being drawn, and one let go over nothing: where a new node may be put.
    wire: Option<Out>,
    ask: Option<(Option<Out>, Pos2, Pos2)>,
    undo: VecDeque<Quest>,
    redo: Vec<Quest>,
    changed: Option<Instant>,
}

impl View {
    /// Pick node `node` of `quest` and bring it to the middle.
    pub fn go(&mut self, quest: &str, node: &str) {
        self.open(quest);
        self.node = Some(node.into());
        self.show = true;
    }

    /// The node picked in `quest`.
    pub fn picked(&self, quest: &str) -> Option<&str> {
        self.node.as_deref().filter(|_| self.quest == quest)
    }

    pub fn renamed(&mut self, from: &str, to: &str) {
        if self.quest == from {
            self.quest = to.into();
            self.undo.clear();
            self.redo.clear();
        }
    }

    fn open(&mut self, quest: &str) {
        if self.quest != quest {
            *self = View { quest: quest.into(), ..Default::default() };
        }
    }

    /// `was` is what the diagram was before the change just made.
    fn keep(&mut self, was: Quest) {
        if self.changed.is_none_or(|t| t.elapsed() > TOGETHER) {
            self.undo.push_back(was);
            if self.undo.len() > UNDO_MAX {
                self.undo.pop_front();
            }
        }
        self.redo.clear();
        self.changed = Some(Instant::now());
    }
}

fn color(kind: Step) -> Color32 {
    match kind {
        Step::Talk => Color32::from_rgb(60, 105, 160),
        Step::Fetch => Color32::from_rgb(150, 110, 40),
        Step::Kill => Color32::from_rgb(155, 60, 50),
        Step::Go => Color32::from_rgb(55, 125, 85),
        Step::Use => Color32::from_rgb(40, 120, 130),
        Step::End => Color32::from_rgb(110, 80, 150),
    }
}

/// A node as it is drawn: its frame, each text with its place in it, and its pins.
struct Look {
    rect: Rect,
    title: Arc<egui::Galley>,
    texts: Vec<(Pos2, Arc<egui::Galley>)>,
    rules: Vec<f32>,
    pins: Vec<(Option<usize>, Pos2)>,
}

/// A small button with a triangle: the window's font has no arrows.
fn arrow(ui: &mut egui::Ui, on: bool, down: bool) -> egui::Response {
    let r = ui.add_enabled(on, egui::Button::new("  ").small());
    let (c, s) = (r.rect.center(), if down { 1.0 } else { -1.0 });
    let tint = if on { ui.visuals().text_color() } else { ui.visuals().weak_text_color().gamma_multiply(0.5) };
    ui.painter().add(egui::Shape::convex_polygon(vec![c + vec2(-4.0, -2.5 * s), c + vec2(4.0, -2.5 * s), c + vec2(0.0, 3.5 * s)], tint, Stroke::NONE));
    r
}

/// Put the nodes in columns by how many steps they are from the start.
fn tidy(q: &mut Quest) {
    let mut depth: BTreeMap<String, i32> = BTreeMap::new();
    let mut next = VecDeque::from([(q.start.clone(), 0)]);
    while let Some((id, d)) = next.pop_front() {
        let Some(n) = q.node(&id) else { continue };
        if depth.contains_key(&id) {
            continue;
        }
        next.extend(n.leads().map(|l| (l.to_string(), d + 1)));
        depth.insert(id, d);
    }
    let last = depth.values().max().map_or(0, |d| d + 1);
    let mut below: BTreeMap<i32, i32> = BTreeMap::new();
    // In the order they are come to: an answer's node stands by its turn.
    let mut order: Vec<usize> = (0..q.nodes.len()).collect();
    order.sort_by_key(|i| depth.get(&q.nodes[*i].id).copied().unwrap_or(last));
    for i in order {
        let n = &mut q.nodes[i];
        let d = depth.get(&n.id).copied().unwrap_or(last);
        let y = below.entry(d).or_default();
        (n.x, n.y) = (d * 330, *y);
        *y += 130 + 46 * n.answers.len() as i32;
    }
}

impl App {
    fn kind_name(&self, k: Step) -> &'static str {
        match k {
            Step::Talk => self.t("Talk", "Разговор"),
            Step::Fetch => self.t("Bring", "Принести"),
            Step::Kill => self.t("Kill", "Убить"),
            Step::Go => self.t("Go to a point", "Дойти до точки"),
            Step::Use => self.t("Use", "Активировать"),
            Step::End => self.t("Ending", "Финал"),
        }
    }

    fn point_name(&self, id: &str) -> String {
        match self.book.points.get(id) {
            None if id.is_empty() => self.t("no point", "точка не выбрана").into(),
            None => format!("{id}?"),
            Some(p) => p.name.clone(),
        }
    }

    /// A point of this book or, gone from it, of `other`.
    pub fn point_called(&self, id: &str, other: &Book) -> String {
        let name = self.book.points.get(id).or_else(|| other.points.get(id)).map_or(id, |p| &p.name);
        format!("{} {name}", self.t("point", "точка"))
    }

    /// An NPC by its name alone.
    pub fn called(&self, key: &str) -> String {
        match self.book.npcs.get(key).map(|n| n.name.shown(self.text_lang)) {
            Some(name) if !name.is_empty() => name.into(),
            _ => self.person(key),
        }
    }

    /// Things and how many: "2 x Stimpak".
    fn things_of(list: &[(String, i64)]) -> String {
        list.iter().map(|(i, n)| format!("{n} x {i}")).collect::<Vec<_>>().join(", ")
    }

    /// What an answer asks for and does, in short: empty for a plain one.
    fn marks(&self, a: &Answer) -> (String, String) {
        let mut needs = Vec::new();
        if !a.skill.is_empty() {
            let name = SKILLS.iter().find(|(k, _)| *k == a.skill).map_or(a.skill.as_str(), |(k, ru)| self.t(k, ru));
            needs.push(format!("{name} {}", a.skill_min));
        }
        if a.level > 0 {
            needs.push(format!("{} {}", self.t("level", "уровень"), a.level));
        }
        if !a.after.is_empty() {
            needs.push(format!("{} {}", self.t("after", "после"), a.after));
        }
        if !a.has.is_empty() {
            needs.push(format!("{} {}", self.t("has", "есть"), Self::things_of(&a.has)));
        }
        let mut does = Vec::new();
        if !a.take.is_empty() {
            does.push(format!("- {}", Self::things_of(&a.take)));
        }
        if !a.give.is_empty() {
            does.push(format!("+ {}", Self::things_of(&a.give)));
        }
        if a.caps > 0 {
            does.push(format!("+ {} {}", a.caps, self.t("caps", "крышек")));
        }
        if a.xp > 0 {
            does.push(format!("+ {} XP", a.xp));
        }
        (needs.join(", "), does.join(", "))
    }

    /// What a step that is no talk asks for.
    fn goal_text(&self, n: &Node) -> String {
        let lang = self.text_lang;
        let named = |w: &Words, or: String| if w.is_empty() { or } else { w.shown(lang).to_string() };
        match n.kind {
            Step::Talk => String::new(),
            Step::Fetch => format!("{} x {}", n.count, named(&n.item_name, if n.item.is_empty() { self.t("no item", "предмет не выбран").into() } else { n.item.clone() })),
            Step::Kill => {
                let all: Vec<&str> = n.spawn.iter().map(|s| &s.0).chain(&n.names).chain(&n.target).chain(&n.part).map(String::as_str).filter(|s| !s.is_empty()).collect();
                let whom = named(&n.target_name, if all.is_empty() { self.t("nobody chosen", "никто не выбран").into() } else { all.join(", ") });
                let place = if n.spawn.is_empty() { String::new() } else { format!("\n{}", self.point_name(&n.point)) };
                format!("{} x {whom}{place}", n.count)
            }
            Step::Go => self.point_name(&n.point),
            Step::Use => {
                let all: Vec<String> = n.uses.iter().map(|u| named(&u.name, u.called())).filter(|s| !s.is_empty()).collect();
                if all.is_empty() { self.t("nothing chosen", "ничего не выбрано").into() } else { all.join(", ") }
            }
            Step::End => {
                let mut pay = Vec::new();
                if n.caps > 0 {
                    pay.push(format!("{} {}", n.caps, self.t("caps", "крышек")));
                }
                if n.xp > 0 {
                    pay.push(format!("{} XP", n.xp));
                }
                if !n.items.is_empty() {
                    pay.push(Self::things_of(&n.items));
                }
                for p in n.perks.iter().filter(|p| !p.is_empty()) {
                    let name = self.game.as_ref().and_then(|g| g.perk(p)).map(|e| e.name.as_str()).filter(|s| !s.is_empty()).unwrap_or(p);
                    pay.push(format!("{} {name}", self.t("perk", "перк")));
                }
                if pay.is_empty() { self.t("no reward", "без награды").into() } else { pay.join(", ") }
            }
        }
    }

    fn look_of(&self, ui: &egui::Ui, n: &Node, top: Pos2, zoom: f32) -> Look {
        let lang = self.text_lang;
        let v = ui.visuals();
        let (strong, weak) = (v.strong_text_color(), v.weak_text_color());
        let text = |t: &str, color: Color32, size: f32, rows: usize, width: f32| {
            let mut job = LayoutJob::single_section(t.to_string(), TextFormat::simple(FontId::proportional(size * zoom), color));
            job.wrap = TextWrapping { max_width: width * zoom, max_rows: rows, ..Default::default() };
            ui.painter().layout_job(job)
        };
        let inner = WIDE - 2.0 * PAD;
        let title = text(
            &if n.kind == Step::Talk { self.called(&n.npc) } else { self.kind_name(n.kind).to_string() },
            Color32::WHITE,
            14.0,
            1,
            inner - 30.0,
        );
        let mut look = Look { rect: Rect::from_min_size(top, vec2(WIDE * zoom, 0.0)), title, texts: Vec::new(), rules: Vec::new(), pins: Vec::new() };
        let mut y = (HEAD + 6.0) * zoom;
        let put = |look: &mut Look, g: Arc<egui::Galley>, y: &mut f32| {
            look.texts.push((top + vec2(PAD * zoom, *y), g.clone()));
            *y += g.size().y + 2.0 * zoom;
        };
        if n.kind == Step::Talk {
            if !n.ask.is_empty() {
                put(&mut look, text(&format!("— {}", n.ask.shown(lang)), AMBER, 12.0, 2, inner), &mut y);
            }
            let (said, tint) = match n.line.shown(lang) {
                "" => (self.t("(says nothing)", "(молчит)"), weak),
                l => (l, strong),
            };
            put(&mut look, text(said, tint, 13.0, 4, inner), &mut y);
            for (k, a) in n.answers.iter().enumerate() {
                y += 3.0 * zoom;
                look.rules.push(top.y + y);
                y += 3.0 * zoom;
                let from = y;
                let (said, tint) = match a.say.shown(lang) {
                    "" => (self.t("(no text)", "(нет текста)"), weak),
                    l => (l, strong.gamma_multiply(0.8)),
                };
                put(&mut look, text(&format!("{}. {said}", k + 1), tint, 12.5, 2, inner - 8.0), &mut y);
                let (needs, does) = self.marks(a);
                if !needs.is_empty() {
                    put(&mut look, text(&needs, AMBER, 10.5, 1, inner - 8.0), &mut y);
                }
                if !does.is_empty() {
                    put(&mut look, text(&does, GREEN, 10.5, 1, inner - 8.0), &mut y);
                }
                if a.leaves() {
                    put(&mut look, text(self.t("Goodbye: the talk ends", "Goodbye: разговор окончен"), weak, 10.5, 1, inner - 8.0), &mut y);
                }
                look.pins.push((Some(k), top + vec2(WIDE * zoom, (from + y) / 2.0)));
            }
        } else {
            put(&mut look, text(&self.goal_text(n), strong, 13.0, 3, inner), &mut y);
            if !n.text.is_empty() {
                put(&mut look, text(n.text.shown(lang), weak, 11.5, 2, inner), &mut y);
            }
            let (needs, does) = self.marks(&n.asks());
            for (t, tint) in [(needs, AMBER), (does, GREEN)].into_iter().filter(|(t, _)| !t.is_empty()) {
                put(&mut look, text(&t, tint, 10.5, 1, inner), &mut y);
            }
            if n.kind != Step::End {
                look.pins.push((None, top + vec2(WIDE * zoom, HEAD * zoom / 2.0)));
            }
        }
        look.rect.set_height(y + 6.0 * zoom);
        look
    }

    /// The canvas and the fields of the picked node, instead of the form.
    pub fn diagram(&mut self, ui: &mut egui::Ui, id: &str) {
        let was = self.book.quests[id].clone();
        let mut q = was.clone();
        let mut folder = self.book.folders.get(id).cloned().unwrap_or_default();
        self.view.open(id);
        let mut view = std::mem::take(&mut self.view);
        if view.node.as_ref().is_some_and(|n| q.node(n).is_none()) {
            view.node = None;
        }
        // In a field the keys are its own.
        let typing = ui.memory(|m| m.focused().is_some());
        let free = !typing && self.window.is_none();
        let key = |ui: &egui::Ui, m: egui::Modifiers, k: egui::Key| free && ui.input_mut(|i| i.consume_key(m, k));
        let back = key(ui, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z) || key(ui, egui::Modifiers::COMMAND, egui::Key::Y);
        let undo = !back && key(ui, egui::Modifiers::COMMAND, egui::Key::Z);
        let mut step = i8::from(back) - i8::from(undo);
        if let Some(n) = view.node.clone().filter(|_| key(ui, egui::Modifiers::NONE, egui::Key::Delete)) {
            q.remove_node(&n);
            view.node = None;
        }
        egui::Panel::top("diagram").show(ui, |ui| ui.push_id(id, |ui| self.diagram_top(ui, &mut q, &mut view, &mut step)));
        // Always there, so that the canvas does not jump as a node is picked.
        let rename = egui::Panel::right("node")
            .default_size(390.0)
            .size_range(330.0..=560.0)
            .show(ui, |ui| {
                let scroll = egui::ScrollArea::vertical().id_salt(("node", id, &view.node)).auto_shrink([false, false]);
                let shown = scroll.show(ui, |ui| {
                    // The scroll bar's place, which comes and goes.
                    ui.set_max_width(ui.available_width() - 10.0);
                    let node = view.node.clone();
                    let rename = ui.push_id((id, &node), |ui| match &node {
                        Some(n) => {
                            self.inspect(ui, &mut q, n, &mut view);
                            None
                        }
                        None => self.whole(ui, &mut q, &mut folder),
                    });
                    ui.add_space(20.0);
                    rename.inner
                });
                shown.inner
            })
            .inner;
        egui::CentralPanel::default().frame(egui::Frame::new()).show(ui, |ui| self.canvas(ui, &mut q, &mut view));
        if step != 0 {
            let to = if step < 0 { view.undo.pop_back() } else { view.redo.pop() };
            if let Some(to) = to {
                if step < 0 {
                    view.redo.push(was);
                } else {
                    view.undo.push_back(was);
                }
                view.changed = None;
                self.book.quests.insert(id.into(), to);
            }
        } else if q != was {
            q.settle();
            if q.nodes.len() != was.nodes.len() {
                // A node put or taken is undone by itself.
                view.changed = None;
            }
            view.keep(was);
            self.book.quests.insert(id.into(), q);
            self.book.settle_forms();
        }
        self.view = view;
        self.changed_form(id, folder, rename);
    }

    fn diagram_top(&mut self, ui: &mut egui::Ui, q: &mut Quest, view: &mut View, step: &mut i8) {
        let lang = self.text_lang;
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(self.t("Name", "Название"));
            line(ui, &mut q.name, lang, 260.0);
            let mut on = !q.off;
            ui.checkbox(&mut on, self.t("On", "Включён")).on_hover_text(self.t("Players see it", "Игроки его видят"));
            q.off = !on;
            ui.separator();
            ui.menu_button(self.t("+ Node", "+ Нода"), |ui| {
                if let Some(k) = self.kinds(ui) {
                    let at = view.at + vec2(-WIDE / 2.0, -40.0);
                    view.node = Some(q.add_node(k, at.x as i32, at.y as i32));
                }
            });
            if ui.button(self.t("Arrange", "Разложить")).on_hover_text(self.t("The nodes in columns, step by step", "Ноды по колонкам, шаг за шагом")).clicked() {
                tidy(q);
                view.zoom = ALL;
            }
            if ui.button(self.t("Show all", "Показать всё")).clicked() {
                view.zoom = ALL;
            }
            if ui.add_enabled(!view.undo.is_empty(), egui::Button::new(self.t("Undo", "Отменить"))).on_hover_text("Ctrl+Z").clicked() {
                *step = -1;
            }
            if ui.add_enabled(!view.redo.is_empty(), egui::Button::new(self.t("Redo", "Вернуть"))).on_hover_text("Ctrl+Y").clicked() {
                *step = 1;
            }
            if ui.button(RichText::new(self.t("Try it", "Проиграть")).strong()).on_hover_text(self.t("Go through it as a player would, here in the editor", "Пройти его как игрок, прямо в редакторе")).clicked() {
                self.window = Some(Window::play(q.id.clone()));
            }
        });
        ui.add_space(4.0);
    }

    /// The panel with no node picked: what is the whole diagram's.
    fn whole(&mut self, ui: &mut egui::Ui, q: &mut Quest, folder: &mut String) -> Option<String> {
        ui.add_space(6.0);
        let talk = q.is_dialogue();
        ui.label(RichText::new(if talk { self.t("Dialogue", "Диалог") } else { self.t("Quest of steps", "Квест из шагов") }).strong().size(16.0));
        let about = if talk {
            self.t("Only talk: nothing is taken or kept, and it begins anew each time. It is a quest once an answer leads to a goal, to another NPC or to an ending.", "Только разговор: ничего не берётся и не хранится, каждый раз всё сначала. Квестом он станет, когда ответ поведёт к цели, к другому NPC или к финалу.")
        } else {
            self.t("The quest is taken as an answer leads to a goal, to another NPC or to an ending. Until then it is only talk.", "Квест берётся, когда ответ ведёт к цели, к другому NPC или к финалу. До этого идёт просто разговор.")
        };
        ui.label(RichText::new(about).weak().small());
        ui.add_space(4.0);
        let rename = self.ident(ui, q, folder);
        if !q.author.is_empty() {
            ui.label(RichText::new(format!("{} {} UTC", q.author, q.edited)).weak());
        }
        self.terms(ui, &q.id, &mut q.terms);
        ui.add_space(8.0);
        ui.label(RichText::new(self.t("Pick a node to see its fields here.", "Выбери ноду, и здесь появятся её поля.")).weak());
        rename
    }

    /// The kinds of nodes, to choose one.
    fn kinds(&self, ui: &mut egui::Ui) -> Option<Step> {
        let mut got = None;
        for k in Step::ALL {
            if ui.button(self.kind_name(k)).clicked() {
                got = Some(k);
            }
        }
        got
    }

    fn canvas(&mut self, ui: &mut egui::Ui, q: &mut Quest, view: &mut View) {
        let area = ui.available_rect_before_wrap();
        let back = ui.allocate_rect(area, Sense::click_and_drag());
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(area));
        ui.set_clip_rect(area.intersect(ui.clip_rect()));
        if let Some(was) = view.area.replace(area).filter(|_| view.zoom > 0.0) {
            // The list of faults below grows and shrinks: nothing moves under the pointer.
            view.at += (area.center() - was.center()) / view.zoom;
        }
        if view.zoom <= 0.0 {
            let opened = view.zoom != ALL;
            // A file written by hand may say no places.
            if q.nodes.len() > 1 && q.nodes.iter().all(|n| (n.x, n.y) == (q.nodes[0].x, q.nodes[0].y)) {
                tidy(q);
            }
            // All of it, not larger than life.
            let mut all = Rect::NOTHING;
            for n in &q.nodes {
                all = all.union(self.look_of(ui, n, pos2(n.x as f32, n.y as f32), 1.0).rect);
            }
            if all.is_positive() {
                let fit = (area.size() - Vec2::splat(60.0)) / all.size();
                (view.at, view.zoom) = (all.center().to_vec2(), fit.x.min(fit.y).min(1.0));
                if opened && view.zoom < READ {
                    // Too long to be read whole: from where it begins.
                    let start = q.node(&q.start).map_or(all.min, |n| pos2(n.x as f32, n.y as f32));
                    (view.at, view.zoom) = (start.to_vec2() + (area.size() / 2.0 - vec2(40.0, area.height() / 3.0)) / READ, READ);
                }
            } else {
                view.zoom = 1.0;
            }
            view.zoom = view.zoom.clamp(*ZOOM.start(), *ZOOM.end());
        }
        if std::mem::take(&mut view.show) {
            if let Some(n) = view.node.as_ref().and_then(|n| q.node(n)) {
                view.at = self.look_of(ui, n, pos2(n.x as f32, n.y as f32), 1.0).rect.center().to_vec2();
                view.zoom = view.zoom.max(0.8);
            }
        }
        if back.dragged() {
            view.at -= back.drag_delta() / view.zoom;
        }
        let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|p| area.contains(*p));
        if let Some(p) = pointer.filter(|_| self.window.is_none() && ui.ctx().layer_id_at(pointer.unwrap_or_default()) == Some(ui.layer_id())) {
            let (turn, pinch) = ui.input(|i| (i.smooth_scroll_delta().y, i.zoom_delta()));
            let by = pinch * (turn / 400.0).exp();
            if by != 1.0 {
                // What is under the pointer stays there.
                let to = (view.zoom * by).clamp(*ZOOM.start(), *ZOOM.end());
                view.at += (p - area.center()) * (1.0 / view.zoom - 1.0 / to);
                view.zoom = to;
            }
        }
        let (zoom, at) = (view.zoom, view.at);
        let screen = move |x: f32, y: f32| area.center() + (vec2(x, y) - at) * zoom;
        let world = move |p: Pos2| ((p - area.center()) / zoom + at).to_pos2();
        let v = ui.visuals().clone();
        let paint = ui.painter().clone();
        paint.rect_filled(area, CornerRadius::ZERO, v.extreme_bg_color);
        // A grid, so that it is seen to move.
        let cell = 40.0 * zoom * if zoom < 0.6 { 2.0 } else { 1.0 };
        let first = screen(0.0, 0.0);
        let grid = Stroke::new(1.0, v.faint_bg_color.gamma_multiply(1.5));
        let mut x = area.left() + (first.x - area.left()).rem_euclid(cell);
        while x < area.right() {
            paint.vline(x, area.y_range(), grid);
            x += cell;
        }
        let mut y = area.top() + (first.y - area.top()).rem_euclid(cell);
        while y < area.bottom() {
            paint.hline(area.x_range(), y, grid);
            y += cell;
        }

        let looks: Vec<Look> = q.nodes.iter().map(|n| self.look_of(ui, n, screen(n.x as f32, n.y as f32), zoom)).collect();
        let place: BTreeMap<String, usize> = q.nodes.iter().enumerate().map(|(i, n)| (n.id.clone(), i)).collect();
        let picked = view.node.clone();
        let wire = |from: Pos2, to: Pos2, stroke: Stroke| {
            let pull = ((to.x - from.x).abs() * 0.5).clamp(40.0 * zoom, 160.0 * zoom).max(if to.x < from.x { 120.0 * zoom } else { 0.0 });
            let ends = [from, from + vec2(pull, 0.0), to - vec2(pull, 0.0), to];
            paint.add(CubicBezierShape::from_points_stroke(ends, false, Color32::TRANSPARENT, stroke));
            let s = 5.0 * zoom.max(0.6);
            paint.add(egui::Shape::convex_polygon(vec![to, to + vec2(-1.6 * s, -s), to + vec2(-1.6 * s, s)], stroke.color, Stroke::NONE));
        };
        // The wires, those of the picked node over the others.
        let mut drawn: Vec<(bool, Pos2, Pos2, Color32)> = Vec::new();
        for (n, l) in q.nodes.iter().zip(&looks) {
            for (k, pin) in &l.pins {
                let next = k.map_or(&n.next, |k| &n.answers[k].next);
                let Some(to) = place.get(next.as_str()) else { continue };
                let near = picked.as_ref().is_some_and(|p| *p == n.id || p == next);
                drawn.push((near, *pin, looks[*to].rect.min + vec2(0.0, HEAD * zoom / 2.0), if near { v.strong_text_color() } else { color(n.kind).gamma_multiply(1.6) }));
            }
        }
        drawn.sort_by_key(|d| d.0);
        for (near, from, to, c) in drawn {
            wire(from, to, Stroke::new(if near { 2.5 } else { 1.8 }, c));
        }

        let corner = |r: f32| CornerRadius::same((r * zoom) as u8);
        let mut menu = None;
        let mut started = None;
        let mut let_go = false;
        for (i, l) in looks.iter().enumerate() {
            let n = &mut q.nodes[i];
            let r = ui.interact(l.rect, ui.scope_id().with(("node", &n.id)), Sense::click_and_drag());
            if r.clicked() || r.drag_started() {
                view.node = Some(n.id.clone());
            }
            if r.drag_started() {
                view.moving = Some((n.id.clone(), Vec2::new(n.x as f32, n.y as f32)));
            }
            if let Some((_, to)) = view.moving.as_mut().filter(|(m, _)| *m == n.id && r.dragged()) {
                *to += r.drag_delta() / zoom;
                (n.x, n.y) = ((to.x / 10.0).round() as i32 * 10, (to.y / 10.0).round() as i32 * 10);
            }
            if r.drag_stopped() {
                view.moving = None;
            }
            r.context_menu(|ui| {
                view.node = Some(n.id.clone());
                menu = self.node_menu(ui, n, *q.start == *n.id).map(|m| (n.id.clone(), m)).or(menu.take());
            });
            let wrong = self.problems.iter().filter(|p| p.quest.as_ref() == Some(&q.id) && p.node.as_ref() == Some(&n.id)).map(|p| p.error).max();
            let mine = picked.as_ref() == Some(&n.id);
            let head = Rect::from_min_size(l.rect.min, vec2(l.rect.width(), HEAD * zoom));
            paint.rect_filled(l.rect, corner(6.0), v.panel_fill);
            paint.rect_filled(head, CornerRadius { sw: 0, se: 0, ..corner(6.0) }, color(n.kind));
            paint.galley(head.left_center() + vec2(PAD * zoom, -l.title.size().y / 2.0), l.title.clone(), Color32::WHITE);
            paint.text(head.right_center() - vec2((PAD + 4.0) * zoom, 0.0), Align2::RIGHT_CENTER, &n.id, FontId::proportional(10.0 * zoom), Color32::from_white_alpha(150));
            for (at, g) in &l.texts {
                paint.galley(*at, g.clone(), v.text_color());
            }
            for y in &l.rules {
                paint.hline(l.rect.x_range(), *y, v.widgets.noninteractive.bg_stroke);
            }
            let edge = match wrong {
                _ if mine => Stroke::new(2.0, v.strong_text_color()),
                Some(true) => Stroke::new(2.0, RED),
                Some(false) => Stroke::new(1.5, AMBER),
                None => v.widgets.noninteractive.bg_stroke,
            };
            paint.rect_stroke(l.rect, corner(6.0), edge, StrokeKind::Outside);
            if mine && wrong.is_some() {
                paint.rect_stroke(l.rect.expand(3.0), corner(8.0), Stroke::new(1.5, if wrong == Some(true) { RED } else { AMBER }), StrokeKind::Outside);
            }
            if n.id == q.start {
                paint.text(l.rect.left_top() - vec2(0.0, 5.0 * zoom), Align2::LEFT_BOTTOM, self.t("START", "СТАРТ"), FontId::proportional(12.0 * zoom), GREEN);
            }
            for (k, pin) in &l.pins {
                let next = k.map_or(&n.next, |k| &n.answers[k].next);
                let p = ui.interact(Rect::from_center_size(*pin, Vec2::splat((PIN * 3.0 * zoom).max(14.0))), ui.scope_id().with(("pin", &n.id, k)), Sense::click_and_drag());
                if p.drag_started() {
                    started = Some((n.id.clone(), *k));
                    view.node = Some(n.id.clone());
                }
                let_go |= p.drag_stopped();
                let (fill, size) = (if next.is_empty() { v.extreme_bg_color } else { color(n.kind).gamma_multiply(1.6) }, if p.hovered() { PIN * 1.4 } else { PIN });
                paint.circle(*pin, size * zoom.max(0.6), fill, Stroke::new(1.5, v.strong_text_color()));
                p.on_hover_text(if next.is_empty() { self.t("Drag to where it leads", "Потяни туда, куда это ведёт") } else { self.t("Drag to lead it elsewhere; drop it on an empty place to choose", "Потяни, чтобы повести в другое место; отпусти на пустом месте, чтобы выбрать") });
            }
        }
        if let Some((id, what)) = menu {
            match what {
                Menu::Start => q.start = id,
                Menu::Copy => view.node = copy(q, &id).or(view.node.take()),
                Menu::Delete => {
                    q.remove_node(&id);
                    view.node = None;
                }
            }
            return;
        }
        if started.is_some() {
            view.wire = started;
            view.ask = None;
        }
        if let (Some((id, k)), Some(p)) = (view.wire.clone(), ui.input(|i| i.pointer.latest_pos())) {
            let over = looks.iter().rposition(|l| l.rect.contains(p)).map(|i| q.nodes[i].id.clone());
            if let Some(from) = place.get(&id).and_then(|i| looks[*i].pins.iter().find(|(o, _)| *o == k)) {
                wire(from.1, p, Stroke::new(2.0, AMBER));
            }
            if let_go {
                view.wire = None;
                match over {
                    Some(to) => lead(q, &(id, k), &to),
                    None if area.contains(p) => view.ask = Some((Some((id, k)), p, world(p))),
                    None => {}
                }
            }
            ui.ctx().request_repaint();
        }
        if back.clicked() {
            view.node = None;
            view.ask = None;
        }
        if back.secondary_clicked() || back.double_clicked() {
            if let Some(p) = back.interact_pointer_pos() {
                view.ask = Some((None, p, world(p)));
            }
        } else if let Some((from, p, to)) = view.ask.clone() {
            self.ask_node(ui, q, view, from, p, to);
        }
        if q.nodes.is_empty() {
            paint.text(area.center(), Align2::CENTER_CENTER, self.t("Right click here to put a node", "Правый клик, чтобы добавить ноду"), FontId::proportional(16.0), v.weak_text_color());
        }
        let hint = self.t("Drag the background to move, the wheel zooms, right click adds a node, Del deletes", "Фон тянется мышкой, колесо меняет масштаб, правый клик добавляет ноду, Del удаляет");
        paint.text(area.left_bottom() + vec2(8.0, -6.0), Align2::LEFT_BOTTOM, hint, FontId::proportional(11.0), v.weak_text_color());
    }

    /// The choice at an empty place of the canvas: a new node there, led to by `from`.
    fn ask_node(&mut self, ui: &egui::Ui, q: &mut Quest, view: &mut View, from: Option<Out>, at: Pos2, to: Pos2) {
        let mut done = false;
        let r = egui::Area::new(egui::Id::unique("new node")).order(egui::Order::Foreground).fixed_pos(at).constrain(true).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_max_width(200.0);
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    ui.label(RichText::new(self.t("New node", "Новая нода")).weak());
                    if let Some(k) = self.kinds(ui).filter(|_| q.nodes.len() < NODES_MAX) {
                        let id = q.add_node(k, to.x as i32, (to.y - HEAD / 2.0) as i32);
                        if let Some(from) = &from {
                            // The talk goes on with the same NPC, as a rule.
                            let npc = q.node(&from.0).map(|n| n.npc.clone()).unwrap_or_default();
                            if let Some(n) = q.node_mut(&id).filter(|n| n.kind == Step::Talk) {
                                n.npc = npc;
                            }
                            lead(q, from, &id);
                        }
                        view.node = Some(id);
                        done = true;
                    }
                    if let Some(from) = from.as_ref().filter(|f| q.node(&f.0).is_some_and(|n| !f.1.map_or(&n.next, |k| &n.answers[k].next).is_empty())) {
                        ui.separator();
                        if ui.button(self.t("Take the wire off", "Убрать связь")).clicked() {
                            lead(q, from, "");
                            done = true;
                        }
                    }
                });
            });
        });
        let away = ui.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !r.response.rect.contains(p)));
        if done || away || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            view.ask = None;
        }
    }

    fn node_menu(&self, ui: &mut egui::Ui, n: &Node, start: bool) -> Option<Menu> {
        let mut got = None;
        if n.kind == Step::Talk && !start && ui.button(self.t("Start here", "Сделать началом")).clicked() {
            got = Some(Menu::Start);
        }
        if ui.button(self.t("Copy", "Копия")).clicked() {
            got = Some(Menu::Copy);
        }
        if ui.button(self.t("Delete", "Удалить")).clicked() {
            got = Some(Menu::Delete);
        }
        got
    }

    /// The fields of node `id`.
    fn inspect(&mut self, ui: &mut egui::Ui, q: &mut Quest, id: &str, view: &mut View) {
        let Some(at) = q.nodes.iter().position(|n| n.id == id) else { return };
        let lang = self.text_lang;
        ui.add_space(6.0);
        let start = q.start == id;
        let mut menu = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new(self.kind_name(q.nodes[at].kind)).strong().size(16.0));
            ui.label(RichText::new(id).weak());
            if start {
                ui.label(RichText::new(self.t("start", "начало")).color(GREEN));
            }
            menu = self.node_menu(ui, &q.nodes[at], start);
        });
        let (_, cold) = q.comes(id);
        let mut n = q.nodes[at].clone();
        match n.kind {
            Step::Talk => self.inspect_talk(ui, q, &mut n, cold),
            Step::Fetch | Step::Kill | Step::End => {
                let mut one = form::step(&n);
                one.id.clone_from(&n.id);
                one.terms.group = q.terms.group;
                match n.kind {
                    Step::End => self.pay(ui, &mut one),
                    Step::Kill => self.inspect_kill(ui, &mut n, &mut one),
                    _ => self.goal(ui, &mut one),
                }
                form::unstep(one, &mut n);
                if n.kind == Step::Fetch {
                    ui.label(RichText::new(self.t("The step is done once the player has them. They are taken by an answer: open it and add what it takes.", "Шаг выполнен, когда предметы у игрока. Забирает их ответ в разговоре: у него есть поле «Забрать».")).weak().small());
                }
            }
            Step::Go => {
                head(ui, self.t("Goal", "Цель"));
                self.point(ui, &mut n.point);
                row(ui, self.t("How near", "Как близко"), |ui| ui.add(egui::DragValue::new(&mut n.radius).range(100..=10_000).speed(10.0))).on_hover_text(self.t("In the game's units: a step is some 70", "В единицах игры: шаг это примерно 70"));
            }
            Step::Use => self.inspect_use(ui, q, &mut n),
        }
        if !matches!(n.kind, Step::End) {
            head(ui, "Pip-Boy");
            let hint = self.t("The step's words in the Pip-Boy. Empty: made of the goal", "Текст шага в Pip-Boy. Пусто: составится из цели");
            lines(ui, &mut n.text, lang, 2);
            ui.label(RichText::new(hint).weak().small());
        }
        if !matches!(n.kind, Step::Talk | Step::End) {
            head(ui, self.t("Then", "Дальше"));
            self.leads_to(ui, q, "next", &mut n.next, false);
        }
        let npc = n.npc.clone();
        q.nodes[at] = n;
        if !npc.is_empty() {
            self.manner(ui, &npc);
        }
        match menu {
            Some(Menu::Start) => q.start = id.into(),
            Some(Menu::Copy) => view.node = copy(q, id).or(view.node.take()),
            Some(Menu::Delete) => {
                q.remove_node(id);
                view.node = None;
            }
            None => {}
        }
    }

    fn inspect_talk(&mut self, ui: &mut egui::Ui, q: &Quest, n: &mut Node, cold: bool) {
        let lang = self.text_lang;
        ui.add_space(4.0);
        self.who(ui, "NPC", &mut n.npc, For::Talk);
        // A field is known by its place among the others: one that comes and goes has a
        // place of its own, or the one being typed in would lose the keys.
        ui.scope(|ui| {
            if cold || !n.ask.is_empty() {
                ui.add_space(4.0);
                ui.label(self.t("The player opens the talk with", "Игрок начинает разговор словами"));
                line(ui, &mut n.ask, lang, f32::INFINITY);
                ui.label(RichText::new(self.t("Empty: the answers below are in the NPC's list at once", "Пусто: ответы ниже сразу стоят в списке реплик у NPC")).weak().small());
            }
        });
        ui.add_space(4.0);
        ui.label(self.t("The NPC says (each row is a subtitle of its own)", "NPC говорит (каждая строка станет отдельным субтитром)"));
        lines(ui, &mut n.line, lang, 4);
        head(ui, self.t("The player's answers", "Ответы игрока"));
        let (mut out, mut swap) = (None, None);
        let count = n.answers.len();
        for (k, a) in n.answers.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.push_id(("answer", k), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("{}.", k + 1)).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("x").on_hover_text(self.t("Delete the answer", "Удалить ответ")).clicked() {
                                out = Some(k);
                            }
                            if arrow(ui, k + 1 < count, true).on_hover_text(self.t("Down", "Ниже")).clicked() {
                                swap = Some(k);
                            }
                            if arrow(ui, k > 0, false).on_hover_text(self.t("Up", "Выше")).clicked() {
                                swap = Some(k - 1);
                            }
                            let width = ui.available_width() - 4.0;
                            line(ui, &mut a.say, lang, width);
                        });
                    });
                    row(ui, self.t("Leads to", "Ведёт к"), |ui| self.leads_to(ui, q, "next", &mut a.next, true));
                    row(ui, "", |ui| {
                        // With no wire it is one already.
                        let (alone, mut bye) = (a.next.is_empty(), a.leaves());
                        let r = ui.add_enabled(!alone, egui::Checkbox::new(&mut bye, self.t("Goodbye: the talk ends", "Goodbye: закончить разговор")));
                        if r.changed() {
                            a.bye = bye;
                        }
                        r.on_hover_text(self.t("The dialogue closes after this answer, and the quest still goes where the answer leads", "После этой реплики диалог закроется, а квест всё равно пойдёт туда, куда ведёт ответ"))
                            .on_disabled_hover_text(self.t("The answer leads nowhere, so the dialogue closes after it anyway", "Ответ никуда не ведёт, поэтому диалог после него и так закроется"));
                    });
                    self.answer_more(ui, q, k, a);
                });
            });
        }
        if let Some(k) = swap {
            n.answers.swap(k, k + 1);
        }
        if let Some(k) = out {
            n.answers.remove(k);
        }
        if ui.add_enabled(n.answers.len() < ANSWERS_MAX, egui::Button::new(self.t("+ Answer", "+ Ответ"))).clicked() {
            n.answers.push(Answer::default());
        }
    }

    /// An answer's reply, conditions and effects.
    fn answer_more(&mut self, ui: &mut egui::Ui, q: &Quest, k: usize, a: &mut Answer) {
        let lang = self.text_lang;
        let (needs, does) = self.marks(a);
        // A title is one row: what does not fit is seen on the node.
        let named = |name: &str, what: &str| {
            let short: String = what.chars().take(30).collect();
            let more = if short.len() < what.len() { "…" } else { "" };
            if what.is_empty() { name.to_string() } else { format!("{name}: {short}{more}") }
        };
        let reply = a.reply.shown(lang).lines().next().unwrap_or_default().to_string();
        egui::CollapsingHeader::new(named(self.t("The NPC replies", "NPC отвечает"), &reply)).id_salt("reply").show(ui, |ui| {
            lines(ui, &mut a.reply, lang, 2);
            ui.label(RichText::new(self.t("Said before the next node's words. Empty: only those are heard, or nothing", "Звучит перед словами следующей ноды. Пусто: слышны только они или ничего")).weak().small());
        });
        egui::CollapsingHeader::new(named(self.t("Conditions", "Условия"), &needs)).id_salt("needs").show(ui, |ui| {
            ui.label(RichText::new(self.t("The answer is not in the list of who does not meet them", "У кого они не выполнены, тот не увидит этот ответ")).weak().small());
            self.asked_for(ui, q, k, a);
        });
        egui::CollapsingHeader::new(named(self.t("What it does", "Действия"), &does)).id_salt("does").show(ui, |ui| {
            self.things(ui, self.t("Take", "Забрать"), &mut a.take, For::Take(k));
            self.things(ui, self.t("Give", "Дать"), &mut a.give, For::Give(k));
            row(ui, self.t("Caps", "Крышки"), |ui| {
                ui.add(egui::DragValue::new(&mut a.caps).range(0..=1_000_000));
                ui.label("XP");
                ui.add(egui::DragValue::new(&mut a.xp).range(0..=1_000_000));
            });
        });
    }

    /// What answer `k`, or a node's things to use, ask of the player.
    fn asked_for(&mut self, ui: &mut egui::Ui, q: &Quest, k: usize, a: &mut Answer) {
        let lang = self.text_lang;
        row(ui, self.t("Skill", "Навык"), |ui| {
            let none = self.t("any", "любой");
            let name = |s: &(&'static str, &'static str)| self.t(s.0, s.1);
            let now = SKILLS.iter().find(|s| s.0 == a.skill).map_or(none, name);
            egui::ComboBox::from_id_salt("skill").width(150.0).selected_text(now).show_ui(ui, |ui| {
                ui.selectable_value(&mut a.skill, String::new(), none);
                for s in &SKILLS {
                    ui.selectable_value(&mut a.skill, s.0.into(), name(s));
                }
            });
            if a.skill.is_empty() {
                a.skill_min = 0;
            } else {
                ui.add(egui::DragValue::new(&mut a.skill_min).range(1..=100).prefix(self.t("at least ", "от ")));
            }
        });
        row(ui, self.t("Level", "Уровень"), |ui| ui.add(egui::DragValue::new(&mut a.level).range(0..=100).prefix(self.t("at least ", "от "))));
        row(ui, self.t("Quest done", "Пройден квест"), |ui| {
            let none = self.t("any", "любой");
            let name = |o: &Quest| if o.name.is_empty() { o.id.clone() } else { o.name.shown(lang).to_string() };
            let now = if a.after.is_empty() { none.to_string() } else { self.book.quests.get(&a.after).map_or_else(|| format!("{}?", a.after), name) };
            egui::ComboBox::from_id_salt("after").width(200.0).selected_text(now).show_ui(ui, |ui| {
                ui.selectable_value(&mut a.after, String::new(), none);
                for o in self.book.quests.values().filter(|o| o.id != q.id && o.terms.cooldown == 0 && !o.is_dialogue()) {
                    ui.selectable_value(&mut a.after, o.id.clone(), name(o));
                }
            });
        });
        self.things(ui, self.t("Has", "Есть при себе"), &mut a.has, For::Has(k));
    }

    /// The things to use, what they ask for and what each does.
    fn inspect_use(&mut self, ui: &mut egui::Ui, q: &Quest, n: &mut Node) {
        let lang = self.text_lang;
        head(ui, self.t("What to use", "Что активировать"));
        let mut out = None;
        for (k, u) in n.uses.iter_mut().enumerate() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.push_id(("use", k), |ui| {
                    row(ui, self.t("Called", "Название"), |ui| {
                        line(ui, &mut u.name, lang, 200.0);
                        if ui.small_button("x").on_hover_text(self.t("Take it off the list", "Убрать из списка")).clicked() {
                            out = Some(k);
                        }
                    });
                    if u.put() {
                        row(ui, self.t("Thing", "Предмет"), |ui| ui.label(&u.like.edid));
                        row(ui, self.t("Point", "Точка"), |ui| {
                            self.point_list(ui, "point", &mut u.point);
                        });
                    } else if u.thing.edid.is_empty() && !u.thing.plugin.is_empty() {
                        row(ui, self.t("In the world", "В мире"), |ui| ui.label(u.called()).on_hover_text(self.t("Its plugin and its number there: it has no Editor ID", "Плагин и номер в нём: Editor ID у предмета нет")));
                    } else {
                        row(ui, self.t("In the world", "В мире"), |ui| {
                            if ui.add(egui::TextEdit::singleline(&mut u.thing.edid).hint_text(self.t("Editor ID of the reference", "Editor ID (reference)")).desired_width(200.0)).changed() {
                                (u.thing.plugin, u.thing.form) = Default::default();
                            }
                        });
                    }
                });
            });
        }
        if let Some(k) = out {
            n.uses.remove(k);
        }
        ui.add_enabled_ui(n.uses.len() < USES_MAX, |ui| {
            ui.horizontal_wrapped(|ui| {
                let hint = self.t("Opens the World tab: click a terminal, a door, a container or a switch", "Откроет вкладку «Мир»: кликни терминал, дверь, контейнер или рычаг");
                if ui.button(self.t("+ Click it in the world", "+ Выбрать в мире")).on_hover_text(hint).clicked() {
                    self.use_from_world(&q.id, &n.id);
                }
                let hint = self.t("The server keeps such a thing at your point", "Сервер поставит такой предмет в твою точку");
                if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("+ Put at a point…", "+ Поставить в точку…"))).on_hover_text(hint).clicked() {
                    self.window = Some(Window::Pick(Picker::new(For::Use)));
                }
                if ui.button(self.t("+ By hand", "+ Вручную")).clicked() {
                    n.uses.push(Use::default());
                }
            });
        });
        let about = if n.uses.len() > 1 {
            self.t("The step is done once each of them is used, in any order.", "Шаг выполнен, когда активирован каждый из них, в любом порядке.")
        } else {
            self.t("The step is done once the player uses it (E). A locked one counts once it is open.", "Шаг выполнен, когда игрок активировал предмет (E). Запертый засчитается, когда его откроют.")
        };
        ui.label(RichText::new(about).weak().small());
        let mut a = n.asks();
        head(ui, self.t("Conditions", "Условия"));
        self.asked_for(ui, q, 0, &mut a);
        // A field is known by its place: this one comes and goes.
        ui.scope(|ui| {
            if a.asks() || !n.refuse.is_empty() {
                ui.label(self.t("Told to who does not meet them", "Что увидит тот, кто не подходит"));
                line(ui, &mut n.refuse, lang, f32::INFINITY);
            }
        });
        head(ui, self.t("What using each one does", "Что происходит при активации каждого"));
        self.things(ui, self.t("Take", "Забрать"), &mut a.take, For::Take(0));
        self.things(ui, self.t("Give", "Дать"), &mut a.give, For::Give(0));
        n.ask_for(a);
    }

    /// A list of items and how many of each.
    fn things(&mut self, ui: &mut egui::Ui, name: &str, list: &mut Vec<(String, i64)>, to: For) {
        ui.push_id(name, |ui| {
            let mut out = None;
            for (i, (item, n)) in list.iter_mut().enumerate() {
                row(ui, if i == 0 { name } else { "" }, |ui| {
                    ui.add(egui::DragValue::new(n).range(1..=9999));
                    let known = self.game.as_ref().and_then(|g| g.find(item)).map(|e| e.name.clone());
                    let r = ui.add(egui::TextEdit::singleline(item).id_salt(i).hint_text("Editor ID").desired_width(130.0));
                    if let Some(k) = known {
                        r.on_hover_text(k);
                    }
                    if ui.small_button("x").clicked() {
                        out = Some(i);
                    }
                });
            }
            if let Some(i) = out {
                list.remove(i);
            }
            row(ui, if list.is_empty() { name } else { "" }, |ui| {
                if ui.add_enabled(self.game.is_some(), egui::Button::new(self.t("+ From the game…", "+ Из игры…")).small()).clicked() {
                    self.window = Some(Window::Pick(Picker::new(to)));
                }
                if ui.small_button(self.t("+ By hand", "+ Вручную")).clicked() {
                    list.push((String::new(), 1));
                }
            });
        });
    }

    fn inspect_kill(&mut self, ui: &mut egui::Ui, n: &mut Node, one: &mut Quest) {
        head(ui, self.t("Whom", "Кого"));
        let mut own = !n.spawn.is_empty();
        ui.radio_value(&mut own, false, self.t("Those of the world", "Тех, кто есть в мире"));
        ui.radio_value(&mut own, true, self.t("Those who appear at a point for this player", "Тех, кто появится в точке для этого игрока"));
        if !own {
            n.spawn.clear();
            return self.goal(ui, one);
        }
        if n.spawn.is_empty() {
            n.spawn.push((String::new(), 1));
        }
        self.point(ui, &mut n.point);
        self.things(ui, self.t("Who appears", "Кто появится"), &mut n.spawn, For::Spawn);
        row(ui, self.t("Called in the goal", "Как назвать в цели"), |ui| line(ui, &mut one.target_name, self.text_lang, 220.0));
        ui.label(RichText::new(self.t("They appear as the player comes near and go when it is far away or leaves. Whoever kills them, it counts for this player.", "Они появляются, когда игрок подходит, и исчезают, когда он ушёл далеко или вышел. Кто бы их ни убил, засчитается этому игроку.")).weak().small());
    }

    /// The choice of a point marked in the game.
    pub fn point(&mut self, ui: &mut egui::Ui, point: &mut String) {
        row(ui, self.t("Point", "Точка"), |ui| self.point_list(ui, "point", point));
        row(ui, "", |ui| {
            let there = self.book.points.contains_key(point.as_str());
            if there && ui.button(self.t("Show in the world", "Показать в мире")).clicked() {
                self.show_point(point);
            }
        });
        let how = if self.book.points.is_empty() {
            self.t("There are no points yet. Put them on the World tab with the mouse, or stand there in the game as an admin and type /point <name> in the chat.", "Точек пока нет. Поставь их мышью на вкладке «Мир» или встань на место в игре админом и напиши в чат /point <имя>.")
        } else {
            self.t("New ones: on the World tab, or /point <name> in the game's chat as an admin", "Новые: на вкладке «Мир» или /point <имя> в чате игры от админа")
        };
        ui.label(RichText::new(how).weak().small());
    }

    /// The list of the book's points alone.
    pub fn point_list(&self, ui: &mut egui::Ui, salt: impl egui::AsIdSalt, point: &mut String) {
        egui::ComboBox::from_id_salt(salt).width(230.0).selected_text(self.point_name(point)).show_ui(ui, |ui| {
            // The spots of the dungeons' places are theirs.
            let sites: std::collections::BTreeSet<&str> = self.book.sites.values().flat_map(|s| s.points()).collect();
            let now = point.clone();
            for p in self.book.points.values().filter(|p| p.id == now || !sites.contains(p.id.as_str())) {
                let place = if p.place.is_empty() { &p.cell } else { &p.place };
                ui.selectable_value(point, p.id.clone(), format!("{} ({place})", p.name)).on_hover_text(format!("{} {} UTC\n{} {:.0}, {:.0}, {:.0}", p.author, p.made, p.cell, p.x, p.y, p.z));
            }
        });
    }

    /// Where an answer (`talk`) or a goal leads, by a list instead of a wire.
    fn leads_to(&self, ui: &mut egui::Ui, q: &Quest, salt: &str, next: &mut String, talk: bool) {
        let end = if talk { self.t("nowhere: the talk ends", "никуда: разговор окончен") } else { self.t("nowhere yet", "пока никуда") };
        let name = |n: &Node| {
            let what = if n.kind == Step::Talk { n.line.shown(self.text_lang).to_string() } else { self.goal_text(n) };
            let short: String = what.lines().next().unwrap_or_default().chars().take(30).collect();
            format!("{} {}: {short}", n.id, if n.kind == Step::Talk { self.called(&n.npc) } else { self.kind_name(n.kind).to_string() })
        };
        let now = q.node(next).map_or(end.to_string(), name);
        egui::ComboBox::from_id_salt(salt).width((ui.available_width() - 16.0).clamp(120.0, 260.0)).truncate().selected_text(now).show_ui(ui, |ui| {
            ui.selectable_value(next, String::new(), end);
            for n in &q.nodes {
                ui.selectable_value(next, n.id.clone(), name(n));
            }
        });
    }

    /// The diagram gone through as a player, with nothing checked: an answer's conditions
    /// are only told.
    pub fn play_window(&mut self, ui: &mut egui::Ui, id: &str, p: &mut Play) -> bool {
        let lang = self.text_lang;
        let Some(q) = self.book.quests.get(id) else { return false };
        ui.horizontal(|ui| {
            ui.heading(if q.name.is_empty() { &q.id } else { q.name.shown(lang) });
            ui.label(RichText::new(if p.taken { self.t("the quest is taken", "квест взят") } else { self.t("not taken", "квест не взят") }).weak());
        });
        ui.separator();
        if p.at.is_empty() {
            p.come(q, &q.start, false);
        }
        egui::ScrollArea::vertical().id_salt("said").max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            for (who, text) in &p.said {
                match who {
                    Said::Npc(key) => ui.label(RichText::new(format!("{}: {}", self.called(key), text.shown(lang))).strong()),
                    Said::Player => ui.label(RichText::new(format!("— {}", text.shown(lang))).color(AMBER)),
                    Said::Does => ui.label(RichText::new(text.shown(self.words())).color(GREEN).small()),
                };
            }
        });
        ui.separator();
        let mut next = None;
        match q.node(&p.at) {
            None => {
                ui.label(self.t("It leads nowhere", "Дальше пути нет"));
            }
            Some(n) if n.kind == Step::End => {
                ui.label(RichText::new(format!("{}: {}", self.kind_name(n.kind), self.goal_text(n))).color(GREEN));
            }
            Some(n) if n.kind == Step::Talk && !p.open && !n.ask.is_empty() => {
                ui.label(RichText::new(self.called(&n.npc)).weak());
                if ui.button(n.ask.shown(lang)).clicked() {
                    p.say(Said::Player, &n.ask);
                    p.say(Said::Npc(n.npc.clone()), &n.line);
                    p.open = true;
                }
            }
            Some(n) if n.kind == Step::Talk => {
                ui.label(RichText::new(self.called(&n.npc)).weak());
                for (k, a) in n.answers.iter().enumerate() {
                    let (needs, _) = self.marks(a);
                    ui.horizontal(|ui| {
                        if ui.button(match a.say.shown(lang) { "" => self.t("(no text)", "(нет текста)"), s => s }).clicked() {
                            next = Some(k);
                        }
                        ui.label(RichText::new(needs).color(AMBER).small());
                    });
                }
            }
            Some(n) => {
                ui.label(format!("{}: {}", self.kind_name(n.kind), self.goal_text(n)));
                let (needs, does) = self.marks(&n.asks());
                if !needs.is_empty() || !does.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(needs).color(AMBER).small());
                        ui.label(RichText::new(does).color(GREEN).small());
                    });
                }
                if ui.button(self.t("Done it", "Выполнить")).clicked() {
                    let what = format!("{}: {}", self.kind_name(n.kind), self.goal_text(n));
                    p.say(Said::Does, &Words::new(&what, &what));
                    p.come(q, &n.next, false);
                }
            }
        }
        if let (Some(k), Some(n)) = (next, q.node(&p.at)) {
            let does = self.marks(&n.answers[k]).1;
            p.choose(q, k, &does);
        }
        ui.add_space(8.0);
        let mut open = true;
        ui.horizontal(|ui| {
            if ui.button(self.t("From the start", "Сначала")).clicked() {
                *p = Play::default();
            }
            if ui.button(self.t("Close", "Закрыть")).clicked() {
                open = false;
            }
            if ui.button(self.t("Show the node", "Показать ноду")).clicked() {
                self.view.go(id, &p.at);
                open = false;
            }
        });
        open
    }
}

enum Menu {
    Start,
    Copy,
    Delete,
}

/// A node like `id` below it, with no wires in: its id.
fn copy(q: &mut Quest, id: &str) -> Option<String> {
    if q.nodes.len() >= NODES_MAX {
        return None;
    }
    let n = q.node(id)?.clone();
    let new = q.add_node(n.kind, n.x + 40, n.y + 60);
    let at = q.node_mut(&new)?;
    let (x, y) = (at.x, at.y);
    *at = Node { id: new.clone(), x, y, topic: String::new(), form: 0, ..n };
    for a in &mut at.answers {
        (a.topic, a.form) = Default::default();
    }
    Some(new)
}

/// Lead the wire `from` to node `to` (empty: nowhere).
fn lead(q: &mut Quest, from: &Out, to: &str) {
    let Some(n) = q.node_mut(&from.0) else { return };
    match from.1 {
        // A goal that leads to itself would never end.
        None if to != from.0 => n.next = to.into(),
        None => {}
        Some(k) => {
            if let Some(a) = n.answers.get_mut(k) {
                a.next = to.into();
            }
        }
    }
}

enum Said {
    Npc(String),
    Player,
    Does,
}

/// Where a talk-through is, and what was said.
#[derive(Default)]
pub struct Play {
    at: String,
    /// The node's answers are listed.
    open: bool,
    taken: bool,
    said: Vec<(Said, Words)>,
}

impl Play {
    fn say(&mut self, who: Said, text: &Words) {
        if !text.is_empty() {
            self.said.push((who, text.clone()));
        }
    }

    /// Come to node `id`; `on`: in the middle of its NPC's talk.
    fn come(&mut self, q: &Quest, id: &str, on: bool) {
        self.at = id.into();
        self.open = on;
        if let Some(n) = q.node(id).filter(|_| on) {
            self.say(Said::Npc(n.npc.clone()), &n.line);
        }
    }

    /// Choose the node's answer `k`, which does `does`.
    fn choose(&mut self, q: &Quest, k: usize, does: &str) {
        let Some(n) = q.node(&self.at) else { return };
        let a = &n.answers[k];
        self.say(Said::Player, &a.say);
        self.say(Said::Npc(n.npc.clone()), &a.reply);
        self.say(Said::Does, &Words::new(does, does));
        if a.next.is_empty() {
            self.say(Said::Does, &Words::new("(the talk ends)", "(разговор окончен)"));
            // Not taken, it begins anew.
            let to = if self.taken { self.at.clone() } else { q.start.clone() };
            return self.come(q, &to, false);
        }
        let on = q.goes_on(n, &a.next);
        self.taken |= !on;
        if a.bye {
            self.say(Said::Does, &Words::new("(the talk ends)", "(разговор окончен)"));
            let to = if self.taken { &a.next } else { &q.start };
            return self.come(q, to, false);
        }
        self.come(q, &a.next, on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_quests::model::Kind;

    fn drawn() -> Quest {
        let mut q = Quest { id: "d".into(), kind: Kind::Graph, ..Default::default() };
        for (k, x) in [(Step::Talk, 0), (Step::Talk, 300), (Step::Go, 600), (Step::End, 900)] {
            q.add_node(k, x, 0);
        }
        q.nodes[0].answers.push(Answer::default());
        lead(&mut q, &("n1".into(), Some(0)), "n2");
        lead(&mut q, &("n2".into(), Some(0)), "n3");
        lead(&mut q, &("n3".into(), None), "n4");
        q.settle();
        q
    }

    #[test]
    fn a_diagram_is_wired_copied_and_arranged() {
        let mut q = drawn();
        assert_eq!((q.start.as_str(), q.nodes[0].answers[0].next.as_str(), q.nodes[2].next.as_str()), ("n1", "n2", "n4"));
        lead(&mut q, &("n3".into(), None), "n3");
        assert_eq!(q.nodes[2].next, "n4");
        let new = copy(&mut q, "n1").unwrap();
        q.settle();
        let (a, b) = (q.node("n1").unwrap(), q.node(&new).unwrap());
        assert!(b.answers[0].next == "n2" && a.topic != b.topic && a.answers[0].topic != b.answers[0].topic);
        tidy(&mut q);
        let at = |id: &str| (q.node(id).unwrap().x, q.node(id).unwrap().y);
        assert_eq!((at("n1"), at("n2"), at("n4")), ((0, 0), (330, 0), (990, 0)));
        // One that nothing leads to stands after the last.
        assert_eq!(at(&new).0, 1320);
    }

    #[test]
    fn a_diagram_is_gone_through() {
        let q = drawn();
        let mut p = Play::default();
        p.come(&q, "n1", false);
        p.choose(&q, 1, "");
        assert_eq!((p.at.as_str(), p.taken), ("n1", false));
        p.choose(&q, 0, "");
        assert_eq!((p.at.as_str(), p.open, p.taken), ("n2", true, false));
        p.choose(&q, 0, "");
        assert_eq!((p.at.as_str(), p.taken), ("n3", true));
        // A goodbye: to her next node it begins anew, to a goal the quest is taken.
        let mut q = q;
        q.nodes[0].answers[0].bye = true;
        q.nodes[1].answers[0].bye = true;
        let mut p = Play::default();
        p.come(&q, "n1", false);
        p.choose(&q, 0, "");
        assert_eq!((p.at.as_str(), p.open, p.taken), ("n1", false, false));
        p.come(&q, "n2", true);
        p.choose(&q, 0, "");
        assert_eq!((p.at.as_str(), p.open, p.taken), ("n3", false, true));
    }

    #[test]
    fn a_change_is_undone_once() {
        let mut v = View::default();
        v.keep(drawn());
        v.keep(Quest::default());
        assert_eq!((v.undo.len(), v.undo[0].id.as_str()), (1, "d"));
    }
}
