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
//! - **The look** (owner 2026-12-10, online-server.md §26.90): a terminal's screen, flat over the darkened
//!   view as `crate::terminal` draws one without its monitor: the same glass, font 5,
//!   scanlines and colours (`terminal::screen`). The header and the form type out when
//!   the screen comes up and when it changes between logging in and making an account
//!   ([`TYPE_RATE`]); the field chosen has the prompt and a blinking block after its
//!   text, the button chosen the lit box of a terminal's chosen row; the server's words
//!   stand on the result line at the bottom. [design] Nothing here is taken from the
//!   original's screens: the layout follows our own terminal menu's.
//!
//! The words are NVForever's own. Test aid `NVF_PLAY_TEST_ACCOUNT="<seconds>:<action>,..."`
//! (real seconds): `name=<text>`, `password=<text>`, `again=<text>`, `register` (to the
//! form that makes an account), `submit`.

use crate::interface::{at, bc_supported, from_top, set_line, u, Face};
use crate::terminal::screen::{self, BASE, BLOCK, CANVAS, CANVAS_TOP, CHAR, LINE, LIST_ROW, LIST_WIDTH, MENU_HEADER_Y, MENU_X, RESULT_GAP, RESULT_X};
use crate::ui_pointer::{Button, PointerState};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use nvf_assets::GameData;

/// How dark the view behind the screen is (the flat terminal's shade) [design].
const SHADE: f32 = 0.88;
/// The characters a second the screen types out at [design: about a second for the form;
/// a terminal's page, several times as long, takes as long at `screen::TYPE_RATE`].
const TYPE_RATE: f32 = 160.0;
/// Where the form's parts stand on the canvas, down from its top [design].
const INTRO_Y: f32 = 160.0;
const SEPARATOR_Y: f32 = 196.0;
const ROWS_Y: f32 = 216.0;
/// Between the fields and the buttons.
const GAP: f32 = 16.0;
/// The most dots a password shows (it may be longer than the row).
const DOTS_MAX: usize = 30;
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

/// What the screen says: the header (centred), a line under it, the fields and buttons
/// (each dim or not), the keys, the server's words.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Page {
    head: [String; 3],
    intro: String,
    rows: Vec<(Act, String, bool)>,
    keys: String,
    note: String,
}

impl Page {
    /// Its characters, in the order they type out.
    fn chars(&self) -> usize {
        self.head.iter().chain([&self.intro]).chain(self.rows.iter().map(|r| &r.1)).chain([&self.keys, &self.note]).map(|t| t.chars().count()).sum()
    }

    /// The page with only its first `n` characters typed.
    fn typed(&self, mut n: usize) -> Page {
        let mut cut = |t: &String| -> String {
            let k = t.chars().count().min(n);
            n -= k;
            t.chars().take(k).collect()
        };
        let head = [cut(&self.head[0]), cut(&self.head[1]), cut(&self.head[2])];
        let intro = cut(&self.intro);
        let rows = self.rows.iter().map(|(a, t, dim)| (*a, cut(t), *dim)).collect();
        Page { head, intro, rows, keys: cut(&self.keys), note: cut(&self.note) }
    }
}

fn is_field(a: Act) -> bool {
    matches!(a, Act::Name | Act::Password | Act::Again)
}

fn page(screen: &AccountScreen) -> Page {
    let dots = |s: &str| "*".repeat(s.chars().count().min(DOTS_MAX));
    let r = screen.register;
    let head = ["NVFOREVER ONLINE", "ACCOUNT TERMINAL", if r { "NEW ACCOUNT" } else { "LOG IN" }].map(String::from);
    let intro = if r { "Choose a name and a password for this server." } else { "Give your account's name and password." }.to_string();
    let mut rows = vec![(Act::Name, format!("ACCOUNT:  {}", screen.name), false), (Act::Password, format!("PASSWORD: {}", dots(&screen.password)), false)];
    if r {
        rows.push((Act::Again, format!("AGAIN:    {}", dots(&screen.again)), false));
    }
    rows.push((Act::Submit, if r { "Make the account" } else { "Log in" }.into(), screen.waiting));
    rows.push((Act::Switch, if r { "I have an account" } else { "Make an account" }.into(), false));
    rows.push((Act::Leave, "Leave the server".into(), false));
    Page { head, intro, rows, keys: "[TAB] NEXT   [ENTER] TAKE   [ESC] LEAVE".into(), note: screen.note.clone().unwrap_or_default() }
}

/// What was drawn last: the page as far as it had typed, the row chosen, whether the
/// screen was up.
type Drawn = (Page, usize, bool);

/// One line of the terminal's font from its top; its width.
fn line(p: &mut ChildSpawnerCommands, face: &Face, s: &str, x: f32, top: f32, color: Color) -> f32 {
    let Some(l) = face.font.lines(s, None).into_iter().next() else { return 0.0 };
    set_line(p, face, &l, x, top + BASE, color);
    l.width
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
    mut began: Local<Option<(bool, f32)>>,
) {
    let now = real.elapsed_secs();
    // The page types out from when the screen came up or changed its form.
    if !screen.open {
        *began = None;
    } else if began.is_none_or(|(r, _)| r != screen.register) {
        *began = Some((screen.register, now));
    }
    let whole = if screen.open { page(&screen) } else { Page::default() };
    let typed_out = began.map_or(0, |(_, t)| ((now - t) * TYPE_RATE) as usize);
    let done = typed_out >= whole.chars();
    let shown = if done { whole } else { whole.typed(typed_out) };
    let on = done && ((now / screen::BLINK_SECONDS) as u32).is_multiple_of(2);
    for mut v in &mut blinks {
        v.set_if_neq(if on { Visibility::Inherited } else { Visibility::Hidden });
    }
    let key = (shown, screen.selected, screen.open);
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
    let (bright, dim) = (screen::bright(), screen::read_green());
    let full = Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() };
    // Where each row stands: the fields, a gap, the buttons.
    let fields = p.rows.iter().filter(|r| is_field(r.0)).count();
    let top_of = |i: usize| ROWS_Y + i as f32 * LIST_ROW + if i >= fields { GAP } else { 0.0 };
    let inset = (LIST_ROW - LINE) / 2.0;
    // The server's words, wrapped, their last line on the result line.
    let result_y = CANVAS.y - LINE - RESULT_GAP;
    let note = face.font.lines(&p.note, Some(CANVAS.x - 2.0 * MENU_X - RESULT_X));
    let note_y = result_y - note.len().saturating_sub(1) as f32 * LINE;
    // Over the syncing screen (150), which a first join holds up until the log-in is done
    // (online-server.md §26.92: the form was hidden behind it for 30 s); under the pause
    // menu's forms and the loading screen.
    commands.spawn((AccountRoot, Name::new("Account screen"), full.clone(), GlobalZIndex(160))).with_children(|root| {
        root.spawn((full, BackgroundColor(Color::BLACK.with_alpha(SHADE)), Button));
        let canvas = Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), margin: UiRect::left(u(-CANVAS.x / 2.0)), top: from_top(CANVAS_TOP, 0.5), width: u(CANVAS.x), height: u(CANVAS.y), overflow: Overflow::clip(), ..default() };
        root.spawn(canvas).with_children(|c| {
            screen::glass(c, f);
            let mut y = MENU_HEADER_Y;
            for t in &p.head {
                line(c, face, t, (CANVAS.x - face.font.width(t)) / 2.0, y, bright);
                y += LINE;
            }
            line(c, face, &p.intro, MENU_X, INTRO_Y, bright);
            let mut cursor = None;
            for (i, (act, t, is_dim)) in p.rows.iter().enumerate() {
                let top = top_of(i);
                let is_chosen = chosen == Some(*act);
                // A row not typed yet shows nothing, its prompt neither.
                if t.is_empty() || (is_chosen && !is_field(*act)) {
                    continue;
                }
                let mark = if is_chosen || !is_field(*act) { ">" } else { " " };
                c.spawn((at(MENU_X, top, LIST_WIDTH, LIST_ROW), Button, *act)).with_children(|b| {
                    let w = line(b, face, &format!("{mark} {t}"), 0.0, inset, if *is_dim { dim } else { bright });
                    if is_chosen {
                        cursor = Some(Vec2::new(MENU_X + w + 3.0, top + inset));
                    }
                });
            }
            line(c, face, &p.keys, MENU_X, note_y - 2.0 * LINE, dim);
            line(c, face, ">", MENU_X, note_y, bright);
            let mut end = 0.0;
            for (i, l) in note.iter().enumerate() {
                set_line(c, face, l, MENU_X + RESULT_X, note_y + i as f32 * LINE + BASE, bright);
                end = l.width + CHAR;
            }
            // [design] The fills lie over the scanlines, as on a terminal's screen
            // (`screen::OVER_LINES`); here by the order drawn, the screen being one of
            // the window's own.
            screen::scanlines(c, f);
            c.spawn((at(MENU_X, SEPARATOR_Y, LIST_WIDTH, 2.0), BackgroundColor(bright)));
            for (i, (act, t, _)) in p.rows.iter().enumerate() {
                if chosen != Some(*act) || is_field(*act) {
                    continue;
                }
                let s = format!("> {t}");
                let w = face.font.width(&s);
                c.spawn((at(MENU_X, top_of(i), LIST_WIDTH, LIST_ROW), Button, *act)).with_children(|b| {
                    if !t.is_empty() {
                        b.spawn((at(0.0, 2.0, w + CHAR, LIST_ROW - 4.0), BackgroundColor(bright.with_alpha(224.0 / 255.0))));
                        line(b, lit_face, &s, 0.0, inset, screen::lit_text());
                    }
                });
            }
            // The block: after the chosen field's text, or on the result line.
            let at_block = cursor.unwrap_or(Vec2::new(MENU_X + RESULT_X + end, result_y));
            c.spawn((Cursor, at(at_block.x, at_block.y + BASE - 18.0, BLOCK, BLOCK), BackgroundColor(bright), if on { Visibility::Inherited } else { Visibility::Hidden }));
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
        assert!(lines.contains(&"PASSWORD: ************".to_string()));
        assert!(!lines.iter().any(|l| l.contains("whiskey")), "{lines:?}");
        s.password = "x".repeat(100);
        assert!(page(&s).rows.contains(&(Act::Password, format!("PASSWORD: {}", "*".repeat(DOTS_MAX)), false)));
        assert_eq!(s.acts(), vec![Act::Name, Act::Password, Act::Again, Act::Submit, Act::Switch, Act::Leave]);
    }

    #[test]
    fn the_page_types_out_in_reading_order() {
        let mut s = AccountScreen::default();
        s.show(Some("wrong name or password".into()));
        s.name = "Cass".into();
        let p = page(&s);
        assert_eq!(p.typed(p.chars()), p);
        let t = p.typed(20);
        assert_eq!((t.head[0].as_str(), t.head[1].as_str(), t.head[2].as_str()), ("NVFOREVER ONLINE", "ACCO", ""));
        assert_eq!(t.rows.len(), p.rows.len(), "the rows keep their places while the text comes");
        assert!(t.rows.iter().all(|r| r.1.is_empty()) && t.note.is_empty());
        assert_eq!(t.chars(), 20);
        // The whole form at the rate: about a second.
        assert!((0.5..1.5).contains(&(p.chars() as f32 / TYPE_RATE)), "{}", p.chars());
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
