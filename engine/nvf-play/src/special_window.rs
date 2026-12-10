//! A plain S.P.E.C.I.A.L. window (the fork; the owner, 2026-12-01: an online server's new
//! character sets its attributes in "an ordinary window with the stats", not the Vigor
//! Tester). nvforever's `online::creation` opens it in place of the S.P.E.C.I.A.L. menu and
//! applies what it gives (`fnv_game::chargen::SpecialSheet`: the menu's own rules, 1 to 10
//! each, the creation's total).
//!
//! - **Shown**: the seven attributes, each with its value and a lower and a raise button,
//!   the points left, and Done (taken only when every point is spent, as the menu's).
//! - **Keys**: Up and Down choose a line, Left and Right lower and raise its value, Enter
//!   takes Done. While it is up no game control reads a key
//!   (`crate::bindings::KeyboardCapture`, set by `crate::pause`) and the pointer is free
//!   (`crate::player`).
//! - **The mouse**: a click on a lower or raise button, on a line (chooses it) or on Done.
//!
//! The attributes' names are the game's (its actor values' names); the other words are
//! NVForever's own. Log: `special window: ...`.

use crate::interface::{amber, bc_supported, u};
use crate::start_menu::{color, highlight, text, Faces, Shade, ITEM};
use crate::ui_pointer::{Button, PointerState};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::chargen::SpecialSheet;
use nvf_assets::GameData;

const WIDTH: f32 = 620.0;
const TOP: f32 = 140.0;
const PAD: f32 = 24.0;
const BACKING: f32 = 0.95;
const FEATHER: f32 = 30.0;
/// The value's and the buttons' columns, from the panel's left.
const VALUE_X: f32 = 330.0;
const LOWER_X: f32 = 400.0;
const RAISE_X: f32 = 470.0;
const BUTTON_W: f32 = 56.0;

/// The attributes' names, in the sheet's order (the game's actor values').
pub const NAMES: [&str; 7] = ["Strength", "Perception", "Endurance", "Charisma", "Intelligence", "Agility", "Luck"];

/// The window (module notes).
#[derive(Resource, Default)]
pub struct SpecialWindow {
    sheet: Option<SpecialSheet>,
    /// The line chosen: 0-6 the attributes, 7 Done.
    selected: usize,
    /// The sheet taken with Done, for `online::creation`.
    done: Option<SpecialSheet>,
}

impl SpecialWindow {
    /// Open it on `sheet`.
    pub fn open(&mut self, sheet: SpecialSheet) {
        info!("special window: open, {} points to spend", sheet.remaining());
        self.sheet = Some(sheet);
        self.selected = 0;
        self.done = None;
    }

    /// The open sheet and the row chosen (for the agent bridge's `observe`).
    pub fn view(&self) -> Option<(&SpecialSheet, usize)> {
        self.sheet.as_ref().map(|s| (s, self.selected))
    }

    pub fn is_open(&self) -> bool {
        self.sheet.is_some()
    }

    /// The sheet taken with Done, once.
    pub fn take_done(&mut self) -> Option<SpecialSheet> {
        self.done.take()
    }

    /// Lower (`up` false) or raise attribute `i`.
    fn change(&mut self, i: usize, up: bool) {
        if let Some(s) = self.sheet.as_mut() {
            let _ = if up { s.raise(i) } else { s.lower(i) };
        }
    }

    /// Done: taken when every point is spent.
    fn finish(&mut self) {
        let Some(s) = self.sheet.as_ref() else { return };
        if !s.complete() {
            return;
        }
        info!("special window: done: {:?}", s.values);
        self.done = self.sheet.take();
    }
}

/// What can be pressed.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Line(usize),
    Lower(usize),
    Raise(usize),
    Done,
}

#[derive(Resource)]
struct SpecialLook(Faces);

#[derive(Component)]
struct SpecialRoot;

pub struct SpecialWindowPlugin;

impl Plugin for SpecialWindowPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<SpecialWindow>().add_systems(Update, (input, draw).chain().in_set(PlaySet::Ui));
    }
}

fn input(mut w: ResMut<SpecialWindow>, keys: Res<ButtonInput<KeyCode>>, buttons: Query<(&PointerState, &Act), Changed<PointerState>>) {
    if !w.is_open() {
        return;
    }
    for (p, act) in &buttons {
        if *p != PointerState::Pressed {
            continue;
        }
        match *act {
            Act::Line(i) => w.selected = i,
            Act::Lower(i) => {
                w.selected = i;
                w.change(i, false);
            }
            Act::Raise(i) => {
                w.selected = i;
                w.change(i, true);
            }
            Act::Done => w.finish(),
        }
    }
    if keys.just_pressed(KeyCode::ArrowDown) || keys.just_pressed(KeyCode::Tab) {
        w.selected = (w.selected + 1) % 8;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        w.selected = (w.selected + 7) % 8;
    }
    let i = w.selected;
    if i < 7 && keys.just_pressed(KeyCode::ArrowLeft) {
        w.change(i, false);
    }
    if i < 7 && keys.just_pressed(KeyCode::ArrowRight) {
        w.change(i, true);
    }
    if keys.just_pressed(KeyCode::Enter) || keys.just_pressed(KeyCode::NumpadEnter) {
        w.finish();
    }
}

/// What is drawn, to draw again only when it changes.
type Drawn = (Option<[i32; 7]>, usize);

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    w: Res<SpecialWindow>,
    look: Option<Res<SpecialLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<SpecialRoot>>,
    mut last: Local<Option<Drawn>>,
) {
    let key = (w.sheet.as_ref().map(|s| s.values), w.selected);
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(sheet) = w.sheet.as_ref() else { return };
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(SpecialLook(faces));
        *last = None;
        return;
    };
    let f = &look.0;
    let row = ITEM + 4.0;
    let total = 2.0 * PAD + row * 10.0;
    commands.spawn((SpecialRoot, Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, GlobalZIndex(125))).with_children(|root| {
        root.spawn((Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, BackgroundColor(Color::BLACK.with_alpha(0.85)), Button));
        let panel = Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), margin: UiRect::left(u(-WIDTH / 2.0)), top: u(TOP), width: u(WIDTH), height: u(total), ..default() };
        let backing = images.add(crate::interface::soft_backing_image(WIDTH, total, FEATHER, BACKING));
        root.spawn(panel).with_children(|p| {
            p.spawn((crate::interface::soft_backing_node(0.0, 0.0, WIDTH, total, FEATHER), ImageNode { image_mode: NodeImageMode::Stretch, ..ImageNode::new(backing) }));
            let at = |x: f32, y: f32, w: f32| Node { position_type: PositionType::Absolute, left: u(x), top: u(y), width: u(w), height: u(ITEM), ..default() };
            let mut y = PAD;
            p.spawn(at(PAD, y, WIDTH - 2.0 * PAD)).with_children(|n| text(n, &f.entry, "S.P.E.C.I.A.L.", 0.0, ITEM * 0.72, color(Shade::Bright)));
            y += row;
            let left = sheet.remaining();
            p.spawn(at(PAD, y, WIDTH - 2.0 * PAD)).with_children(|n| text(n, &f.small, &format!("Points left: {left}"), 0.0, ITEM * 0.72, color(if left == 0 { Shade::Bright } else { Shade::Dim })));
            y += row;
            for (i, name) in NAMES.iter().enumerate() {
                let chosen = w.selected == i;
                let line = at(PAD, y, VALUE_X + 40.0 - PAD);
                let mut e = if chosen { p.spawn(highlight(line)) } else { p.spawn(line) };
                e.insert((Button, Act::Line(i))).with_children(|n| text(n, &f.entry, name, 8.0, ITEM * 0.72, color(Shade::Bright)));
                p.spawn(at(VALUE_X, y, 40.0)).with_children(|n| text(n, &f.entry, &sheet.values[i].to_string(), 4.0, ITEM * 0.72, color(Shade::Bright)));
                for (x, label, act, can) in [(LOWER_X, "-", Act::Lower(i), sheet.can_lower(i)), (RAISE_X, "+", Act::Raise(i), left > 0 && sheet.values[i] < fnv_game::chargen::SPECIAL_MAX)] {
                    let node = Node { border: UiRect::all(u(2.0)), ..at(x, y + 4.0, BUTTON_W) };
                    let edge = if can { amber(200.0) } else { amber(70.0) };
                    p.spawn((node, BorderColor::all(edge), Button, act)).with_children(|n| text(n, &f.entry, label, 20.0, ITEM * 0.62, color(if can { Shade::Bright } else { Shade::Dim })));
                }
                y += row;
            }
            let done = at(PAD, y + 8.0, 240.0);
            let mut e = if w.selected == 7 { p.spawn(highlight(done)) } else { p.spawn(done) };
            e.insert((Button, Act::Done)).with_children(|n| text(n, &f.entry, if sheet.complete() { "Done" } else { "Done (spend every point)" }, 12.0, ITEM * 0.72, color(if sheet.complete() { Shade::Bright } else { Shade::Dim })));
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn done_is_taken_only_with_every_point_spent() {
        let mut w = SpecialWindow::default();
        w.open(SpecialSheet::new([5; 7]));
        assert!(w.is_open());
        w.finish();
        assert!(w.take_done().is_none(), "35 of 40 spent");
        for _ in 0..5 {
            w.change(0, true);
        }
        w.finish();
        let s = w.take_done().expect("every point spent");
        assert_eq!(s.values, [10, 5, 5, 5, 5, 5, 5]);
        assert!(!w.is_open());
    }
}
