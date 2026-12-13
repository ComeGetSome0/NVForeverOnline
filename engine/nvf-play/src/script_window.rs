//! An online server's script windows (online-server.md §26.63): a server's Lua script shows
//! its player a window (a title, words, a list to pick a line of, a line to type into,
//! buttons); this draws it with the game's own widgets and sends back the button pressed.
//! No code comes from the server: only what is in the window. The network side is
//! nvforever's `online::script_windows`.
//!
//! - **Keys**: Up and Down pick a line of the list, Left and Right (or Tab) a button, Enter
//!   presses it; what is typed goes to the input line when the window has one. Escape
//!   closes the window (the server hears the button `close`). While a window is up no game
//!   control reads a key (`crate::bindings::KeyboardCapture`, set by `crate::pause`).
//! - One window at a time: a new one replaces the one up; the server may close it.
//!
//! The words are the server's (its owner's script) and NVForever's own. Log: `window: ...`.
//!
//! Test aid `NVF_PLAY_TEST_WINDOW="<seconds>:<button>;..."` (real seconds): presses that
//! button of the window up at that time (the list's first line picked).

use crate::interface::{bc_supported, u};
use crate::start_menu::{text, Faces};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use nvf_assets::GameData;

const WIDTH: f32 = 760.0;
const LINE_H: f32 = 24.0;
const PAD: f32 = 12.0;
/// The most list lines shown at once (the list scrolls with the pick).
const LIST_SHOWN: usize = 12;
/// The longest line typed, characters.
const TYPED_MAX: usize = 120;
/// The characters a line of the text is wrapped at: what the window's width holds of the
/// small face [observed: batch 10's live check, a character of it is about 12.7 units wide,
/// and a line of 72 characters ran out of the window].
const WRAP: usize = 56;
/// The most buttons in a row; more go to the next row.
const BUTTONS_ROW: usize = 3;
/// A character's width in the small face, for the buttons' columns [observed, as `WRAP`].
const CHAR_W: f32 = 12.8;

/// How many buttons stand in a row: as many as the longest label leaves room for, three at
/// most (a label is drawn as `[ label ]`).
fn per_row(buttons: &[(String, String)]) -> usize {
    let longest = buttons.iter().map(|b| b.1.chars().count() + 4).max().unwrap_or(6);
    let fit = ((WIDTH - PAD * 2.0) / (longest as f32 * CHAR_W + 8.0)).floor() as usize;
    fit.clamp(1, BUTTONS_ROW).min(buttons.len().max(1))
}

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
        app.init_resource::<ScriptWindows>().insert_resource(WindowAid(aid)).add_systems(Update, (input, draw).chain().in_set(PlaySet::Ui));
    }
}

fn input(mut w: ResMut<ScriptWindows>, mut typed: MessageReader<KeyboardInput>, real: Res<Time<Real>>, mut aid: ResMut<WindowAid>) {
    let events: Vec<KeyboardInput> = typed.read().cloned().collect();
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
    let in_row = per_row(&shown.buttons);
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

/// The text cut into lines of at most [`WRAP`] characters, at spaces where it can be.
fn wrap(t: &str) -> Vec<String> {
    let mut out = Vec::new();
    for para in t.lines() {
        let mut line = String::new();
        for word in para.split(' ') {
            if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > WRAP {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        out.push(line);
    }
    out
}

/// What is drawn: the window, the pick, the button, the typed line.
type Drawn = (Shown, usize, usize, String);

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    w: Res<ScriptWindows>,
    look: Option<Res<WindowLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<WindowRoot>>,
    mut last: Local<Option<Option<Drawn>>>,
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
    let text_lines = wrap(&shown.text);
    let first = picked.saturating_sub(LIST_SHOWN - 1);
    let list: Vec<(usize, &String)> = shown.list.iter().enumerate().skip(first).take(LIST_SHOWN).collect();
    let in_row = per_row(&shown.buttons);
    let button_rows = shown.buttons.len().max(1).div_ceil(in_row);
    let rows = 1 + text_lines.len() + list.len() + usize::from(shown.input.is_some()) + button_rows + 1;
    let height = rows as f32 * LINE_H + PAD * 3.0;
    let amber = Color::srgb(1.0, 0.75, 0.3);
    let grey = Color::srgb(0.85, 0.85, 0.85);
    let row = |p: &mut ChildSpawnerCommands, x: f32, y: f32, wd: f32, t: &str, c: Color, lit: bool| {
        p.spawn((
            Node { position_type: PositionType::Absolute, left: u(x), top: u(y), width: u(wd), height: u(LINE_H), ..default() },
            BackgroundColor(if lit { Color::srgba(1.0, 0.75, 0.3, 0.25) } else { Color::NONE }),
        ))
        .with_children(|n| text(n, &f.small, t, 4.0, LINE_H * 0.8, c));
    };
    commands
        .spawn((
            WindowRoot,
            Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), top: Val::Percent(16.0), margin: UiRect::left(u(-WIDTH / 2.0)), width: u(WIDTH), height: u(height), ..default() },
            GlobalZIndex(76),
            Pickable::IGNORE,
            BackgroundColor(Color::BLACK.with_alpha(0.85)),
            BorderColor::all(amber),
        ))
        .with_children(|p| {
            let inner = WIDTH - PAD * 2.0;
            let mut y = PAD;
            row(p, PAD, y, inner, &shown.title, amber, false);
            y += LINE_H + PAD / 2.0;
            for l in &text_lines {
                row(p, PAD, y, inner, l, Color::WHITE, false);
                y += LINE_H;
            }
            for (i, l) in list {
                row(p, PAD, y, inner, l, if i == picked { Color::WHITE } else { grey }, i == picked);
                y += LINE_H;
            }
            if let Some(hint) = &shown.input {
                let t = if typed.is_empty() { format!("{hint}: _") } else { format!("{hint}: {typed}_") };
                row(p, PAD, y, inner, &t, Color::WHITE, false);
                y += LINE_H;
            }
            y += PAD;
            let bw = inner / in_row as f32;
            if shown.buttons.is_empty() {
                row(p, PAD, y, bw, "[ OK ]", amber, true);
            }
            for (i, (_, label)) in shown.buttons.iter().enumerate() {
                row(p, PAD + bw * (i % in_row) as f32, y + LINE_H * (i / in_row) as f32, bw - 6.0, &format!("[ {label} ]"), if i == button { amber } else { grey }, i == button);
            }
            y += LINE_H * button_rows as f32;
            row(p, PAD, y, inner, "Arrows: pick   Enter: press   Esc: close", Color::srgb(0.6, 0.6, 0.6), false);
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
        assert_eq!(w.pressed, [Pressed { window: "a".into(), button: "ok".into(), selected: Some(1), input: Some("Ann".into()) }]);
        assert_eq!(wrap("a b c").len(), 1);
        assert!(wrap(&"word ".repeat(40)).len() > 1);
    }
}
