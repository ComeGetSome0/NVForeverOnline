//! An online server's script windows (online-server.md §26.63): a server's Lua script shows
//! its player a window (a title, words, a list to pick a line of, a line to type into,
//! buttons); this draws it with the game's own widgets and sends back the button pressed.
//! No code comes from the server: only what is in the window. The network side is
//! nvforever's `online::script_windows`.
//!
//! - **Look** [design: the owner, 2026-12-13, "the window is no good: a pretty one, and
//!   worked with the mouse"]: a framed panel in the menus' amber over a dimmed game, its
//!   title over a rule, the words wrapped at the panel's width by their real widths (a
//!   line `Word: value` with its word dim, a line ending in `:` a dim heading), the list
//!   as rows (a row `a - b - c` with `a` at the left and the rest at the right), the line
//!   typed in a field, the buttons as framed boxes in centred rows.
//!   A window of several pages (§26.293: the factions') has them as a row of tabs under the
//!   title, the one shown boxed; a map ([`Map`]) is the worldspace's own World Map picture
//!   (WRLD `ICON`, `crate::pipboy::data`) at the panel's left with a square on each place
//!   marked, numbered, and the places' names and lines at its right under those numbers:
//!   green its reader's own side's, red another's, amber nobody's [design].
//! - **Mouse**: the pointer is free while a window is up (`crate::player`); a click picks
//!   a row of the list or presses a button, the wheel moves the pick, the cross in the
//!   corner closes; what the pointer is over is lit.
//! - **Keys**: Up and Down pick a line of the list (with no list, a row of buttons), Left
//!   and Right (or Tab) a button, Enter presses it; Page Up and Page Down go to the page
//!   before and after; what is typed goes to the input line
//!   when the window has one. Escape closes the window (the server hears the button
//!   `close`). While a window is up no game control reads a key
//!   (`crate::bindings::KeyboardCapture`, set by `crate::pause`).
//! - One window at a time: a new one replaces the one up; the server may close it.
//!
//! The words are the server's (its owner's script) and NVForever's own. Log: `window: ...`.
//!
//! Test aid `NVF_PLAY_TEST_WINDOW="<seconds>:<button>;..."` (real seconds): presses that
//! button of the window up at that time (the list's first line picked).

use crate::interface::{amber, bc_supported, u, Face};
use crate::start_menu::{base_in, highlight_colors, text, Faces};
use crate::ui_pointer::{Button, PointerState};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::MouseWheel;
use bevy::prelude::*;
use nvf_assets::GameData;

/// The panel's width and the room inside its frame, interface units.
const WIDTH: f32 = 880.0;
const PAD: f32 = 30.0;
/// The frame's and the rules' thickness.
const EDGE: f32 = 2.0;
/// A title's line, a line of the words, an empty line, a row of the list.
const TITLE_H: f32 = 52.0;
const LINE_H: f32 = 30.0;
const GAP_H: f32 = 14.0;
const ROW_H: f32 = 36.0;
/// The room at a row's either end.
const ROW_PAD: f32 = 12.0;
/// The field typed into, and a button: heights; a button's least width, the room beside
/// its label, the room between two.
const FIELD_H: f32 = 44.0;
const BUTTON_H: f32 = 46.0;
const BUTTON_MIN: f32 = 150.0;
const BUTTON_ROOM: f32 = 26.0;
const BUTTON_GAP: f32 = 14.0;
/// The most buttons in a row; more go to the next row.
const BUTTONS_ROW: usize = 4;
/// A tab's height and the room beside its label.
const TAB_H: f32 = 40.0;
const TAB_ROOM: f32 = 22.0;
/// The map picture's side, the room between it and the words beside it, a mark's side.
const MAP_SIDE: f32 = 500.0;
const MAP_GAP: f32 = 20.0;
const MARK: f32 = 26.0;
/// The most list lines shown at once (the list scrolls with the pick).
const LIST_SHOWN: usize = 10;
/// The longest line typed, characters.
const TYPED_MAX: usize = 120;
/// The longest word of a `Word: value` line that is drawn as a dim label.
const LABEL_MAX: usize = 16;

/// A window as the server sent it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub id: String,
    pub title: String,
    pub text: String,
    pub list: Vec<String>,
    /// id, label.
    pub buttons: Vec<(String, String)>,
    /// The input line's hint, when there is one.
    pub input: Option<String>,
    /// The window's pages (id, label), and which is shown.
    pub tabs: Vec<(String, String)>,
    pub tab: usize,
    pub map: Option<Map>,
}

/// A worldspace's map with places marked on it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map {
    pub world: u32,
    pub marks: Vec<Mark>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Mark {
    pub name: String,
    /// Lines about it, beside the map.
    pub notes: Vec<String>,
    /// Where it is in the worldspace.
    pub at: [i32; 2],
    pub tone: Tone,
}

/// Whose a marked place is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tone {
    #[default]
    Free,
    Own,
    Other,
}

impl Tone {
    fn color(self) -> Color {
        match self {
            Tone::Free => amber(255.0),
            Tone::Own => Color::srgb(0.35, 0.9, 0.35),
            Tone::Other => Color::srgb(0.95, 0.25, 0.18),
        }
    }
}

/// A button pressed: window, button, the list's line, the words typed.
#[derive(Clone, Debug, PartialEq)]
pub struct Pressed {
    pub window: String,
    pub button: String,
    pub selected: Option<u32>,
    pub input: Option<String>,
}

/// The windows (module notes).
#[derive(Resource, Default)]
pub struct ScriptWindows {
    /// The window up, if any (set by nvforever).
    pub shown: Option<Shown>,
    picked: usize,
    button: usize,
    typed: String,
    /// The buttons pressed, for nvforever to send.
    pub pressed: Vec<Pressed>,
    /// A key closed the window since the keys were last read ([`Self::closed_now`]).
    shut: bool,
}

impl ScriptWindows {
    pub fn is_open(&self) -> bool {
        self.shown.is_some()
    }

    /// A key closed the window this frame: that press (Escape, Enter) is the window's, so
    /// the pause menu does not also open on it (`crate::pause`).
    pub fn closed_now(&self) -> bool {
        self.shut
    }

    /// Show `w` (in place of the one up).
    pub fn show(&mut self, w: Shown) {
        info!("window: the server shows {:?} ({} lines, {} buttons)", w.id, w.list.len(), w.buttons.len());
        self.picked = 0;
        self.button = 0;
        self.typed.clear();
        self.shown = Some(w);
    }

    /// Close window `id` if it is up.
    pub fn close(&mut self, id: &str) {
        if self.shown.as_ref().is_some_and(|w| w.id == id) {
            info!("window: the server closes {id:?}");
            self.shown = None;
        }
    }

    /// Press `button` of the window up (module notes): it closes.
    fn press(&mut self, button: String) {
        let Some(w) = self.shown.take() else { return };
        let selected = (!w.list.is_empty()).then_some(self.picked.min(w.list.len() - 1) as u32);
        let input = w.input.is_some().then(|| self.typed.clone());
        info!("window: {:?} pressed on {:?}", button, w.id);
        self.shut = true;
        self.pressed.push(Pressed { window: w.id, button, selected, input });
    }
}

#[derive(Resource)]
struct WindowLook(Faces);

#[derive(Component)]
struct WindowRoot;

/// What a click on a piece of the window does.
#[derive(Component, Clone, Copy, PartialEq, Debug)]
enum Act {
    /// Nothing: the dimmed game behind the panel takes the click.
    Behind,
    /// Picks that line of the list.
    Row(usize),
    /// Presses that button.
    Press(usize),
    /// The cross: closes.
    Close,
    /// Goes to that page.
    Tab(usize),
}

/// A clickable piece's fill when the pointer is not over it.
#[derive(Component, Clone, Copy)]
struct Rest(Color);

/// How many buttons the window up has in a row, as it was last drawn (the keys' Up and
/// Down go by it).
#[derive(Resource)]
struct Rows(usize);

/// The test aid's presses (module notes), soonest first.
#[derive(Resource, Default)]
struct WindowAid(Vec<(f32, String)>);

pub struct ScriptWindowPlugin;

impl Plugin for ScriptWindowPlugin {
    fn build(&self, app: &mut App) {
        let mut aid: Vec<(f32, String)> = crate::online_aid("NVF_PLAY_TEST_WINDOW")
            .unwrap_or_default()
            .split(';')
            .filter_map(|s| {
                let (t, b) = s.split_once(':')?;
                Some((t.trim().parse().ok()?, b.trim().to_string()))
            })
            .collect();
        aid.sort_by(|a, b| a.0.total_cmp(&b.0));
        app.init_resource::<ScriptWindows>().insert_resource(WindowAid(aid)).insert_resource(Rows(1)).add_systems(Update, (input, draw, hover).chain().in_set(PlaySet::Ui));
    }
}

#[allow(clippy::too_many_arguments)]
fn input(
    mut w: ResMut<ScriptWindows>,
    mut typed: MessageReader<KeyboardInput>,
    mut wheel: MessageReader<MouseWheel>,
    clicked: Query<(&PointerState, &Act), Changed<PointerState>>,
    rows: Res<Rows>,
    real: Res<Time<Real>>,
    mut aid: ResMut<WindowAid>,
) {
    let events: Vec<KeyboardInput> = typed.read().cloned().collect();
    let turned: f32 = wheel.read().map(|m| m.y).sum();
    let now = real.elapsed_secs();
    w.shut = false;
    while aid.0.first().is_some_and(|(t, _)| *t <= now) {
        let (_, button) = aid.0.remove(0);
        if w.is_open() {
            info!("test aid NVF_PLAY_TEST_WINDOW: presses {button:?}");
            w.press(button);
        } else {
            info!("test aid NVF_PLAY_TEST_WINDOW: no window up to press {button:?} on");
        }
    }
    let Some(shown) = w.shown.clone() else { return };
    let (lines, buttons) = (shown.list.len(), shown.buttons.len());
    // The mouse: a click on a row, a button or the cross; the wheel moves the pick.
    for (state, act) in &clicked {
        if *state != PointerState::Pressed {
            continue;
        }
        match *act {
            Act::Behind => {}
            Act::Row(i) => w.picked = i.min(lines.saturating_sub(1)),
            Act::Press(i) => {
                w.button = i;
                let b = shown.buttons.get(i).map_or_else(|| "ok".to_string(), |b| b.0.clone());
                w.press(b);
                return;
            }
            Act::Close => {
                w.press("close".into());
                return;
            }
            Act::Tab(i) => {
                if let Some(id) = page(&shown, i) {
                    w.press(id);
                    return;
                }
            }
        }
    }
    if turned > 0.0 {
        w.picked = w.picked.saturating_sub(1);
    } else if turned < 0.0 {
        w.picked = (w.picked + 1).min(lines.saturating_sub(1));
    }
    let in_row = rows.0.max(1);
    for k in events.iter().filter(|k| k.state.is_pressed()) {
        match &k.logical_key {
            Key::Escape => {
                w.press("close".into());
                return;
            }
            Key::Enter => {
                let b = shown.buttons.get(w.button).map_or_else(|| "ok".to_string(), |b| b.0.clone());
                w.press(b);
                return;
            }
            Key::PageUp | Key::PageDown => {
                let to = if k.logical_key == Key::PageUp { shown.tab.checked_sub(1) } else { Some(shown.tab + 1) };
                if let Some(id) = to.and_then(|i| page(&shown, i)) {
                    w.press(id);
                    return;
                }
            }
            // With no list, Up and Down go a row of buttons up and down.
            Key::ArrowUp if lines == 0 => w.button = if w.button >= in_row { w.button - in_row } else { w.button },
            Key::ArrowDown if lines == 0 => w.button = if w.button + in_row < buttons { w.button + in_row } else { w.button },
            Key::ArrowUp => w.picked = w.picked.saturating_sub(1),
            Key::ArrowDown => w.picked = (w.picked + 1).min(lines.saturating_sub(1)),
            Key::ArrowLeft => w.button = w.button.saturating_sub(1),
            Key::ArrowRight | Key::Tab => w.button = if buttons == 0 { 0 } else { (w.button + 1) % buttons },
            Key::Backspace => {
                w.typed.pop();
            }
            _ => {
                if shown.input.is_some() {
                    if let Some(t) = k.text.as_deref() {
                        for c in t.chars().filter(|c| !c.is_control()) {
                            if w.typed.chars().count() < TYPED_MAX {
                                w.typed.push(c);
                            }
                        }
                    }
                }
            }
        }
    }
}

/// The id page `i` is pressed by; none for the one shown, or one that is not there.
fn page(w: &Shown, i: usize) -> Option<String> {
    w.tabs.get(i).filter(|_| i != w.tab).map(|t| t.0.clone())
}

/// What the pointer is over is lit; left, it is as it was drawn.
fn hover(mut pieces: Query<(&PointerState, &Rest, &mut BackgroundColor), Changed<PointerState>>) {
    for (state, rest, mut fill) in &mut pieces {
        let lit = amber(255.0).with_alpha(0.22);
        fill.0 = match state {
            PointerState::None => rest.0,
            _ if rest.0.alpha() > lit.alpha() => rest.0,
            _ => lit,
        };
    }
}

/// A line of the window's words, as it is drawn.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    /// An empty line: a gap.
    Gap,
    Plain(String),
    /// `Word: value`: the word dim, the value bright.
    Pair(String, String),
    /// A line ending in `:`: a dim heading for what follows.
    Head(String),
}

/// The words cut into lines no wider than `room` as `wide` measures them, at spaces where
/// it can be, each told apart (module notes).
fn lines_of(t: &str, room: f32, wide: &dyn Fn(&str) -> f32) -> Vec<Line> {
    let mut out = Vec::new();
    for para in t.trim_end().lines() {
        let para = para.trim_end();
        if para.is_empty() {
            if out.last().is_some_and(|l| *l != Line::Gap) {
                out.push(Line::Gap);
            }
            continue;
        }
        if let Some((word, value)) = para.split_once(": ") {
            if word.chars().count() <= LABEL_MAX && !word.contains(['.', ',', ';']) && wide(para) <= room {
                out.push(Line::Pair(format!("{word}:"), value.trim().to_string()));
                continue;
            }
        }
        if para.ends_with(':') && wide(para) <= room {
            out.push(Line::Head(para.to_string()));
            continue;
        }
        out.extend(wrapped(para, room, wide).into_iter().map(Line::Plain));
    }
    out
}

/// One paragraph cut at spaces into lines no wider than `room`.
fn wrapped(para: &str, room: f32, wide: &dyn Fn(&str) -> f32) -> Vec<String> {
    let mut out = Vec::new();
    let mut line = String::new();
    for word in para.split(' ') {
        if !line.is_empty() && wide(&format!("{line} {word}")) > room {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    out.push(line);
    out
}

/// A row of the list in two parts: `a - b - c` is `a` at the left and `b  c` at the right.
fn row_parts(l: &str) -> (String, String) {
    match l.split_once(" - ") {
        Some((a, rest)) => (a.to_string(), rest.split(" - ").collect::<Vec<_>>().join("   ")),
        None => (l.to_string(), String::new()),
    }
}

/// A row's lines, each its left and its right part: one line where both fit in `room`,
/// otherwise the left part cut into lines and the right part on lines of its own under it.
fn row_lines(l: &str, room: f32, wide: &dyn Fn(&str) -> f32) -> Vec<(String, String)> {
    let (a, b) = row_parts(l);
    let gap = if b.is_empty() { 0.0 } else { ROW_PAD };
    if wide(&a) + gap + wide(&b) <= room {
        return vec![(a, b)];
    }
    let mut out: Vec<_> = wrapped(&a, room, wide).into_iter().map(|t| (t, String::new())).collect();
    if !b.is_empty() {
        out.extend(wrapped(&b, room, wide).into_iter().map(|t| (String::new(), t)));
    }
    out
}

/// Where a mark at texture coordinates `uv` has its middle on the picture, kept whole inside
/// its edges.
fn mark_at(uv: [f32; 2]) -> [f32; 2] {
    uv.map(|t| if t.is_finite() { (t * MAP_SIDE).clamp(MARK / 2.0, MAP_SIDE - MARK / 2.0) } else { MAP_SIDE / 2.0 })
}

/// The words beside a map `room` wide: each place's name under its number, then its lines.
fn legend(map: &Map, room: f32, wide: &dyn Fn(&str) -> f32) -> Vec<(Tone, bool, String)> {
    let mut out = Vec::new();
    for (i, m) in map.marks.iter().enumerate() {
        out.extend(wrapped(&format!("{}. {}", i + 1, m.name), room, wide).into_iter().map(|l| (m.tone, true, l)));
        out.extend(m.notes.iter().flat_map(|n| wrapped(n, room, wide)).map(|l| (m.tone, false, l)));
    }
    out
}

/// The height of a row of so many lines.
fn row_height(lines: usize) -> f32 {
    ROW_H + LINE_H * lines.saturating_sub(1) as f32
}

/// The buttons' common width and how many stand in a row, for labels `widest` wide in a
/// panel with `inner` room.
fn button_grid(widest: f32, count: usize, inner: f32) -> (f32, usize) {
    let bw = (widest + 2.0 * BUTTON_ROOM).clamp(BUTTON_MIN, inner);
    let fit = ((inner + BUTTON_GAP) / (bw + BUTTON_GAP)).floor() as usize;
    (bw, fit.clamp(1, BUTTONS_ROW).min(count.max(1)))
}

/// A word's width in a face.
fn wide(f: &Face, t: &str) -> f32 {
    crate::quick_loot::ink_width(f, t)
}

/// What is drawn: the window, the pick, the button, the typed line.
type Drawn = (Shown, usize, usize, String);

/// A worldspace's World Map, kept once read: its places' coordinates and its picture.
type WorldPicture = (u32, Option<(crate::pipboy::data::model::WorldMap, Option<Handle<Image>>)>);

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    w: Res<ScriptWindows>,
    look: Option<Res<WindowLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<WindowRoot>>,
    mut rows: ResMut<Rows>,
    play: Option<Res<crate::PlayWorld>>,
    (mut last, mut world): (Local<Option<Option<Drawn>>>, Local<Option<WorldPicture>>),
) {
    let key = w.shown.clone().map(|s| (s, w.picked, w.button, w.typed.clone()));
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key.clone());
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some((shown, picked, button, typed)) = key else { return };
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(WindowLook(faces));
        *last = None;
        return;
    };
    let f = &look.0;
    let inner = WIDTH - PAD * 2.0;
    let small = |t: &str| wide(&f.small, t);
    let words = lines_of(&shown.text, inner, &small);
    // The values of the `Word: value` lines stand in one column.
    let column = words.iter().filter_map(|l| if let Line::Pair(word, _) = l { Some(small(word)) } else { None }).fold(0.0, f32::max) + 18.0;
    let first = picked.saturating_sub(LIST_SHOWN - 1);
    let more = shown.list.len() > LIST_SHOWN;
    let row_w = if more { inner - 14.0 } else { inner };
    let row_room = row_w - 2.0 * (EDGE + ROW_PAD);
    let list: Vec<(usize, Vec<(String, String)>)> =
        shown.list.iter().enumerate().skip(first).take(LIST_SHOWN).map(|(i, l)| (i, row_lines(l, row_room, &small))).collect();
    let rows_h: f32 = list.iter().map(|(_, l)| row_height(l.len())).sum();
    let labels: Vec<&str> = if shown.buttons.is_empty() { vec!["OK"] } else { shown.buttons.iter().map(|b| b.1.as_str()).collect() };
    let (bw, in_row) = button_grid(labels.iter().map(|l| small(l)).fold(0.0, f32::max), labels.len(), inner);
    rows.0 = in_row;
    let button_rows = labels.len().div_ceil(in_row);
    // The heights, top to bottom.
    let words_h: f32 = words.iter().map(|l| if *l == Line::Gap { GAP_H } else { LINE_H }).sum();
    let tabs_h = if shown.tabs.is_empty() { 0.0 } else { TAB_H + GAP_H };
    let beside = inner - MAP_SIDE - MAP_GAP;
    let legend = shown.map.as_ref().map(|m| legend(m, beside, &small)).unwrap_or_default();
    let map_h = if shown.map.is_some() { MAP_SIDE + GAP_H } else { 0.0 };
    // The map's picture, read when a window first shows that worldspace.
    if let Some(m) = &shown.map {
        if world.as_ref().is_none_or(|w| w.0 != m.world) {
            let read = play.as_deref().and_then(|p| crate::pipboy::data::read::world_map(p.0.lo, p.0.schema, m.world));
            let picture = read.map(|w| {
                let image = data.as_deref().and_then(|d| crate::interface::texture(&format!("textures\\{}", w.texture.trim_start_matches(['\\', '/']).to_ascii_lowercase()), d, &mut images, bc_supported(formats.as_deref())));
                if image.is_none() {
                    warn!("window: the map picture {:?} of the worldspace {:08X} cannot be read", w.texture, m.world);
                }
                (w, image.map(|i| i.0))
            });
            *world = Some((m.world, picture));
        }
    }
    let list_h = if list.is_empty() { 0.0 } else { GAP_H / 2.0 + rows_h };
    let field_h = if shown.input.is_some() { GAP_H + LINE_H + FIELD_H } else { 0.0 };
    let buttons_h = button_rows as f32 * BUTTON_H + (button_rows - 1) as f32 * BUTTON_GAP;
    let height = PAD * 0.6 + TITLE_H + EDGE + GAP_H + tabs_h + words_h + map_h + list_h + field_h + GAP_H * 1.5 + buttons_h + PAD * 0.8;
    let bright = amber(255.0);
    let soft = amber(255.0).with_alpha(0.62);
    let (edge, fill) = highlight_colors();
    let at = |x: f32, y: f32, wd: f32, h: f32| Node { position_type: PositionType::Absolute, left: u(x), top: u(y), width: u(wd), height: u(h), ..default() };
    let full = Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() };
    commands.spawn((WindowRoot, full.clone(), GlobalZIndex(76))).with_children(|root| {
        // The game behind is dimmed and takes no click.
        root.spawn((full.clone(), BackgroundColor(Color::BLACK.with_alpha(0.5)), Button, Act::Behind));
        let panel = Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            top: Val::Percent(46.0),
            margin: UiRect { left: u(-WIDTH / 2.0), top: u(-height / 2.0), ..default() },
            width: u(WIDTH),
            height: u(height),
            border: UiRect::all(u(EDGE)),
            ..default()
        };
        root.spawn((panel, BackgroundColor(Color::srgba(0.02, 0.015, 0.0, 0.97)), BorderColor::all(amber(200.0)), Button, Act::Behind)).with_children(|p| {
            // The title, the cross, the rule under them.
            let mut y = PAD * 0.6;
            p.spawn(at(PAD, y, inner - TITLE_H, TITLE_H)).with_children(|n| text(n, &f.title, &shown.title, 0.0, base_in(&f.title, TITLE_H), bright));
            let cross = TITLE_H - 12.0;
            p.spawn((Node { border: UiRect::all(u(EDGE)), ..at(WIDTH - PAD - cross, y + 4.0, cross, cross) }, BorderColor::all(amber(140.0)), BackgroundColor(Color::NONE), Rest(Color::NONE), Button, Act::Close))
                .with_children(|n| text(n, &f.small, "X", (cross - small("X")) / 2.0 - EDGE, base_in(&f.small, cross - EDGE), bright));
            y += TITLE_H;
            p.spawn((at(PAD, y, inner, EDGE), BackgroundColor(amber(200.0).with_alpha(0.7))));
            y += EDGE + GAP_H;
            // The pages' tabs.
            if !shown.tabs.is_empty() {
                let mut x = PAD;
                for (i, (_, label)) in shown.tabs.iter().enumerate() {
                    let here = i == shown.tab;
                    let rest = if here { fill } else { Color::NONE };
                    let w = small(label) + 2.0 * TAB_ROOM;
                    let node = Node { border: UiRect::all(u(EDGE)), ..at(x, y, w, TAB_H) };
                    p.spawn((node, BorderColor::all(if here { edge } else { amber(90.0) }), BackgroundColor(rest), Rest(rest), Button, Act::Tab(i)))
                        .with_children(|n| text(n, &f.small, label, TAB_ROOM - EDGE, base_in(&f.small, TAB_H - EDGE), if here { bright } else { soft }));
                    x += w + 6.0;
                }
                y += tabs_h;
            }
            // The words.
            for l in &words {
                let base = base_in(&f.small, LINE_H);
                match l {
                    Line::Gap => {
                        y += GAP_H;
                        continue;
                    }
                    Line::Plain(t) => {
                        p.spawn(at(PAD, y, inner, LINE_H)).with_children(|n| text(n, &f.small, t, 0.0, base, bright));
                    }
                    Line::Head(t) => {
                        p.spawn(at(PAD, y, inner, LINE_H)).with_children(|n| text(n, &f.small, t, 0.0, base, soft));
                    }
                    Line::Pair(word, value) => {
                        p.spawn(at(PAD, y, inner, LINE_H)).with_children(|n| {
                            text(n, &f.small, word, 0.0, base, soft);
                            text(n, &f.small, value, column, base, bright);
                        });
                    }
                }
                y += LINE_H;
            }
            // The map: its picture, its marks by number, the words about them beside it.
            if let Some(m) = &shown.map {
                let known = world.as_ref().and_then(|w| w.1.as_ref());
                p.spawn((Node { overflow: Overflow::clip(), ..at(PAD, y, MAP_SIDE, MAP_SIDE) }, BackgroundColor(amber(255.0).with_alpha(0.05)))).with_children(|n| {
                    if let Some(image) = known.and_then(|k| k.1.clone()) {
                        n.spawn((at(0.0, 0.0, MAP_SIDE, MAP_SIDE), ImageNode { image, color: amber(255.0), image_mode: NodeImageMode::Stretch, ..default() }));
                    }
                    for (i, k) in m.marks.iter().enumerate().filter(|_| known.is_some()) {
                        let [x, my] = known.map_or([0.0; 2], |w| mark_at(w.0.uv(k.at[0] as f32, k.at[1] as f32)));
                        let node = Node { border: UiRect::all(u(EDGE)), ..at(x - MARK / 2.0, my - MARK / 2.0, MARK, MARK) };
                        let number = (i + 1).to_string();
                        n.spawn((node, BorderColor::all(k.tone.color()), BackgroundColor(Color::BLACK.with_alpha(0.8)))).with_children(|n| text(n, &f.small, &number, (MARK - small(&number)) / 2.0 - EDGE, base_in(&f.small, MARK - EDGE), k.tone.color()));
                    }
                });
                let mut ly = y;
                for (tone, name, line) in legend.iter().take((MAP_SIDE / LINE_H) as usize) {
                    p.spawn(at(PAD + MAP_SIDE + MAP_GAP, ly, beside, LINE_H)).with_children(|n| text(n, &f.small, line, 0.0, base_in(&f.small, LINE_H), if *name { tone.color() } else { soft }));
                    ly += LINE_H;
                }
                y += map_h;
            }
            // The list: rows to click, the pick boxed.
            if !list.is_empty() {
                y += GAP_H / 2.0;
                for (i, lines) in &list {
                    let chosen = *i == picked;
                    let rest = if chosen { fill } else { Color::NONE };
                    let node = Node { border: UiRect::all(u(EDGE)), ..at(PAD, y, row_w, row_height(lines.len()) - 2.0) };
                    p.spawn((node, BorderColor::all(if chosen { edge } else { Color::NONE }), BackgroundColor(rest), Rest(rest), Button, Act::Row(*i))).with_children(|n| {
                        let base = base_in(&f.small, ROW_H - 2.0 - EDGE);
                        for (k, (a, b)) in lines.iter().enumerate() {
                            let base = base + LINE_H * k as f32;
                            if !a.is_empty() {
                                text(n, &f.small, a, ROW_PAD, base, bright);
                            }
                            if !b.is_empty() {
                                text(n, &f.small, b, row_w - 2.0 * EDGE - ROW_PAD - small(b), base, if chosen { bright } else { soft });
                            }
                        }
                    });
                    y += row_height(lines.len());
                }
                if more {
                    // Where the rows shown stand in the whole list.
                    let all = rows_h - 2.0;
                    let top = y - rows_h;
                    let (part, from) = (list.len() as f32 / shown.list.len() as f32, first as f32 / shown.list.len() as f32);
                    p.spawn((at(WIDTH - PAD - 6.0, top, 6.0, all), BackgroundColor(amber(255.0).with_alpha(0.12))));
                    p.spawn((at(WIDTH - PAD - 6.0, top + all * from, 6.0, all * part), BackgroundColor(amber(220.0).with_alpha(0.8))));
                }
            }
            // The line typed, in its field.
            if let Some(hint) = &shown.input {
                y += GAP_H;
                p.spawn(at(PAD, y, inner, LINE_H)).with_children(|n| text(n, &f.small, hint, 0.0, base_in(&f.small, LINE_H), soft));
                y += LINE_H;
                p.spawn((Node { border: UiRect::all(u(EDGE)), ..at(PAD, y, inner, FIELD_H) }, BorderColor::all(amber(200.0)), BackgroundColor(amber(255.0).with_alpha(0.07))))
                    .with_children(|n| text(n, &f.small, &format!("{typed}_"), 12.0, base_in(&f.small, FIELD_H - EDGE), bright));
                y += FIELD_H;
            }
            // The buttons, in centred rows.
            y += GAP_H * 1.5;
            for (r, chunk) in labels.chunks(in_row).enumerate() {
                let row_w = chunk.len() as f32 * bw + (chunk.len() - 1) as f32 * BUTTON_GAP;
                let x0 = (WIDTH - row_w) / 2.0 - EDGE;
                for (c, label) in chunk.iter().enumerate() {
                    let i = r * in_row + c;
                    let chosen = i == button;
                    let rest = if chosen { fill } else { Color::NONE };
                    let node = Node { border: UiRect::all(u(EDGE)), ..at(x0 + c as f32 * (bw + BUTTON_GAP), y, bw, BUTTON_H) };
                    p.spawn((node, BorderColor::all(if chosen { edge } else { amber(120.0) }), BackgroundColor(rest), Rest(rest), Button, Act::Press(i)))
                        .with_children(|n| text(n, &f.small, label, (bw - small(label)) / 2.0 - EDGE, base_in(&f.small, BUTTON_H - EDGE), bright));
                }
                y += BUTTON_H + BUTTON_GAP;
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_sends_the_pick_and_the_words_and_closes() {
        let mut w = ScriptWindows::default();
        w.show(Shown { id: "a".into(), list: vec!["x".into(), "y".into()], buttons: vec![("ok".into(), "OK".into())], input: Some("name".into()), ..default() });
        w.picked = 1;
        w.typed = "Ann".into();
        w.press("ok".into());
        assert!(!w.is_open());
        assert!(w.closed_now());
        assert_eq!(w.pressed, [Pressed { window: "a".into(), button: "ok".into(), selected: Some(1), input: Some("Ann".into()) }]);
    }

    #[test]
    fn the_words_are_wrapped_and_told_apart() {
        let wide = |t: &str| t.chars().count() as f32;
        let l = lines_of("Done.\n\nLeader: Ann\nMembers: 2 of 30\nThe factions of this server:\none two three four five six seven\n", 20.0, &wide);
        assert_eq!(l[0], Line::Plain("Done.".into()));
        assert_eq!(l[1], Line::Gap);
        assert_eq!(l[2], Line::Pair("Leader:".into(), "Ann".into()));
        assert_eq!(l[3], Line::Pair("Members:".into(), "2 of 30".into()));
        assert_eq!(l[4], Line::Plain("The factions of this".into()), "too wide for a heading: wrapped");
        assert_eq!(l[5], Line::Plain("server:".into()));
        assert_eq!(l[6], Line::Plain("one two three four".into()));
        assert_eq!(l[7], Line::Plain("five six seven".into()));
        assert_eq!(lines_of("Players:", 20.0, &wide), [Line::Head("Players:".into())]);
        // A sentence with a colon in it is no label.
        assert_eq!(lines_of("Founding it, then: no.", 40.0, &wide), [Line::Plain("Founding it, then: no.".into())]);
    }

    #[test]
    fn a_page_is_pressed_unless_it_is_the_one_shown() {
        let w = Shown { tabs: vec![("tab-main".into(), "Faction".into()), ("tab-map".into(), "Map".into())], tab: 1, ..default() };
        assert_eq!(page(&w, 0).as_deref(), Some("tab-main"));
        assert_eq!((page(&w, 1), page(&w, 2)), (None, None));
    }

    #[test]
    fn a_map_marks_its_places_inside_its_edges_and_names_them_beside_it() {
        assert_eq!(mark_at([0.5, 0.25]), [MAP_SIDE / 2.0, MAP_SIDE / 4.0]);
        assert_eq!(mark_at([-1.0, 2.0]), [MARK / 2.0, MAP_SIDE - MARK / 2.0]);
        assert_eq!(mark_at([f32::NAN, 0.5]), [MAP_SIDE / 2.0, MAP_SIDE / 2.0]);
        let map = Map { world: 1, marks: vec![Mark { name: "Hoover Dam".into(), notes: vec!["Held by Khans".into()], at: [1, 2], tone: Tone::Other }, Mark { name: "Nellis".into(), ..default() }] };
        let wide = |t: &str| t.chars().count() as f32;
        assert_eq!(legend(&map, 14.0, &wide), [(Tone::Other, true, "1. Hoover Dam".to_string()), (Tone::Other, false, "Held by Khans".to_string()), (Tone::Free, true, "2. Nellis".to_string())]);
    }

    #[test]
    fn a_row_is_split_and_the_buttons_fit_their_rows() {
        assert_eq!(row_parts("Ann - Leader - here"), ("Ann".to_string(), "Leader   here".to_string()));
        assert_eq!(row_parts("Ann"), ("Ann".to_string(), String::new()));
        // A row too long for its line takes more: the right part goes under the left one.
        let wide = |t: &str| t.chars().count() as f32 * 10.0;
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(row_lines("Ann - Leader", 200.0, &wide), [pair("Ann", "Leader")]);
        assert_eq!(row_lines("Ann of the Mojave - Leader", 200.0, &wide), [pair("Ann of the Mojave", ""), pair("", "Leader")]);
        assert_eq!(row_lines("one two three", 80.0, &wide), [pair("one two", ""), pair("three", "")]);
        assert_eq!(row_height(1), ROW_H);
        // Seven short buttons: four in a row; two long ones: two; one wider than half: one.
        assert_eq!(button_grid(100.0, 7, 820.0).1, 4);
        assert_eq!(button_grid(300.0, 3, 820.0).1, 2);
        assert_eq!(button_grid(500.0, 2, 820.0).1, 1);
        assert_eq!(button_grid(100.0, 2, 820.0).1, 2);
    }
}
