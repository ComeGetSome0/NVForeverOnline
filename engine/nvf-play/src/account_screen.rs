//! The log-in screen of an online server (private fork, docs/design/online-server.md
//! §17.2, phase A1; the network side is nvforever `online::accounts`).
//!
//! - **Shown** ([`AccountScreen::show`]) once the server has welcomed a player whose game
//!   names no account, and again after the server refused a log-in or a registration
//!   (its words under the form).
//! - **Log in**: the account's name and its password (shown as dots). **Make an account**:
//!   the name and the password twice. Before anything is sent, the name is checked by the
//!   server's rules (3-24 letters, digits, `_` and `-`), the password's length (8 or more)
//!   and the two passwords against each other. A choice sends [`AccountSubmit`].
//! - **Keys**: Tab, Up and Down go from field to field and to the buttons; typing goes to
//!   the field chosen; Enter takes the button chosen (in a field: the form's first
//!   button); Escape leaves the server (the main menu). While it is up no game control
//!   reads a key (`crate::bindings::KeyboardCapture`, set by `crate::pause`).
//! - **The mouse**: the pointer is free while it is up (`crate::player`'s grab, as the
//!   character creator's), the view does not turn; a click on a field types there, on a
//!   button takes it.
//!
//! - **The look** (owner 2026-12-10/11, online-server.md §26.90, §26.102): an ordinary
//!   form in a terminal's style, not a copy of the game's terminal menu (the owner, on
//!   seeing the first one: "not the gameplay terminal, just that style"). A framed panel
//!   in the middle of the view with the terminal's glass, font 5, colour and scanlines
//!   (`terminal::screen`): a lit title bar, the fields as labelled boxes (the one chosen
//!   has the bright edge and a blinking block after its text), the buttons as boxes (the
//!   one chosen filled, its text dark), the server's words under them. The view behind
//!   (the syncing screen's picture on a first join) is only dimmed. [design] Nothing here
//!   is taken from the original's screens.
//!
//! The words are NVForever's own. Test aid `NVF_PLAY_TEST_ACCOUNT="<seconds>:<action>,..."`
//! (real seconds): `name=<text>`, `password=<text>`, `again=<text>`, `register` (to the
//! form that makes an account), `submit`.

use crate::interface::{at, bc_supported, set_line, u, Face};
use crate::terminal::screen::{self, BASE, BLOCK, CHAR, LINE};
use crate::ui_pointer::{Button, PointerState};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use nvf_assets::GameData;

/// How dark the view behind the form is [design: the syncing screen's picture stays seen].
const SHADE: f32 = 0.5;
/// The panel, interface units [design]: its width, the room at its sides, its frame.
const WIDTH: f32 = 720.0;
const PAD: f32 = 28.0;
const EDGE: f32 = 2.0;
/// The title bar's height; the intro line's top.
const TITLE: f32 = 40.0;
const INTRO_Y: f32 = TITLE + 18.0;
/// The first field's top; a field's box, from one to the next, where the boxes start
/// (after the labels).
const FIELDS_Y: f32 = INTRO_Y + LINE + 20.0;
const FIELD: f32 = 36.0;
const FIELD_STEP: f32 = 48.0;
const FIELD_X: f32 = PAD + 11.0 * CHAR;
/// A button's height, the room between buttons.
const BUTTON: f32 = 38.0;
const BETWEEN: f32 = 12.0;
/// The lines kept for the server's words under the buttons.
const NOTE_LINES: usize = 3;
/// The most stars a password shows (it may be longer than its box).
const DOTS_MAX: usize = 26;
/// The longest name and password typed.
const NAME_MAX: usize = 24;
const PASSWORD_MAX: usize = 128;

/// A choice of the form, for the network side.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct AccountSubmit {
    pub name: String,
    pub password: String,
    pub register: bool,
}

/// What can be chosen, in order.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Name,
    Password,
    Again,
    Submit,
    Switch,
    Leave,
}

/// The screen (module notes).
#[derive(Resource, Default)]
pub struct AccountScreen {
    open: bool,
    register: bool,
    name: String,
    password: String,
    again: String,
    selected: usize,
    /// The server's words, or the form's own, under it.
    note: Option<String>,
    /// Sent, waiting for the server's answer.
    waiting: bool,
}

impl AccountScreen {
    /// Show the form, with `note` under it (the server's refusal), or keep it shown.
    pub fn show(&mut self, note: Option<String>) {
        if !self.open {
            self.open = true;
            self.selected = 0;
        }
        self.waiting = false;
        self.password.clear();
        self.again.clear();
        if note.is_some() {
            self.note = note;
        }
    }

    /// The server took the log-in: the form goes.
    pub fn hide(&mut self) {
        *self = AccountScreen::default();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn acts(&self) -> Vec<Act> {
        let mut v = vec![Act::Name, Act::Password];
        if self.register {
            v.push(Act::Again);
        }
        v.extend([Act::Submit, Act::Switch, Act::Leave]);
        v
    }

    /// Why the form cannot be sent yet, if it cannot.
    fn not_ready(&self) -> Option<&'static str> {
        let n = self.name.chars().count();
        if !(3..=24).contains(&n) || !self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Some("A name is 3 to 24 letters, digits, _ or -.");
        }
        if self.password.chars().count() < 8 {
            return Some("A password is at least 8 characters.");
        }
        if self.register && self.password != self.again {
            return Some("The two passwords differ.");
        }
        None
    }

    /// Send the form, if it is ready.
    fn submit(&mut self, out: &mut MessageWriter<AccountSubmit>) {
        if self.waiting {
            return;
        }
        if let Some(why) = self.not_ready() {
            self.note = Some(why.into());
            return;
        }
        info!("account screen: {} {}", if self.register { "making the account" } else { "logging in as" }, self.name);
        out.write(AccountSubmit { name: self.name.clone(), password: self.password.clone(), register: self.register });
        self.waiting = true;
        self.note = Some(if self.register { "Making the account..." } else { "Logging in..." }.into());
    }
}

#[derive(Resource, Default)]
struct AccountAid(Vec<(f32, String)>);

#[derive(Resource)]
struct AccountLook(screen::Faces);

#[derive(Component)]
struct AccountRoot;

/// The blinking block.
#[derive(Component)]
struct Cursor;

pub struct AccountScreenPlugin;

impl Plugin for AccountScreenPlugin {
    fn build(&self, app: &mut App) {
        let mut aid = Vec::new();
        if let Ok(v) = std::env::var("NVF_PLAY_TEST_ACCOUNT") {
            for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                match part.split_once(':').and_then(|(t, a)| Some((t.trim().parse::<f32>().ok()?, a.trim().to_string()))) {
                    Some(x) => aid.push(x),
                    None => warn!("NVF_PLAY_TEST_ACCOUNT: {part:?}: expected <seconds>:<action>"),
                }
            }
            aid.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        app.init_resource::<AccountScreen>().insert_resource(AccountAid(aid)).add_message::<AccountSubmit>().add_systems(Update, (input, draw).chain().in_set(PlaySet::Ui));
    }
}

#[allow(clippy::too_many_arguments)]
fn input(
    real: Res<Time<Real>>,
    mut aid: ResMut<AccountAid>,
    mut screen: ResMut<AccountScreen>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<KeyboardInput>,
    buttons: Query<(&PointerState, &Act), Changed<PointerState>>,
    mut out: MessageWriter<AccountSubmit>,
    mut menu: MessageWriter<crate::pause::MainMenuRequest>,
) {
    let typed: Vec<KeyboardInput> = typed.read().cloned().collect();
    let now = real.elapsed_secs();
    while aid.0.first().is_some_and(|(t, _)| *t <= now) {
        let (_, a) = aid.0.remove(0);
        info!("test aid NVF_PLAY_TEST_ACCOUNT: {}", if a.starts_with("password=") || a.starts_with("again=") { "(a password)" } else { a.as_str() });
        if let Some(t) = a.strip_prefix("name=") {
            screen.name = t.to_string();
        } else if let Some(t) = a.strip_prefix("password=") {
            screen.password = t.to_string();
        } else if let Some(t) = a.strip_prefix("again=") {
            screen.again = t.to_string();
        } else if a == "register" {
            screen.register = true;
        } else if a == "submit" {
            screen.submit(&mut out);
        }
    }
    if !screen.open {
        return;
    }
    let list = screen.acts();
    screen.selected = screen.selected.min(list.len() - 1);
    let mut chosen = None;
    for (p, act) in &buttons {
        if let Some(i) = list.iter().position(|a| a == act) {
            // A click chooses; the pointer passing over a line does not move the typing
            // from the field chosen (the owner's online test of 2026-11-28).
            if *p == PointerState::Pressed {
                chosen = Some(*act);
                screen.selected = i;
            }
        }
    }
    let field = list.get(screen.selected).copied().filter(|a| matches!(a, Act::Name | Act::Password | Act::Again));
    for k in typed.iter().filter(|k| k.state.is_pressed()) {
        match &k.logical_key {
            Key::Tab | Key::ArrowDown => screen.selected = (screen.selected + 1) % list.len(),
            Key::ArrowUp => screen.selected = (screen.selected + list.len() - 1) % list.len(),
            Key::Enter => chosen = Some(field.map_or(list[screen.selected], |_| Act::Submit)),
            Key::Escape => chosen = Some(Act::Leave),
            Key::Backspace => {
                let s = match field {
                    Some(Act::Name) => Some(&mut screen.name),
                    Some(Act::Password) => Some(&mut screen.password),
                    Some(Act::Again) => Some(&mut screen.again),
                    _ => None,
                };
                if let Some(s) = s {
                    s.pop();
                }
            }
            _ => {
                let Some(t) = k.text.as_deref() else { continue };
                let (s, max) = match field {
                    Some(Act::Name) => (&mut screen.name, NAME_MAX),
                    Some(Act::Password) => (&mut screen.password, PASSWORD_MAX),
                    Some(Act::Again) => (&mut screen.again, PASSWORD_MAX),
                    _ => continue,
                };
                for c in t.chars().filter(|c| !c.is_control()) {
                    if s.chars().count() < max {
                        s.push(c);
                    }
                }
            }
        }
    }
    if field.is_none() && keys.just_pressed(KeyCode::Space) {
        chosen = list.get(screen.selected).copied();
    }
    match chosen {
        Some(Act::Submit) => screen.submit(&mut out),
        Some(Act::Switch) => {
            screen.register = !screen.register;
            screen.again.clear();
            screen.note = None;
        }
        Some(Act::Leave) => {
            info!("account screen: leaving the server for the main menu");
            screen.hide();
            menu.write(crate::pause::MainMenuRequest);
        }
        Some(a) => screen.selected = list.iter().position(|x| *x == a).unwrap_or(0),
        None => {}
    }
}

/// What the form says: the title bar's two ends, a line under it, the fields (their
/// text as shown) and the buttons (each dim or not), the keys, the server's words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Page {
    title: [&'static str; 2],
    intro: &'static str,
    rows: Vec<(Act, String, bool)>,
    keys: &'static str,
    note: String,
}

fn is_field(a: Act) -> bool {
    matches!(a, Act::Name | Act::Password | Act::Again)
}

/// A field's label.
fn label(a: Act) -> &'static str {
    match a {
        Act::Name => "ACCOUNT",
        Act::Password => "PASSWORD",
        _ => "AGAIN",
    }
}

fn page(screen: &AccountScreen) -> Page {
    let dots = |s: &str| "*".repeat(s.chars().count().min(DOTS_MAX));
    let r = screen.register;
    let mut rows = vec![(Act::Name, screen.name.clone(), false), (Act::Password, dots(&screen.password), false)];
    if r {
        rows.push((Act::Again, dots(&screen.again), false));
    }
    rows.push((Act::Submit, if r { "MAKE THE ACCOUNT" } else { "LOG IN" }.into(), screen.waiting));
    rows.push((Act::Switch, if r { "I HAVE AN ACCOUNT" } else { "NEW ACCOUNT" }.into(), false));
    rows.push((Act::Leave, "LEAVE THE SERVER".into(), false));
    Page {
        title: ["NVFOREVER ONLINE", if r { "NEW ACCOUNT" } else { "LOG IN" }],
        intro: if r { "Choose a name and a password." } else { "Your account's name and password." },
        rows,
        keys: "[TAB] NEXT   [ENTER] OK   [ESC] LEAVE",
        note: screen.note.clone().unwrap_or_default(),
    }
}

/// What was drawn last: the page, the row chosen, whether the form was up.
type Drawn = (Page, usize, bool);

/// One line of the terminal's font from its top; its width.
fn line(p: &mut ChildSpawnerCommands, face: &Face, s: &str, x: f32, top: f32, color: Color) -> f32 {
    let Some(l) = face.font.lines(s, None).into_iter().next() else { return 0.0 };
    set_line(p, face, &l, x, top + BASE, color);
    l.width
}

/// Where the form's boxes stand on the panel, by the number of fields: each button's box
/// (Submit, Switch, Leave), the note's top, the keys' top, the panel's height.
fn layout(fields: usize) -> ([Rect; 3], f32, f32, f32) {
    let inner = WIDTH - 2.0 * PAD;
    let y = FIELDS_Y + fields as f32 * FIELD_STEP + BETWEEN;
    let half = (inner - BETWEEN) / 2.0;
    let second = y + BUTTON + BETWEEN;
    let boxes = [
        Rect::new(PAD, y, PAD + inner, y + BUTTON),
        Rect::new(PAD, second, PAD + half, second + BUTTON),
        Rect::new(PAD + half + BETWEEN, second, PAD + inner, second + BUTTON),
    ];
    let note = second + BUTTON + 16.0;
    let keys = note + NOTE_LINES as f32 * LINE + 10.0;
    (boxes, note, keys, keys + LINE + 20.0)
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    screen: Res<AccountScreen>,
    look: Option<Res<AccountLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<AccountRoot>>,
    mut blinks: Query<&mut Visibility, With<Cursor>>,
    real: Res<Time<Real>>,
    mut last: Local<Option<Drawn>>,
) {
    let on = ((real.elapsed_secs() / screen::BLINK_SECONDS) as u32).is_multiple_of(2);
    for mut v in &mut blinks {
        v.set_if_neq(if on { Visibility::Inherited } else { Visibility::Hidden });
    }
    let key = (if screen.open { page(&screen) } else { Page::default() }, screen.selected, screen.open);
    if last.as_ref() == Some(&key) {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    if !screen.open {
        *last = Some(key);
        return;
    }
    let Some(look) = look else {
        commands.insert_resource(AccountLook(screen::load_faces(data.as_deref(), &mut images, bc_supported(formats.as_deref()))));
        *last = None;
        return;
    };
    let f = &look.0;
    let (face, lit_face) = (&f.text, &f.lit);
    let p = &key.0;
    let chosen = screen.acts().get(screen.selected).copied();
    let (bright, dim, dark) = (screen::bright(), screen::read_green(), screen::lit_text());
    let fill = bright.with_alpha(224.0 / 255.0);
    let full = Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() };
    let fields = p.rows.iter().filter(|r| is_field(r.0)).count();
    let (boxes, note_y, keys_y, height) = layout(fields);
    let inner = WIDTH - 2.0 * PAD;
    let field_top = |i: usize| FIELDS_Y + i as f32 * FIELD_STEP;
    let field_inset = (FIELD - LINE) / 2.0;
    let button_inset = (BUTTON - LINE) / 2.0;
    let centre = |t: &str, r: Rect| r.min.x + (r.width() - face.font.width(t)) / 2.0;
    // Over the syncing screen (150), which a first join holds up until the log-in is done
    // (online-server.md §26.92: the form was hidden behind it for 30 s); under the pause
    // menu's forms and the loading screen.
    commands.spawn((AccountRoot, Name::new("Account screen"), full.clone(), GlobalZIndex(160))).with_children(|root| {
        root.spawn((full, BackgroundColor(Color::BLACK.with_alpha(SHADE)), Button));
        // In the view's middle, whatever the UI scale.
        let panel = Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), top: Val::Percent(50.0), margin: UiRect { left: u(-WIDTH / 2.0), top: u(-height / 2.0), ..default() }, width: u(WIDTH), height: u(height), overflow: Overflow::clip(), ..default() };
        root.spawn(panel).with_children(|c| {
            screen::glass_sized(c, f, Vec2::new(WIDTH, height));
            // The ink under the scanlines: the bright text.
            line(c, face, p.intro, PAD, INTRO_Y, bright);
            let mut cursor = None;
            for (i, (act, t, _)) in p.rows.iter().enumerate().filter(|(_, r)| is_field(r.0)) {
                let top = field_top(i) + field_inset;
                line(c, face, label(*act), PAD, top, if chosen == Some(*act) { bright } else { dim });
                let w = line(c, face, t, FIELD_X + 10.0, top, bright);
                if chosen == Some(*act) {
                    cursor = Some(Vec2::new(FIELD_X + 10.0 + w + if t.is_empty() { 0.0 } else { 3.0 }, top));
                }
            }
            for ((act, t, is_dim), r) in p.rows.iter().filter(|r| !is_field(r.0)).zip(boxes) {
                if chosen != Some(*act) {
                    line(c, face, t, centre(t, r), r.min.y + button_inset, if *is_dim { dim } else { bright });
                }
            }
            for (i, l) in face.font.lines(&p.note, Some(inner)).iter().take(NOTE_LINES).enumerate() {
                set_line(c, face, l, PAD, note_y + i as f32 * LINE + BASE, bright);
            }
            line(c, face, p.keys, PAD + (inner - face.font.width(p.keys)) / 2.0, keys_y, dim);
            // [design] The fills and edges lie over the scanlines, as a terminal's lit
            // cells do (`screen::OVER_LINES`); here by the order drawn, the form being
            // one of the window's own nodes. The scanlines keep the terminal canvas's
            // pitch: their node has its height, the panel clips it.
            screen::scanlines(c, f);
            c.spawn((at(0.0, 0.0, WIDTH, TITLE), BackgroundColor(fill)));
            line(c, lit_face, p.title[0], PAD, (TITLE - LINE) / 2.0, dark);
            line(c, lit_face, p.title[1], WIDTH - PAD - face.font.width(p.title[1]), (TITLE - LINE) / 2.0, dark);
            // The fields' boxes: what the pointer takes.
            for (i, (act, _, _)) in p.rows.iter().enumerate().filter(|(_, r)| is_field(r.0)) {
                let edge = if chosen == Some(*act) { bright } else { dim };
                c.spawn((Node { border: UiRect::all(u(EDGE)), ..at(FIELD_X, field_top(i), WIDTH - PAD - FIELD_X, FIELD) }, BorderColor::all(edge), Button, *act));
            }
            // The buttons: the one chosen filled, its text dark.
            for ((act, t, is_dim), r) in p.rows.iter().filter(|r| !is_field(r.0)).zip(boxes) {
                let is_chosen = chosen == Some(*act);
                let node = Node { border: UiRect::all(u(EDGE)), ..at(r.min.x, r.min.y, r.width(), r.height()) };
                let edge = if *is_dim || !is_chosen { dim } else { bright };
                let mut e = c.spawn((node, BorderColor::all(edge), Button, *act));
                if is_chosen {
                    e.insert(BackgroundColor(if *is_dim { dim } else { fill }));
                    // Inside the edge: a child's place is counted from within it.
                    e.with_children(|b| {
                        line(b, lit_face, t, centre(t, r) - r.min.x - EDGE, button_inset - EDGE, dark);
                    });
                }
            }
            if let Some(at_block) = cursor {
                c.spawn((Cursor, at(at_block.x, at_block.y + BASE - 18.0, BLOCK, BLOCK), BackgroundColor(bright), if on { Visibility::Inherited } else { Visibility::Hidden }));
            }
            // The frame.
            c.spawn((Node { border: UiRect::all(u(EDGE)), ..at(0.0, 0.0, WIDTH, height) }, BorderColor::all(bright)));
        });
    });
    *last = Some(key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_is_checked_before_it_is_sent_and_shows_no_password() {
        let mut s = AccountScreen::default();
        s.show(None);
        s.name = "Ca".into();
        s.password = "longenough".into();
        assert_eq!(s.not_ready(), Some("A name is 3 to 24 letters, digits, _ or -."));
        s.name = "Cass".into();
        s.password = "short".into();
        assert_eq!(s.not_ready(), Some("A password is at least 8 characters."));
        s.password = "whiskey-sour".into();
        assert_eq!(s.not_ready(), None);
        s.register = true;
        s.again = "whiskey".into();
        assert_eq!(s.not_ready(), Some("The two passwords differ."));
        s.again = "whiskey-sour".into();
        assert_eq!(s.not_ready(), None);
        let lines: Vec<String> = page(&s).rows.into_iter().map(|(_, t, _)| t).collect();
        assert!(lines.contains(&"************".to_string()));
        assert!(!lines.iter().any(|l| l.contains("whiskey")), "{lines:?}");
        s.password = "x".repeat(100);
        assert!(page(&s).rows.contains(&(Act::Password, "*".repeat(DOTS_MAX), false)));
        assert_eq!(s.acts(), vec![Act::Name, Act::Password, Act::Again, Act::Submit, Act::Switch, Act::Leave]);
    }

    #[test]
    fn the_form_fits_its_panel_and_its_boxes() {
        let inner = WIDTH - 2.0 * PAD;
        for register in [false, true] {
            let mut s = AccountScreen { register, ..default() };
            s.show(None);
            s.name = "W".repeat(NAME_MAX);
            s.password = "x".repeat(PASSWORD_MAX);
            s.again = s.password.clone();
            let p = page(&s);
            let fields = p.rows.iter().filter(|r| is_field(r.0)).count();
            let (boxes, note, keys, height) = layout(fields);
            assert!(boxes[1].max.x < boxes[2].min.x && boxes[2].max.x <= WIDTH - PAD && boxes[0].max.y < boxes[1].min.y);
            assert!(boxes[1].max.y < note && note < keys && keys + LINE < height);
            // Font 5 gives every character the same room.
            let room = |t: &str| t.chars().count() as f32 * CHAR;
            assert!(room(p.intro) <= inner && room(p.keys) <= inner);
            assert!(room(p.title[0]) + room(p.title[1]) + CHAR <= inner);
            for ((_, t, _), r) in p.rows.iter().filter(|r| !is_field(r.0)).zip(boxes) {
                assert!(room(t) + 2.0 * CHAR <= r.width(), "{t}");
            }
            for (a, t, _) in p.rows.iter().filter(|r| is_field(r.0)) {
                assert!(PAD + room(label(*a)) + CHAR <= FIELD_X, "{}", label(*a));
                assert!(FIELD_X + 10.0 + room(t) + 3.0 + BLOCK <= WIDTH - PAD - EDGE, "{t}");
            }
        }
    }

    #[test]
    fn a_refusal_keeps_the_name_and_clears_the_passwords() {
        let mut s = AccountScreen::default();
        s.show(None);
        s.name = "Cass".into();
        s.password = "whiskey-sour".into();
        s.waiting = true;
        s.show(Some("wrong name or password".into()));
        assert_eq!((s.name.as_str(), s.password.as_str(), s.waiting), ("Cass", "", false));
        assert_eq!(s.note.as_deref(), Some("wrong name or password"));
    }
}
