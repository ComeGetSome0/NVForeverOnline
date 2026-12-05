//! An online server's game master window (the fork; the owner, 2026-12-05: "in the game,
//! for the GM, a window with a search over items, and spawn them"). The network side is
//! nvforever's `online::gm`: the server says whether this player is a game master and
//! gives the items it asks for, after checking that it is one.
//!
//! - **Opening**: F7, an online server's game master, playing; F7 or Escape closes it.
//!   While it is open no game control reads a key (`crate::bindings::KeyboardCapture`, set
//!   by `crate::pause`).
//! - **Search**: what is typed is looked for in every item of the load order (weapons,
//!   armor, ammo, aid, books, keys, misc, notes, carried lights, mods, chips, caravan cards
//!   and money): each word typed in its name, its Editor ID or its FormID (hex). Names that
//!   start with what is typed come first, then names that hold it, then the rest, each by
//!   name. Up to [`SHOWN`] are listed.
//! - **Spawning**: Up and Down choose a line, Left and Right change the count by 1 (with
//!   Shift by 10, from 1 to [`COUNT_MAX`]), Enter asks the server for the chosen item into
//!   this player's inventory; the window stays open for more. The server's answer is a
//!   notice on the screen.
//!
//! The words are NVForever's own. Log: `gm: ...`.
//!
//! Test aid `NVF_PLAY_TEST_GM="<seconds>:<search>:<count>;..."` (real seconds): asks for
//! the first item the search finds, that many, at its time, as if chosen in the window.

use crate::interface::{bc_supported, u};
use crate::start_menu::{text, Faces};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use fnv_sim::forms::FormStore;
use nvf_assets::GameData;

/// The most lines listed.
pub const SHOWN: usize = 14;
/// The most of one item asked for at once (the server's limit too, `online::gm`).
pub const COUNT_MAX: i32 = 1000;
/// The longest search typed, characters.
const TYPED_MAX: usize = 60;
const WIDTH: f32 = 820.0;
const LINE_H: f32 = 24.0;
const PAD: f32 = 10.0;

/// The window (module notes).
#[derive(Resource, Default)]
pub struct GmWindow {
    /// This game is an online server's player (set by nvforever each frame).
    pub on: bool,
    /// The server says this player is a game master (set by nvforever).
    pub admin: bool,
    open: bool,
    typed: String,
    chosen: usize,
    count: i32,
    /// The lines found for `typed`.
    found: Vec<Found>,
    /// What `found` was made for (None: not yet).
    found_for: Option<String>,
    /// The items asked for, for nvforever to send: (form, count).
    pub asked: Vec<(u32, i32)>,
}

impl GmWindow {
    pub fn is_open(&self) -> bool {
        self.open
    }
}

/// An item found: its form, name, Editor ID and kind.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    form: u32,
    name: String,
    edid: String,
    kind: String,
}

/// Every item of `forms`, by name (those without a name by Editor ID).
fn all_items(forms: &FormStore) -> Vec<Found> {
    let mut out: Vec<Found> = forms
        .bases
        .values()
        .filter_map(|b| {
            let item = forms.item(b.id)?;
            Some(Found { form: b.id.0, name: b.name.clone().unwrap_or_default(), edid: b.edid.clone().unwrap_or_default(), kind: format!("{:?}", item.kind) })
        })
        .collect();
    out.sort_by_cached_key(|f| (f.name.is_empty(), f.name.to_lowercase(), f.edid.to_lowercase()));
    out
}

/// The items of `all` that `typed` finds (module notes), at most `max`.
fn search(all: &[Found], typed: &str, max: usize) -> Vec<Found> {
    let words: Vec<String> = typed.split_whitespace().map(str::to_lowercase).collect();
    let whole = typed.trim().to_lowercase();
    let mut hits: Vec<(u8, &Found)> = all
        .iter()
        .filter_map(|f| {
            let (name, edid, hex) = (f.name.to_lowercase(), f.edid.to_lowercase(), format!("{:08x}", f.form));
            if !words.iter().all(|w| name.contains(w.as_str()) || edid.contains(w.as_str()) || hex.contains(w.trim_start_matches("0x"))) {
                return None;
            }
            let rank = if whole.is_empty() || name.starts_with(&whole) {
                0
            } else if name.contains(&whole) {
                1
            } else {
                2
            };
            Some((rank, f))
        })
        .collect();
    // `all` is by name already: a stable sort keeps that within a rank.
    hits.sort_by_key(|(r, _)| *r);
    hits.into_iter().take(max).map(|(_, f)| f.clone()).collect()
}

#[derive(Resource)]
struct GmLook(Faces);

#[derive(Component)]
struct GmRoot;

/// The test aid's asks (module notes), soonest first.
#[derive(Resource, Default)]
struct GmAid(Vec<(f32, String, i32)>);

pub struct GmWindowPlugin;

impl Plugin for GmWindowPlugin {
    fn build(&self, app: &mut App) {
        let mut aid: Vec<(f32, String, i32)> = crate::online_aid("NVF_PLAY_TEST_GM")
            .unwrap_or_default()
            .split(';')
            .filter_map(|s| {
                let mut p = s.splitn(3, ':');
                let t: f32 = p.next()?.trim().parse().ok()?;
                let search = p.next()?.trim().to_string();
                let count = p.next().and_then(|c| c.trim().parse().ok()).unwrap_or(1);
                Some((t, search, count))
            })
            .collect();
        aid.sort_by(|a, b| a.0.total_cmp(&b.0));
        app.init_resource::<GmWindow>().insert_resource(GmAid(aid)).add_systems(Update, (input, draw).chain().in_set(PlaySet::Ui));
    }
}

/// Every item, made once the forms are there.
#[derive(Default)]
struct Items(Option<Vec<Found>>);

#[allow(clippy::too_many_arguments)]
fn input(
    mut gm: ResMut<GmWindow>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<KeyboardInput>,
    state: Res<State<crate::PlayState>>,
    real: Res<Time<Real>>,
    mut aid: ResMut<GmAid>,
    sim: Option<Res<crate::sim::SimState>>,
    capture: Option<Res<crate::bindings::KeyboardCapture>>,
    mut items: Local<Items>,
) {
    let events: Vec<KeyboardInput> = typed.read().cloned().collect();
    if !gm.on || !gm.admin {
        gm.open = false;
        return;
    }
    if items.0.is_none() {
        let Some(sim) = sim else { return };
        let all = all_items(sim.forms);
        info!("gm: {} items to search", all.len());
        items.0 = Some(all);
    }
    let all = items.0.as_deref().unwrap_or_default();
    let now = real.elapsed_secs();
    while aid.0.first().is_some_and(|(t, ..)| *t <= now) {
        let (_, search_for, count) = aid.0.remove(0);
        match search(all, &search_for, 1).first() {
            Some(f) => {
                info!("test aid NVF_PLAY_TEST_GM: {search_for:?} finds {} ({:08X}): {count} asked", f.name, f.form);
                gm.asked.push((f.form, count.clamp(1, COUNT_MAX)));
            }
            None => info!("test aid NVF_PLAY_TEST_GM: {search_for:?} finds nothing"),
        }
    }
    if !gm.open {
        if *state.get() == crate::PlayState::Playing && keys.just_pressed(KeyCode::F7) && !capture.is_some_and(|c| c.0) {
            gm.open = true;
            gm.count = gm.count.max(1);
            gm.found_for = None;
        }
        return;
    }
    let step = if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) { 10 } else { 1 };
    for k in events.iter().filter(|k| k.state.is_pressed()) {
        match &k.logical_key {
            Key::Escape | Key::F7 => {
                gm.open = false;
                return;
            }
            Key::Enter => {
                if let Some(f) = gm.found.get(gm.chosen).cloned() {
                    let count = gm.count.clamp(1, COUNT_MAX);
                    info!("gm: asks for {count} x {} ({:08X})", f.name, f.form);
                    gm.asked.push((f.form, count));
                }
            }
            Key::ArrowUp => gm.chosen = gm.chosen.saturating_sub(1),
            Key::ArrowDown => gm.chosen = (gm.chosen + 1).min(gm.found.len().saturating_sub(1)),
            Key::ArrowLeft => gm.count = (gm.count - step).max(1),
            Key::ArrowRight => gm.count = (gm.count + step).min(COUNT_MAX),
            Key::Backspace => {
                gm.typed.pop();
            }
            _ => {
                if let Some(t) = k.text.as_deref() {
                    for c in t.chars().filter(|c| !c.is_control()) {
                        if gm.typed.chars().count() < TYPED_MAX {
                            gm.typed.push(c);
                        }
                    }
                }
            }
        }
    }
    if gm.found_for.as_deref() != Some(gm.typed.as_str()) {
        let typed = gm.typed.clone();
        gm.found = search(all, &typed, SHOWN);
        gm.found_for = Some(typed);
        gm.chosen = 0;
    }
}

/// What is drawn: the search, the lines, the chosen one and the count.
type Drawn = (String, Vec<Found>, usize, i32);

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    gm: Res<GmWindow>,
    look: Option<Res<GmLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<GmRoot>>,
    mut last: Local<Option<Option<Drawn>>>,
) {
    let key = gm.open.then(|| (gm.typed.clone(), gm.found.clone(), gm.chosen, gm.count));
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key.clone());
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some((typed, found, chosen, count)) = key else { return };
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(GmLook(faces));
        *last = None;
        return;
    };
    let f = &look.0;
    let rows = 3 + found.len().max(1);
    let height = rows as f32 * LINE_H + PAD * 2.0;
    let amber = Color::srgb(1.0, 0.75, 0.3);
    let row = |p: &mut ChildSpawnerCommands, y: f32, t: &str, c: Color, lit: bool| {
        p.spawn((
            Node { position_type: PositionType::Absolute, left: u(PAD), top: u(y), width: u(WIDTH - PAD * 2.0), height: u(LINE_H), ..default() },
            BackgroundColor(if lit { Color::srgba(1.0, 0.75, 0.3, 0.25) } else { Color::NONE }),
        ))
        .with_children(|n| text(n, &f.small, t, 4.0, LINE_H * 0.8, c));
    };
    commands
        .spawn((
            GmRoot,
            Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), top: Val::Percent(18.0), margin: UiRect::left(u(-WIDTH / 2.0)), width: u(WIDTH), height: u(height), ..default() },
            GlobalZIndex(75),
            Pickable::IGNORE,
            BackgroundColor(Color::BLACK.with_alpha(0.82)),
            BorderColor::all(amber),
        ))
        .with_children(|p| {
            let mut y = PAD;
            row(p, y, "Game master: spawn items (Up/Down choose, Left/Right count, Shift x10, Enter spawn, F7/Esc close)", amber, false);
            y += LINE_H;
            row(p, y, &format!("Find: {typed}_        Count: {count}"), Color::WHITE, false);
            y += LINE_H * 1.5;
            if found.is_empty() {
                row(p, y, "Nothing found", Color::srgb(0.7, 0.7, 0.7), false);
            }
            for (i, it) in found.iter().enumerate() {
                let name = if it.name.is_empty() { "(no name)" } else { it.name.as_str() };
                row(p, y, &format!("{name}   {} [{}] {:08X}", it.edid, it.kind, it.form), if i == chosen { Color::WHITE } else { Color::srgb(0.85, 0.85, 0.85) }, i == chosen);
                y += LINE_H;
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(form: u32, name: &str, edid: &str) -> Found {
        Found { form, name: name.into(), edid: edid.into(), kind: "Aid".into() }
    }

    /// Every word must be in the name, the Editor ID or the FormID; names starting with the
    /// search come first, then names holding it, then Editor ID and FormID matches.
    #[test]
    fn a_search_finds_by_name_edid_and_formid_best_first() {
        let all = vec![item(0x15169, "Stimpak", "Stimpak"), item(0x2, "Super Stimpak", "SuperStimpak"), item(0x3, "Doctor's Bag", "DoctorsBagStim"), item(0x4, "Water", "WaterPurified")];
        let names = |v: Vec<Found>| v.into_iter().map(|f| f.name).collect::<Vec<_>>();
        assert_eq!(names(search(&all, "stim", 10)), ["Stimpak", "Super Stimpak", "Doctor's Bag"]);
        assert_eq!(names(search(&all, "super STIM", 10)), ["Super Stimpak"]);
        assert_eq!(names(search(&all, "00015169", 10)), ["Stimpak"]);
        assert_eq!(names(search(&all, "0x15169", 10)), ["Stimpak"]);
        assert_eq!(search(&all, "", 2).len(), 2);
        assert!(search(&all, "nuka", 10).is_empty());
    }
}
