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
//! The words are NVForever's own. Test aid `NVF_PLAY_TEST_ACCOUNT="<seconds>:<action>,..."`
//! (real seconds): `name=<text>`, `password=<text>`, `again=<text>`, `register` (to the
//! form that makes an account), `submit`.

use crate::interface::{amber, bc_supported, u};
use crate::start_menu::{color, highlight, text, wrapped, Faces, Shade, ITEM, LINE};
use crate::ui_pointer::{Button, PointerState};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use nvf_assets::GameData;

const WIDTH: f32 = 760.0;
const TOP: f32 = 170.0;
const PAD: f32 = 24.0;
const STEP: f32 = 30.0;
const BACKING: f32 = 0.92;
const FEATHER: f32 = 30.0;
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
struct AccountLook(Faces);

#[derive(Component)]
struct AccountRoot;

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

/// A line of the form: its act (for a field or a button), its words, its shade.
type Piece = (Option<Act>, String, Shade);

/// What was drawn last: the lines, the one chosen, whether the form was up.
type Drawn = (Vec<Piece>, usize, bool);

fn pieces(screen: &AccountScreen) -> Vec<Piece> {
    let dots = |s: &str| "*".repeat(s.chars().count());
    let mut v = vec![(None, if screen.register { "Make an account on this server" } else { "Log in to this server" }.to_string(), Shade::Bright)];
    v.push((Some(Act::Name), format!("Account: {}", screen.name), Shade::Bright));
    v.push((Some(Act::Password), format!("Password: {}", dots(&screen.password)), Shade::Bright));
    if screen.register {
        v.push((Some(Act::Again), format!("Again: {}", dots(&screen.again)), Shade::Bright));
    }
    let shade = if screen.waiting { Shade::Dim } else { Shade::Bright };
    v.push((Some(Act::Submit), if screen.register { "Make the account" } else { "Log in" }.into(), shade));
    v.push((Some(Act::Switch), if screen.register { "I have an account" } else { "Make an account" }.into(), Shade::Bright));
    v.push((Some(Act::Leave), "Leave the server".into(), Shade::Bright));
    if let Some(n) = &screen.note {
        v.push((None, n.clone(), Shade::Dim));
    }
    v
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
    mut last: Local<Option<Drawn>>,
) {
    let now = if screen.open { pieces(&screen) } else { Vec::new() };
    let key = (now.clone(), screen.selected, screen.open);
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    for e in &roots {
        commands.entity(e).despawn();
    }
    if now.is_empty() {
        return;
    }
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(AccountLook(faces));
        *last = None;
        return;
    };
    let f = &look.0;
    let inner = WIDTH - 2.0 * PAD;
    let chosen = screen.acts().get(screen.selected).copied();
    let height = |(act, t, _): &Piece| match act {
        None => f.small.font.lines(t, Some(inner)).len().max(1) as f32 * STEP + 8.0,
        Some(_) => ITEM + 6.0,
    };
    let total: f32 = now.iter().map(height).sum::<f32>() + 2.0 * PAD;
    commands.spawn((AccountRoot, Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, GlobalZIndex(125))).with_children(|root| {
        root.spawn((Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, BackgroundColor(Color::BLACK.with_alpha(0.6)), Button));
        let panel = Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), margin: UiRect::left(u(-WIDTH / 2.0)), top: u(TOP), width: u(WIDTH), height: u(total), ..default() };
        let backing = images.add(crate::interface::soft_backing_image(WIDTH, total, FEATHER, BACKING));
        root.spawn(panel).with_children(|p| {
            p.spawn((crate::interface::soft_backing_node(0.0, 0.0, WIDTH, total, FEATHER), ImageNode { image_mode: NodeImageMode::Stretch, ..ImageNode::new(backing) }));
            let mut y = PAD;
            for piece in &now {
                let h = height(piece);
                let (act, t, shade) = piece;
                let at = |w: f32, h: f32| Node { position_type: PositionType::Absolute, left: u(PAD), top: u(y), width: u(w), height: u(h), ..default() };
                match act {
                    None => {
                        p.spawn(at(inner, h)).with_children(|n| wrapped(n, &f.small, t, inner, STEP, color(*shade)));
                    }
                    Some(a @ (Act::Name | Act::Password | Act::Again)) => {
                        let node = Node { border: UiRect::all(u(LINE)), ..at(inner, ITEM) };
                        let cursor = if chosen == Some(*a) { "_" } else { "" };
                        let edge = if chosen == Some(*a) { amber(230.0) } else { amber(120.0) };
                        p.spawn((node, BorderColor::all(edge), Button, *a)).with_children(|n| text(n, &f.entry, &format!("{t}{cursor}"), 12.0, ITEM * 0.72, color(Shade::Bright)));
                    }
                    Some(a) => {
                        let node = at(360.0, ITEM);
                        let mut e = if chosen == Some(*a) { p.spawn(highlight(node)) } else { p.spawn(node) };
                        e.insert((Button, *a));
                        e.with_children(|n| text(n, &f.entry, t, 12.0, ITEM * 0.72, color(*shade)));
                    }
                }
                y += h;
            }
        });
    });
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
        let lines: Vec<String> = pieces(&s).into_iter().map(|(_, t, _)| t).collect();
        assert!(lines.contains(&"Password: ************".to_string()));
        assert!(!lines.iter().any(|l| l.contains("whiskey")), "{lines:?}");
        assert_eq!(s.acts(), vec![Act::Name, Act::Password, Act::Again, Act::Submit, Act::Switch, Act::Leave]);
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
