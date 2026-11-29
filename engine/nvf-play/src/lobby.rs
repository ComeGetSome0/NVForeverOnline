//! The online screens (private fork, not upstream; the network side is nvforever
//! `coop.rs`). The main menu's Join Server entry opens the join screen: the server's
//! address typed in, Join, and once the server answers the game starts again in the
//! world joined to it ([`JoinRun`]), where the server puts this player's character (the
//! log-in screen first, `crate::account_screen`).
//!
//! The pause menu's Online entry ([`Mode::Host`]) shows who is on the server and Leave
//! Server (queue item 82), and the Emotes menu.
//!
//! The screen is drawn over the menu that opened it and takes the keys while it is up
//! ([`LobbyScreen::holds_input`]); it asks the network side for things with
//! [`LobbyRequest`] and shows what [`LobbyState`] says.
//!
//! Test aid `NVF_PLAY_TEST_LOBBY="<seconds>:<action>,..."` (real seconds from the start):
//! `code=<address>` types an address, `join`, `open` (the screen as the pause menu opens
//! it), `leave`, `back`, `shot=<file>` (a screenshot); for the Emotes menu,
//! `emotes` (open it), `slot=<n>` (1-8: choose a slot), `equip=<emote>` (put the emote,
//! by key, in the slot chosen), `empty` (empty it).
//!
//! The Emotes menu (queue item 137) chooses the eight emotes of the emote wheel
//! (`crate::emotes`): a slot, then the emote for it, from every emote the load order has,
//! by category. One already in another slot swaps with it; a slot can be emptied.

use crate::interface::{amber, bc_supported, u};
use crate::start_menu::{color, highlight, text, wrapped, Faces, Shade, ITEM, LINE};
use crate::ui_pointer::{Button, PointerState};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use nvf_assets::GameData;

/// The screen's width and top, interface units.
const WIDTH: f32 = 820.0;
const TOP: f32 = 150.0;
const PAD: f32 = 24.0;
/// Small print's line step.
const STEP: f32 = 30.0;
/// Emotes and their categories' headings shown at once.
const EMOTE_ROWS: usize = 10;
/// Players a lobby takes: the host and `nvf_coop::net::MAX_GUESTS` guests (nvforever's
/// co-op tests check the two agree).
pub const LOBBY_PLAYERS: usize = 6;
/// The longest address typed (a domain and its port).
const MAX_TYPED: usize = 64;

/// Which screen is up: the pause menu's (who is on the server; the Emotes menu), or the
/// main menu's join screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Host,
    Join,
}

/// What the screen asks of the network side.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub enum LobbyRequest {
    /// A guest leaves its server.
    Leave,
    /// Join the server at this address.
    Find(String),
    /// Stop looking (or leave the server found, at the main menu).
    Cancel,
}

/// The join screen found its server from the main menu: the game starts again in the
/// world with `--join` this address (nvforever `handoff`, as a load does), so the world
/// behind the menu (the new game's opening) is never the one played online.
#[derive(Message, Debug, Clone, PartialEq, Eq)]
pub struct JoinRun(pub String);

/// A guest's search for its server.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Joining {
    #[default]
    Idle,
    Finding,
    /// The server answered and keeps a place.
    Found,
    Failed(String),
}

/// What the network side says (written by nvforever `coop.rs`).
#[derive(Resource, Debug, Clone, Default, PartialEq, Eq)]
pub struct LobbyState {
    /// The players on the server, this game's first.
    pub players: Vec<String>,
    pub joining: Joining,
    /// This game is on a server.
    pub guest: bool,
}

/// The screen: which is up, what is typed.
#[derive(Resource, Default)]
pub struct LobbyScreen {
    mode: Option<Mode>,
    typed: String,
    selected: usize,
    /// The frame count as of the screen's last run, and when it opened and closed: the
    /// keys of those frames were the menu's (or are the menu's again).
    frame: u32,
    opened: u32,
    closed: Option<u32>,
    /// The Emotes menu is up: `Some(slot)` while choosing the emote for that slot.
    emotes: Option<Option<usize>>,
    /// The loadout and the emotes the load order has, as of this frame (from
    /// `crate::emotes`).
    loadout: [Option<usize>; crate::emotes::SLOTS],
    installed: Vec<usize>,
}

impl LobbyScreen {
    /// Open `mode`'s screen (from a menu's entry).
    pub fn open(&mut self, mode: Mode) {
        info!("lobby: {mode:?} screen");
        self.mode = Some(mode);
        self.selected = 0;
        self.emotes = None;
        self.opened = self.frame;
    }

    pub fn is_open(&self) -> bool {
        self.mode.is_some()
    }

    /// Whether the menus under it should leave the keys and the pointer alone this frame.
    pub fn holds_input(&self) -> bool {
        self.mode.is_some() || self.closed.is_some_and(|f| self.frame <= f + 1)
    }

    fn close(&mut self) {
        self.mode = None;
        self.closed = Some(self.frame);
    }
}

/// `NVF_PLAY_TEST_LOBBY`: (seconds, action), soonest first.
#[derive(Resource, Default)]
struct LobbyAid(Vec<(f32, String)>);

#[derive(Resource)]
struct LobbyLook(Faces);

#[derive(Component)]
struct LobbyRoot;

#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Leave,
    Join,
    Back,
    /// Open the Emotes menu.
    Emotes,
    /// Choose a slot (0-based) of the loadout.
    Slot(usize),
    /// Put this emote (catalogue index) in the slot chosen.
    Equip(usize),
    /// Empty the slot chosen.
    Empty,
}

pub struct LobbyPlugin;

impl Plugin for LobbyPlugin {
    fn build(&self, app: &mut App) {
        let mut aid = Vec::new();
        if let Ok(v) = std::env::var("NVF_PLAY_TEST_LOBBY") {
            for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                match part.split_once(':').and_then(|(t, a)| Some((t.trim().parse::<f32>().ok()?, a.trim().to_string()))) {
                    Some(x) => aid.push(x),
                    None => warn!("NVF_PLAY_TEST_LOBBY: {part:?}: expected <seconds>:<action>"),
                }
            }
            aid.sort_by(|a, b| a.0.total_cmp(&b.0));
            // Not for a game a load starts (it inherits the environment).
            std::env::remove_var("NVF_PLAY_TEST_LOBBY");
        }
        app.init_resource::<LobbyScreen>()
            .init_resource::<LobbyState>()
            .insert_resource(LobbyAid(aid))
            .add_message::<LobbyRequest>()
            .add_message::<JoinRun>()
            .add_systems(Update, (input, draw).chain().in_set(PlaySet::Ui));
    }
}

/// The buttons and rows that can be chosen, in order.
fn acts(screen: &LobbyScreen, state: &LobbyState) -> Vec<Act> {
    match (screen.mode, screen.emotes) {
        (Some(Mode::Host), Some(None)) => return (0..crate::emotes::SLOTS).map(Act::Slot).chain([Act::Back]).collect(),
        (Some(Mode::Host), Some(Some(_))) => return screen.installed.iter().map(|&e| Act::Equip(e)).chain([Act::Empty, Act::Back]).collect(),
        _ => {}
    }
    match screen.mode {
        None => Vec::new(),
        Some(Mode::Host) if state.guest => vec![Act::Leave, Act::Emotes, Act::Back],
        Some(Mode::Host) => vec![Act::Emotes, Act::Back],
        Some(Mode::Join) => match &state.joining {
            Joining::Finding | Joining::Found => vec![Act::Back],
            Joining::Idle | Joining::Failed(_) => vec![Act::Join, Act::Back],
        },
    }
}

/// The address-typing step of the join screen.
fn typing(screen: &LobbyScreen, state: &LobbyState) -> bool {
    screen.mode == Some(Mode::Join) && matches!(state.joining, Joining::Idle | Joining::Failed(_))
}

#[allow(clippy::too_many_arguments)]
fn input(
    mut commands: Commands,
    real: Res<Time<Real>>,
    frames: Option<Res<bevy::diagnostic::FrameCount>>,
    mut aid: ResMut<LobbyAid>,
    mut screen: ResMut<LobbyScreen>,
    state: Res<LobbyState>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<KeyboardInput>,
    buttons: Query<(&PointerState, &Act), Changed<PointerState>>,
    mut asks: MessageWriter<LobbyRequest>,
    (mut loadout, book): (ResMut<crate::emotes::EmoteSlots>, Res<crate::emotes::EmoteBook>),
) {
    screen.frame = frames.map_or(screen.frame.wrapping_add(1), |f| f.0);
    if screen.loadout != loadout.slots {
        screen.loadout = loadout.slots;
    }
    let installed: Vec<usize> = (0..crate::emotes::CATALOG.len()).filter(|&i| book.available(i)).collect();
    if screen.installed != installed {
        screen.installed = installed;
    }
    let typed: Vec<KeyboardInput> = typed.read().cloned().collect();
    let now = real.elapsed_secs();
    let mut aids = Vec::new();
    while aid.0.first().is_some_and(|(t, _)| *t <= now) {
        let (_, a) = aid.0.remove(0);
        info!("test aid NVF_PLAY_TEST_LOBBY: {a}");
        aids.push(a);
    }
    for a in aids {
        if let Some(file) = a.strip_prefix("shot=") {
            // A bare name goes where the other shots go (`NVF_PLAY_TEST_SHOT_DIR`).
            let mut path = std::path::PathBuf::from(file);
            if path.is_relative() {
                if let Some(dir) = std::env::var_os("NVF_PLAY_TEST_SHOT_DIR").filter(|d| !d.is_empty()) {
                    path = std::path::PathBuf::from(dir).join(path);
                }
            }
            commands.spawn(bevy::render::view::screenshot::Screenshot::primary_window()).observe(bevy::render::view::screenshot::save_to_disk(path));
        } else if let Some(code) = a.strip_prefix("code=") {
            if screen.mode.is_none() {
                screen.open(Mode::Join);
            }
            screen.typed = code.to_string();
        } else if let Some(n) = a.strip_prefix("slot=").and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=crate::emotes::SLOTS).contains(n)) {
            if screen.mode.is_none() {
                screen.open(Mode::Host);
            }
            screen.emotes = Some(None);
            take(&mut screen, &state, Act::Slot(n - 1), &mut asks, &mut loadout);
        } else if let Some(k) = a.strip_prefix("equip=") {
            match crate::emotes::by_key(k) {
                Some(e) if screen.emotes.is_some_and(|s| s.is_some()) => take(&mut screen, &state, Act::Equip(e), &mut asks, &mut loadout),
                Some(_) => warn!("NVF_PLAY_TEST_LOBBY: equip={k}: no slot chosen"),
                None => warn!("NVF_PLAY_TEST_LOBBY: no emote {k:?}"),
            }
        } else {
            let act = match a.as_str() {
                "join" => Some(Act::Join),
                // The pause menu's Online entry: the screen as it stands.
                "open" => {
                    if screen.mode.is_none() {
                        screen.open(Mode::Host);
                    }
                    None
                }
                "leave" => Some(Act::Leave),
                "back" => Some(Act::Back),
                "emotes" => {
                    if screen.mode.is_none() {
                        screen.open(Mode::Host);
                    }
                    Some(Act::Emotes)
                }
                "empty" => Some(Act::Empty),
                other => {
                    warn!("NVF_PLAY_TEST_LOBBY: no action {other:?}");
                    None
                }
            };
            if let Some(act) = act {
                take(&mut screen, &state, act, &mut asks, &mut loadout);
            }
        }
    }
    if screen.mode.is_none() {
        return;
    }
    // The server answered: the join screen goes (the game starts again joined to it,
    // [`JoinRun`]).
    if screen.mode == Some(Mode::Join) && state.joining == Joining::Found {
        info!("lobby: on the server");
        screen.close();
        return;
    }
    // The frame it opened in, the keys were the menu's.
    if screen.frame <= screen.opened + 1 {
        return;
    }
    let list = acts(&screen, &state);
    if list.is_empty() {
        return;
    }
    screen.selected = screen.selected.min(list.len() - 1);
    let mut chosen = None;
    for (p, act) in &buttons {
        if let Some(i) = list.iter().position(|a| a == act) {
            match p {
                PointerState::Hovered => screen.selected = i,
                PointerState::Pressed => chosen = Some(*act),
                PointerState::None => {}
            }
        }
    }
    if typing(&screen, &state) {
        for k in typed.iter().filter(|k| k.state.is_pressed()) {
            match &k.logical_key {
                Key::Backspace => {
                    screen.typed.pop();
                }
                Key::Enter => chosen = Some(Act::Join),
                _ => {
                    if let Some(t) = k.text.as_deref() {
                        for c in t.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | ':')) {
                            if screen.typed.len() < MAX_TYPED {
                                screen.typed.push(c);
                            }
                        }
                    }
                }
            }
        }
    } else if keys.any_just_pressed([KeyCode::Enter, KeyCode::NumpadEnter, KeyCode::Space]) {
        chosen = list.get(screen.selected).copied();
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        screen.selected = (screen.selected + list.len() - 1) % list.len();
    }
    if keys.just_pressed(KeyCode::ArrowDown) {
        screen.selected = (screen.selected + 1) % list.len();
    }
    if keys.just_pressed(KeyCode::Escape) {
        chosen = Some(Act::Back);
    }
    if let Some(act) = chosen {
        take(&mut screen, &state, act, &mut asks, &mut loadout);
    }
}

fn take(screen: &mut LobbyScreen, state: &LobbyState, act: Act, asks: &mut MessageWriter<LobbyRequest>, loadout: &mut crate::emotes::EmoteSlots) {
    info!("lobby: {act:?}");
    match act {
        Act::Emotes => {
            screen.emotes = Some(None);
            screen.selected = 0;
        }
        Act::Slot(n) => {
            screen.emotes = Some(Some(n));
            // The emote in it chosen, else the first.
            screen.selected = loadout.slots[n].and_then(|e| screen.installed.iter().position(|&i| i == e)).unwrap_or(0);
        }
        Act::Equip(e) => {
            if let Some(Some(n)) = screen.emotes {
                loadout.equip(n, e);
                info!("emotes: slot {} is now {} ({})", n + 1, crate::emotes::CATALOG[e].key, loadout.line());
                loadout.save();
                screen.emotes = Some(None);
                screen.selected = n;
            }
        }
        Act::Empty => {
            if let Some(Some(n)) = screen.emotes {
                loadout.empty(n);
                info!("emotes: slot {} emptied ({})", n + 1, loadout.line());
                loadout.save();
                screen.emotes = Some(None);
                screen.selected = n;
            }
        }
        Act::Back if screen.emotes.is_some() => {
            let back_to = screen.emotes.flatten();
            screen.emotes = if back_to.is_some() { Some(None) } else { None };
            screen.selected = back_to.unwrap_or(0);
        }
        Act::Leave => {
            asks.write(LobbyRequest::Leave);
        }
        Act::Join => {
            let at = screen.typed.trim().to_string();
            if !at.is_empty() {
                asks.write(LobbyRequest::Find(at));
            }
        }
        Act::Back => match (screen.mode, &state.joining) {
            // Back from the search: to the address again.
            (Some(Mode::Join), Joining::Finding | Joining::Found) => {
                asks.write(LobbyRequest::Cancel);
                screen.selected = 0;
            }
            (Some(Mode::Join), _) => {
                asks.write(LobbyRequest::Cancel);
                screen.close();
            }
            _ => screen.close(),
        },
    }
}

/// What the screen shows, kept to see when it changes.
#[derive(Debug, Clone, PartialEq)]
enum Piece {
    Title(String),
    Line(String, Shade),
    Field(String),
    Button(Act, String),
    Row(Act, String, Shade),
}

fn pieces(screen: &LobbyScreen, state: &LobbyState) -> Vec<Piece> {
    use Piece::*;
    let mut v = Vec::new();
    if let (Some(Mode::Host), Some(slot)) = (screen.mode, screen.emotes) {
        emote_pieces(&mut v, screen, slot);
        v.push(Button(Act::Back, "Back".into()));
        return v;
    }
    match screen.mode {
        None => {}
        Some(Mode::Host) if state.guest => {
            v.push(Title("Online".into()));
            players(&mut v, state);
            v.push(Button(Act::Leave, "Leave Server".into()));
            v.push(Button(Act::Emotes, "Emotes".into()));
        }
        Some(Mode::Host) => {
            v.push(Title("Online".into()));
            v.push(Line("Not on a server: join one from the main menu's Join Server.".into(), Shade::Bright));
            v.push(Button(Act::Emotes, "Emotes".into()));
        }
        Some(Mode::Join) => {
            v.push(Title("Join Server".into()));
            match &state.joining {
                Joining::Idle | Joining::Failed(_) => {
                    v.push(Line("Type the server's address (an IP or a name; add :port if not 47960):".into(), Shade::Bright));
                    v.push(Field(screen.typed.clone()));
                    if let Joining::Failed(why) = &state.joining {
                        v.push(Line(why.clone(), Shade::Bright));
                    }
                    v.push(Button(Act::Join, "Join".into()));
                }
                Joining::Finding | Joining::Found => v.push(Line("Connecting to the server...".into(), Shade::Bright)),
            }
        }
    }
    if screen.mode.is_some() {
        v.push(Button(Act::Back, "Back".into()));
    }
    v
}

/// The Emotes menu: the slots, or (`slot` chosen) the emotes for it by category, a window
/// of [`EMOTE_ROWS`] round the one chosen.
fn emote_pieces(v: &mut Vec<Piece>, screen: &LobbyScreen, slot: Option<usize>) {
    use crate::emotes::{Category, CATALOG};
    let name = |e: Option<usize>| e.map_or("Empty".to_string(), |e| CATALOG[e].name.to_string());
    v.push(Piece::Title("Emotes".into()));
    let Some(n) = slot else {
        v.push(Piece::Line("The emote wheel's slots (Emote held opens it). Choose a slot, then the emote to put in it.".into(), Shade::Bright));
        for (i, e) in screen.loadout.iter().enumerate() {
            v.push(Piece::Row(Act::Slot(i), format!("{}   {}", i + 1, name(*e)), Shade::Bright));
        }
        return;
    };
    v.push(Piece::Line(format!("Slot {}: {}. Choose its emote:", n + 1, name(screen.loadout[n])), Shade::Bright));
    // Every emote installed, under its category's heading.
    let mut rows: Vec<Piece> = Vec::new();
    for c in Category::ALL {
        let mut first = true;
        for &e in screen.installed.iter().filter(|&&e| CATALOG[e].category == c) {
            if std::mem::take(&mut first) {
                rows.push(Piece::Line(c.label().to_string(), Shade::Dim));
            }
            let held = screen.loadout.iter().position(|s| *s == Some(e)).map_or(String::new(), |k| format!("   (slot {})", k + 1));
            rows.push(Piece::Row(Act::Equip(e), format!("  {}{held}", CATALOG[e].name), Shade::Bright));
        }
    }
    rows.push(Piece::Row(Act::Empty, "  Empty this slot".into(), Shade::Bright));
    let list = acts(screen, &LobbyState::default());
    let chosen = list.get(screen.selected).copied();
    let at = rows.iter().position(|r| matches!(r, Piece::Row(a, ..) if Some(*a) == chosen)).unwrap_or(0);
    let first = at.saturating_sub(EMOTE_ROWS / 2).min(rows.len().saturating_sub(EMOTE_ROWS));
    let total = rows.len();
    // Where the list goes on past the window.
    let more = |n: usize, way: &str| Piece::Line(format!("  ({n} more {way}: Up and Down scroll)"), Shade::Dim);
    if first > 0 {
        v.push(more(first, "above"));
    }
    v.extend(rows.into_iter().skip(first).take(EMOTE_ROWS));
    if first + EMOTE_ROWS < total {
        v.push(more(total - first - EMOTE_ROWS, "below"));
    }
}

/// Who is on the server, one a line (this player marked by the network side).
fn players(v: &mut Vec<Piece>, state: &LobbyState) {
    v.push(Piece::Line(format!("Players ({} of {}):", state.players.len(), LOBBY_PLAYERS - 1), Shade::Dim));
    for p in &state.players {
        v.push(Piece::Line(format!("  {p}"), Shade::Bright));
    }
}

/// The panel's backing: dark, fading out at its edges, no border [design: the owner's
/// pick for our own UI, 2026-11-06, mockup 1B; `crate::interface::soft_backing_image`].
const BACKING: f32 = 0.92;
const FEATHER: f32 = 30.0;

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    screen: Res<LobbyScreen>,
    state: Res<LobbyState>,
    look: Option<Res<LobbyLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<LobbyRoot>>,
    mut last: Local<Option<(Vec<Piece>, Option<Act>)>>,
) {
    let now = pieces(&screen, &state);
    let list = acts(&screen, &state);
    let chosen = list.get(screen.selected).copied();
    if last.as_ref().is_some_and(|(p, c)| *p == now && *c == chosen) {
        return;
    }
    *last = Some((now.clone(), chosen));
    for e in &roots {
        commands.entity(e).despawn();
    }
    if now.is_empty() {
        return;
    }
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(LobbyLook(faces));
        // Drawn next frame, with the fonts.
        *last = None;
        return;
    };
    let f = &look.0;
    let inner = WIDTH - 2.0 * PAD;
    // The pieces' heights.
    let height = |p: &Piece| match p {
        Piece::Title(_) => ITEM + 8.0,
        Piece::Line(t, _) => f.small.font.lines(t, Some(inner)).len().max(1) as f32 * STEP + 6.0,
        Piece::Field(_) | Piece::Button(..) => ITEM + 6.0,
        Piece::Row(..) => ITEM,
    };
    let total: f32 = now.iter().map(height).sum::<f32>() + 2.0 * PAD;
    commands.spawn((LobbyRoot, Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, GlobalZIndex(120))).with_children(|root| {
        // The menus under it keep still (and take no pointer).
        root.spawn((Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, BackgroundColor(Color::BLACK.with_alpha(0.55)), Button));
        let panel = Node {
            position_type: PositionType::Absolute,
            left: Val::Percent(50.0),
            margin: UiRect::left(u(-WIDTH / 2.0)),
            top: u(TOP),
            width: u(WIDTH),
            height: u(total),
            ..default()
        };
        let backing = images.add(crate::interface::soft_backing_image(WIDTH, total, FEATHER, BACKING));
        root.spawn(panel).with_children(|p| {
            p.spawn((crate::interface::soft_backing_node(0.0, 0.0, WIDTH, total, FEATHER), ImageNode { image_mode: NodeImageMode::Stretch, ..ImageNode::new(backing) }));
            let mut y = PAD;
            for piece in &now {
                let h = height(piece);
                let at = |w: f32, h: f32| Node { position_type: PositionType::Absolute, left: u(PAD), top: u(y), width: u(w), height: u(h), ..default() };
                match piece {
                    Piece::Title(t) => {
                        p.spawn(at(inner, ITEM)).with_children(|n| text(n, &f.entry, t, 0.0, ITEM * 0.72, color(Shade::Bright)));
                    }
                    Piece::Line(t, shade) => {
                        p.spawn(at(inner, h)).with_children(|n| wrapped(n, &f.small, t, inner, STEP, color(*shade)));
                    }
                    Piece::Field(t) => {
                        let node = Node { border: UiRect::all(u(LINE)), ..at(inner, ITEM) };
                        p.spawn((node, BorderColor::all(amber(200.0)))).with_children(|n| text(n, &f.entry, &format!("{t}_"), 12.0, ITEM * 0.72, color(Shade::Bright)));
                    }
                    Piece::Button(act, t) | Piece::Row(act, t, _) => {
                        let shade = if let Piece::Row(_, _, s) = piece { *s } else { Shade::Bright };
                        let (face, w) = if matches!(piece, Piece::Row(..)) { (&f.small, inner) } else { (&f.entry, 320.0) };
                        let node = at(w, ITEM);
                        let base = if matches!(piece, Piece::Row(..)) { ITEM * 0.66 } else { ITEM * 0.72 };
                        let mut e = if Some(*act) == chosen { p.spawn(highlight(node)) } else { p.spawn(node) };
                        // Rows that cannot join take no pointer.
                        if shade == Shade::Bright {
                            e.insert((Button, *act));
                        }
                        e.with_children(|n| text(n, face, t, 12.0, base, color(shade)));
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

    fn opened(mode: Mode) -> LobbyScreen {
        let mut s = LobbyScreen::default();
        s.open(mode);
        s
    }

    #[test]
    fn a_player_on_a_server_sees_the_players_and_can_leave() {
        let screen = opened(Mode::Host);
        let state = LobbyState { players: vec!["Cass (you)".into(), "Veronica".into()], guest: true, ..default() };
        assert_eq!(acts(&screen, &state), vec![Act::Leave, Act::Emotes, Act::Back]);
        let p = pieces(&screen, &state);
        assert!(p.contains(&Piece::Line("  Cass (you)".into(), Shade::Bright)) && p.contains(&Piece::Line("  Veronica".into(), Shade::Bright)));
        assert!(p.contains(&Piece::Button(Act::Leave, "Leave Server".into())));
        // Not on a server: the emotes alone.
        assert_eq!(acts(&screen, &LobbyState::default()), vec![Act::Emotes, Act::Back]);
    }

    #[test]
    fn the_join_screen_takes_an_address_and_waits_for_the_server() {
        let mut screen = opened(Mode::Join);
        screen.typed = "192.168.1.20:47961".into();
        let idle = LobbyState::default();
        assert_eq!(acts(&screen, &idle), vec![Act::Join, Act::Back]);
        assert!(typing(&screen, &idle));
        assert!(pieces(&screen, &idle).contains(&Piece::Field("192.168.1.20:47961".into())));
        let finding = LobbyState { joining: Joining::Finding, ..default() };
        assert_eq!(acts(&screen, &finding), vec![Act::Back]);
        assert!(pieces(&screen, &finding).contains(&Piece::Line("Connecting to the server...".into(), Shade::Bright)));
    }

    #[test]
    fn the_emotes_menu_chooses_a_slot_then_its_emote() {
        use crate::emotes::{by_key, EmoteSlots, CATALOG};
        let mut screen = opened(Mode::Host);
        let mut loadout = EmoteSlots::default();
        screen.loadout = loadout.slots;
        screen.installed = (0..CATALOG.len()).collect();
        let state = LobbyState::default();
        screen.emotes = Some(None);
        assert_eq!(acts(&screen, &state).len(), 9);
        let p = pieces(&screen, &state);
        assert!(p.contains(&Piece::Row(Act::Slot(2), "3   Sit".into(), Shade::Bright)));
        let sit = by_key("sit").unwrap();
        screen.emotes = Some(Some(0));
        screen.selected = acts(&screen, &state).iter().position(|a| *a == Act::Equip(sit)).unwrap();
        let p = pieces(&screen, &state);
        assert!(p.contains(&Piece::Line("Sit and Lay".into(), Shade::Dim)), "{p:?}");
        assert!(p.contains(&Piece::Row(Act::Equip(sit), "  Sit   (slot 3)".into(), Shade::Bright)));
        assert!(p.len() <= 5 + EMOTE_ROWS);
        assert!(p.iter().any(|x| matches!(x, Piece::Line(t, Shade::Dim) if t.contains("more below"))), "{p:?}");
        // Slot 1 takes Sit: Sit's slot gets Wave.
        loadout.equip(0, sit);
        assert_eq!(loadout.slots[0], Some(sit));
        assert_eq!(loadout.slots[2], by_key("wave"));
    }
}
