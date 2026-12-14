//! Building in one's own house on an online server, the player's side (docs/design/
//! online-server.md §26.131 and §26.136; the owner, 2026-12-12: furniture and containers
//! built in one's own property; 2026-12-14: an outline while building and a handsome
//! interface, in the manner of a workshop): a placing mode with a preview.
//!
//! The server owns what is built and what there is to build (nvforever
//! `online::server::building`); it tells this game the catalogue ([`Build::told`]) and
//! the houses' cells this player builds in ([`Build::mine`]), and nvforever's
//! `online::houses` sends what this player asks ([`Build::place`], [`Build::remove`]).
//! Here:
//!
//! - **The mode** opens and closes with [`KEY`] while playing on a server that has things
//!   to build. Open, the thing chosen is drawn where the crosshair's line first meets the
//!   world within [`REACH`] (the floor, a table's top: a free place), facing the player,
//!   its heading on the server's turn step: a preview only this player sees, with no
//!   collision ([`preview`]).
//! - **The outline** ([`outline`]): the box round the preview's model and its footprint
//!   on the floor, drawn over everything, green where the thing may stand and red where
//!   it may not ([`Refusal`]: not one's own house, at a door, in another thing or a
//!   player). In another thing Enter asks for nothing (the server cannot see that);
//!   for the others the server judges again and answers.
//! - **The bar** at the bottom ([`draw`]): the category as a path ("Build > Furniture >
//!   Beds"), a row of cards, the chosen one larger and framed, its
//!   neighbours either side, and the keys under it. The thing's name and price stand over
//!   it in the world, with why it may not stand there ([`label`]).
//! - **Keys** [design]: Left and Right choose a thing, Page Up and Page Down a category,
//!   Up and Down turn a step, Enter builds, Delete takes away the built thing the
//!   crosshair is on, [`SELECT_KEY`] goes to the selecting mode and back, [`KEY`] closes.
//! - **The selecting mode** (§26.140; the owner, 2026-12-14: a mode of its own to pick
//!   what stands, to take it away more easily, and the house's own things taken away
//!   too): no preview; the thing the crosshair is on is outlined ([`Picked`]): yellow a
//!   thing built here (Delete takes it away, a part of its price back) or one of the
//!   house's own the owner may take out of sight ([`hideable`]: Delete hides it, the
//!   server keeps it hidden until the house has no owner), red one that stays (a wall, a
//!   door, a quest's). The bar shows its name and what Delete does.
//!
//! The words are this game's own, in English (the HUD's font has no Cyrillic letters
//! yet); the bar takes the HUD's colour, the outline its own green and red. Nothing of
//! another game's look is copied: the workshop's manner (a bar of cards, a path of
//! categories, an outline) is the owner's reference only.
//!
//! Log lines: `build mode: …`.

use crate::dropped::Placed;
use crate::interface::{amber, at, face, plain_font, scaled_face, Face};
use crate::phys::PhysState;
use crate::player::Player;
use crate::sim::SimState;
use crate::{space, Location, PlaySet, PlayWorld, PlayerCamera, RenderCell};
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::math::Affine3A;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use fnv_collide::{Iso, Shape};
use fnv_phys::{layers, Filter, Owner};
use fnv_sim::FormId;
use fnv_world::transform::ref_rotation;
use nvf_assets::model::ModelCtx;
use nvf_assets::GameData;

/// The key that opens and closes the mode [design].
pub const KEY: KeyCode = KeyCode::F8;
/// How far along the crosshair's line a thing is placed (units) [design: across a room;
/// the server's own limit is from the player's feet, `building::PLACE_REACH`].
pub const REACH: f32 = 450.0;
/// How far from the middle of a built thing with no collision (a rug) the crosshair's
/// line may end and still be on it, for Delete (units) [design].
const FLAT_REACH: f32 = 60.0;
/// How near a door out nothing is built (units; the server's `building::DOOR_CLEAR`).
pub const DOOR_CLEAR: f32 = 100.0;
/// How much of its box a thing may share with what stands there (each side, units), and
/// how far over the surface it stands on its box is tried: a chair's legs on a rug, a
/// box against a wall, are not "in" them [design].
const TOUCH: f32 = 3.0;
/// The outline's colours [design]: the place is good, the place is refused; a thing
/// picked that Delete takes away.
const GOOD: Color = Color::srgb(0.25, 1.0, 0.35);
const BAD: Color = Color::srgb(1.0, 0.25, 0.2);
const PICK: Color = Color::srgb(1.0, 0.85, 0.2);
/// The key that goes to the selecting mode and back, while the mode is open [design].
pub const SELECT_KEY: KeyCode = KeyCode::Tab;
/// The kinds of a house's own things its owner may hide ([`hideable`]) [design: what is
/// furniture or clutter; an activator may run a quest's script].
pub const HIDE_KINDS: [&[u8; 4]; 5] = [b"STAT", b"FURN", b"CONT", b"MSTT", b"LIGH"];
/// The folders (under meshes) of a static's model that make it clutter or furniture, not
/// the house itself (a wall, a floor, a beam) [design: the plugins' own folders].
pub const HIDE_DIRS: [&str; 2] = ["clutter\\", "furniture\\"];

/// Whether one of a house's own things (the plugins placed it) may be hidden by the
/// house's owner (module notes; the server asks the same, `building`): of [`HIDE_KINDS`],
/// a static only with its model under [`HIDE_DIRS`], a light only with a model; never
/// one whose base runs a script, nor a `fixed` one (a door that leads out, one another
/// reference switches on and off, one of a cell's persistent references: quests and
/// scripts name those). `model`: its base's MODL as the plugin writes it.
pub fn hideable(sig: [u8; 4], model: Option<&str>, scripted: bool, fixed: bool) -> bool {
    if fixed || scripted || !HIDE_KINDS.contains(&&sig) {
        return false;
    }
    let dir = model.map(|m| {
        let m = m.trim().to_ascii_lowercase().replace('/', "\\");
        m.strip_prefix("meshes\\").map_or(m.clone(), str::to_string)
    });
    match &sig {
        b"STAT" => dir.is_some_and(|d| HIDE_DIRS.iter().any(|p| d.starts_with(p))),
        b"LIGH" => dir.is_some_and(|d| !d.is_empty()),
        _ => true,
    }
}

/// A thing's name for the player: its own, else words out of its model's file name (most
/// clutter has no name; `Clutter\\Office\\OfficeDesk01.nif` reads "Office Desk") [design].
pub fn thing_name(forms: &fnv_sim::FormStore, base: FormId, model: Option<&str>) -> String {
    let named = forms.get(base).and_then(|b| b.name.clone()).filter(|n| !n.trim().is_empty());
    named.or_else(|| model.map(model_words).filter(|w| !w.is_empty())).unwrap_or_else(|| crate::menu::model::display_name(forms, base))
}

/// A model's file name as words: no folders, no digits, parted where a capital starts.
fn model_words(model: &str) -> String {
    let file = model.rsplit(['\\', '/']).next().unwrap_or(model);
    let stem: Vec<char> = file.rsplit_once('.').map_or(file, |f| f.0).chars().collect();
    let mut out = String::new();
    for (i, &c) in stem.iter().enumerate() {
        if !c.is_alphabetic() {
            out.push(' ');
            continue;
        }
        let after_lower = i > 0 && stem[i - 1].is_lowercase();
        let starts_word = i > 0 && stem[i - 1].is_uppercase() && stem.get(i + 1).is_some_and(|n| n.is_lowercase());
        if c.is_uppercase() && (after_lower || starts_word) {
            out.push(' ');
        }
        if out.is_empty() { out.extend(c.to_uppercase()) } else { out.push(c) }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What Delete does to a thing picked in the selecting mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Built here: taken away, a part of its price back.
    Built,
    /// One of the house's own: hidden.
    Own,
    /// It stays (a wall, a door, a quest's), or not in one's own house.
    Stays,
}

impl Pick {
    fn words(self) -> &'static str {
        match self {
            Pick::Built => "Built here: part of its price back",
            Pick::Own => "The house's own: can be hidden",
            Pick::Stays => "Stays where it is",
        }
    }
}

/// The thing the crosshair is on in the selecting mode.
#[derive(Debug, Clone, PartialEq)]
pub struct Picked {
    pub r: u32,
    pub name: String,
    pub pick: Pick,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    /// Its base's box (OBND), model space.
    pub bounds: Option<([f32; 3], [f32; 3])>,
}

/// A thing to build, as the server tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub base: u32,
    pub price: u32,
    pub name: String,
    /// Its levels parted by " > " ("Furniture > Beds").
    pub category: String,
}

/// Why the thing may not stand where the preview is (module notes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Not a house this player builds in.
    NotHome,
    /// Within [`DOOR_CLEAR`] of a door out.
    Door,
    /// In another thing, a wall, a player.
    Blocked,
}

impl Refusal {
    fn words(self) -> &'static str {
        match self {
            Refusal::NotHome => "Only inside your own house",
            Refusal::Door => "Too near the door",
            Refusal::Blocked => "Something is in the way",
        }
    }
}

/// The building mode (module notes).
#[derive(Resource, Debug, Default)]
pub struct Build {
    /// The catalogue, whole (empty: nothing to build on this server, or not told yet).
    items: Vec<Item>,
    /// The parts of a catalogue still coming in, and how many things it has in all.
    coming: (Vec<Item>, usize),
    /// Its categories, in the catalogue's order.
    categories: Vec<String>,
    /// The houses' cells this player builds in.
    cells: Vec<u32>,
    /// Degrees every heading is brought to.
    step: f32,
    open: bool,
    /// The thing chosen (an index into `items`).
    chosen: usize,
    /// Steps the thing is turned from facing the player.
    turn: i32,
    /// Where the preview stands now: position and heading (radians).
    spot: Option<([f32; 3], f32)>,
    /// Why it may not stand there.
    refused: Option<Refusal>,
    /// The chosen thing's model box (its base, the box's least and greatest corners in
    /// the model's own space), once its model is read.
    bounds: Option<(u32, [f32; 3], [f32; 3])>,
    /// The run-time reference the crosshair is on.
    aimed: Option<u32>,
    /// The selecting mode (module notes), and what it picked.
    select: bool,
    picked: Option<Picked>,
    /// What this player asks to build, for nvforever to send: the thing's number, where,
    /// its heading.
    pub place: Vec<(u16, [f32; 3], f32)>,
    /// The built things this player asks to take away, for nvforever to send.
    pub remove: Vec<u32>,
}

/// The categories of `items`, each once, in their order.
pub fn categories(items: &[Item]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for i in items {
        if !out.contains(&i.category) {
            out.push(i.category.clone());
        }
    }
    out
}

impl Build {
    /// The server's word on the catalogue: the things from `first` on of `total`.
    pub fn told(&mut self, first: usize, total: usize, step: u8, items: Vec<Item>) {
        if first == 0 {
            self.coming = (Vec::new(), total);
        }
        if first != self.coming.0.len() || total != self.coming.1 {
            return;
        }
        self.coming.0.extend(items);
        if self.coming.0.len() >= total {
            self.items = std::mem::take(&mut self.coming.0);
            self.categories = categories(&self.items);
            self.step = f32::from(step.max(1));
            self.chosen = self.chosen.min(self.items.len().saturating_sub(1));
            info!("build mode: {} things to build in {} categories, turn step {} degrees", self.items.len(), self.categories.len(), self.step);
        }
    }

    /// The server's word on the houses' cells this player builds in.
    pub fn mine(&mut self, cells: Vec<u32>) {
        info!("build mode: this player builds in {} houses", cells.len());
        self.cells = cells;
    }

    /// Off the server: nothing to build.
    pub fn clear(&mut self) {
        if !self.items.is_empty() || self.open || !self.place.is_empty() || !self.remove.is_empty() || !self.cells.is_empty() {
            *self = Build::default();
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The thing chosen.
    fn item(&self) -> Option<&Item> {
        self.items.get(self.chosen)
    }

    /// The things of the chosen one's category (indices into `items`), and where the
    /// chosen one is among them.
    fn row(&self) -> (Vec<usize>, usize) {
        let Some(cat) = self.item().map(|i| &i.category) else { return (Vec::new(), 0) };
        let row: Vec<usize> = (0..self.items.len()).filter(|&i| &self.items[i].category == cat).collect();
        let at = row.iter().position(|&i| i == self.chosen).unwrap_or(0);
        (row, at)
    }

    /// The next (`by` 1) or the one before (-1) thing of the chosen one's category, round.
    fn step_item(&mut self, by: i32) {
        let (row, at) = self.row();
        if !row.is_empty() {
            self.chosen = row[(at as i32 + by).rem_euclid(row.len() as i32) as usize];
        }
    }

    /// The first thing of the next (`by` 1) or the one before (-1) category, round.
    fn step_category(&mut self, by: i32) {
        let Some(cat) = self.item().map(|i| i.category.clone()) else { return };
        let n = self.categories.len() as i32;
        let at = self.categories.iter().position(|c| *c == cat).unwrap_or(0) as i32;
        let next = &self.categories[(at + by).rem_euclid(n.max(1)) as usize];
        if let Some(i) = self.items.iter().position(|i| &i.category == next) {
            self.chosen = i;
        }
    }
}

/// `yaw` (radians) brought to the nearest multiple of `step` degrees, in 0..2π (as the
/// server brings it, `building::snap`).
pub fn snap(yaw: f32, step: f32) -> f32 {
    let step = step.max(1.0).to_radians();
    ((yaw / step).round() * step).rem_euclid(std::f32::consts::TAU)
}

/// The heading of a thing facing a player who looks along `heading`, turned `turn` steps.
pub fn heading_of(heading: f32, turn: i32, step: f32) -> f32 {
    snap(heading + std::f32::consts::PI + turn as f32 * step.to_radians(), step)
}

/// Model-space point `l` of a thing placed at `pos` turned `yaw`, in game space.
fn placed_point(pos: [f32; 3], yaw: f32, l: [f32; 3]) -> [f32; 3] {
    let r = ref_rotation([0.0, 0.0, yaw]);
    std::array::from_fn(|k| pos[k] + r[k * 3] * l[0] + r[k * 3 + 1] * l[1] + r[k * 3 + 2] * l[2])
}

/// Where a model whose box starts at height `low` (model space) is placed to stand on
/// `point`.
pub fn standing(point: [f32; 3], low: f32) -> [f32; 3] {
    [point[0], point[1], point[2] - low]
}

/// The eight corners (bit 0 x, bit 1 y, bit 2 z) of the box `lo`..`hi` of a model placed
/// at `pos` turned `yaw`, game space.
pub fn corners(pos: [f32; 3], yaw: f32, lo: [f32; 3], hi: [f32; 3]) -> [[f32; 3]; 8] {
    std::array::from_fn(|i| placed_point(pos, yaw, [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }]))
}

/// The eight corners of the box `lo`..`hi` of a model placed at `pos`, turned `rot`
/// (a reference's three angles), scaled `scale`, game space.
pub fn box_corners(pos: [f32; 3], rot: [f32; 3], scale: f32, lo: [f32; 3], hi: [f32; 3]) -> [[f32; 3]; 8] {
    let r = ref_rotation(rot);
    std::array::from_fn(|i| {
        let l = [if i & 1 == 0 { lo[0] } else { hi[0] }, if i & 2 == 0 { lo[1] } else { hi[1] }, if i & 4 == 0 { lo[2] } else { hi[2] }].map(|v| v * scale);
        std::array::from_fn(|k| pos[k] + r[k * 3] * l[0] + r[k * 3 + 1] * l[1] + r[k * 3 + 2] * l[2])
    })
}

/// The 12 edges of a box by corner index.
const EDGES: [(usize, usize); 12] = [(0, 1), (2, 3), (4, 5), (6, 7), (0, 2), (1, 3), (4, 6), (5, 7), (0, 4), (1, 5), (2, 6), (3, 7)];

/// The box `lo`..`hi` drawn in from each side by [`TOUCH`] and lifted off what it stands
/// on: its half extents and its middle (model space). None for a box too thin to try.
pub fn probe_box(lo: [f32; 3], hi: [f32; 3]) -> Option<([f32; 3], [f32; 3])> {
    let half: [f32; 3] = std::array::from_fn(|k| (hi[k] - lo[k]) / 2.0 - TOUCH);
    let mid: [f32; 3] = std::array::from_fn(|k| (hi[k] + lo[k]) / 2.0 + if k == 2 { TOUCH } else { 0.0 });
    half.iter().all(|h| *h > 0.5).then_some((half, mid))
}

/// The mode's keys (module notes).
fn input(mut build: ResMut<Build>, keys: Res<ButtonInput<KeyCode>>, mut typed: MessageReader<KeyboardInput>, state: Res<State<crate::PlayState>>, capture: Option<Res<crate::bindings::KeyboardCapture>>, menu_key: Option<ResMut<crate::flashlight::MenuKeyHold>>) {
    let events: Vec<KeyboardInput> = typed.read().cloned().collect();
    let b = &mut *build;
    if b.items.is_empty() || *state.get() != crate::PlayState::Playing {
        b.open = false;
        return;
    }
    if capture.is_some_and(|c| c.0) {
        return;
    }
    if keys.just_pressed(KEY) {
        b.open = !b.open;
        b.select = false;
        info!("build mode: {}", if b.open { "open" } else { "closed" });
        return;
    }
    if !b.open {
        return;
    }
    if keys.just_pressed(SELECT_KEY) {
        // Tab is the Pip-Boy's key too: not this press (seen live, §26.142).
        if let Some(mut m) = menu_key {
            m.consume();
        }
        b.select = !b.select;
        info!("build mode: {}", if b.select { "selecting" } else { "placing" });
        return;
    }
    if b.select {
        if events.iter().any(|k| k.state.is_pressed() && k.logical_key == Key::Delete) {
            match &b.picked {
                Some(p) if p.pick != Pick::Stays => {
                    info!("build mode: asks to {} {:08X} ({})", if p.pick == Pick::Built { "take away" } else { "hide" }, p.r, p.name);
                    b.remove.push(p.r);
                }
                Some(p) => info!("build mode: {:08X} ({}) stays: not asked", p.r, p.name),
                None => {}
            }
        }
        return;
    }
    for k in events.iter().filter(|k| k.state.is_pressed()) {
        match &k.logical_key {
            Key::ArrowLeft => b.step_item(-1),
            Key::ArrowRight => b.step_item(1),
            Key::PageUp => b.step_category(-1),
            Key::PageDown => b.step_category(1),
            Key::ArrowUp => b.turn += 1,
            Key::ArrowDown => b.turn -= 1,
            Key::Enter => {
                // The server has no check of what stands there, so a thing in another
                // thing is not asked for at all: the red outline says why.
                if b.refused == Some(Refusal::Blocked) {
                    info!("build mode: not asked for: {}", Refusal::Blocked.words());
                } else if let (Some((pos, yaw)), Some(item)) = (b.spot, b.item()) {
                    info!("build mode: asks for {} at ({:.0}, {:.0}, {:.0}) heading {:.0}{}", item.name, pos[0], pos[1], pos[2], yaw.to_degrees(), b.refused.map_or(String::new(), |r| format!(" (this game expects a refusal: {})", r.words())));
                    b.place.push((b.chosen as u16, pos, yaw));
                }
            }
            Key::Delete => {
                if let Some(r) = b.aimed {
                    info!("build mode: asks to take {r:08X} away");
                    b.remove.push(r);
                }
            }
            _ => {}
        }
    }
}

/// Where the crosshair's line meets the world: the preview's place, the run-time
/// reference there, and whether the thing may stand there (module notes).
#[allow(clippy::too_many_arguments)]
fn aim(mut build: ResMut<Build>, player: Option<Res<Player>>, phys: Option<ResMut<PhysState>>, control: Option<Res<crate::control::PlayerControl>>, sim: Res<SimState>, here: Option<Res<Location>>, d: Option<Res<PlayWorld>>) {
    let b = &mut *build;
    if !b.open || b.select {
        b.spot = None;
        b.aimed = None;
        b.refused = None;
    }
    if !b.open || !b.select {
        b.picked = None;
    }
    if !b.open {
        return;
    }
    if b.select {
        let (Some(player), Some(mut phys)) = (player, phys) else { return };
        b.picked = pick(b, &player, &mut phys, control.as_deref(), &sim, here.as_deref().and_then(|l| l.interior), d.as_deref());
        return;
    }
    let (Some(player), Some(mut phys)) = (player, phys) else { return };
    let crosshair = control.as_deref().and_then(|c| c.crosshair);
    let (eye, dir) = crate::control::Crosshair::ray(crosshair.as_ref(), player.eye(), player.look_dir());
    let mut filter = Filter { no_actors: true, ..Default::default() };
    // Trigger volumes do not block the view (`crate::activate`).
    filter.exclude_layers.insert(layers::TRIGGER);
    let hit = phys.ray(eye, dir, REACH, filter);
    // Its box's bottom on the surface: many models' own origin is their middle (a bed, a
    // couch), which would sink them by half their height.
    let base = b.item().map(|i| i.base);
    let low = b.bounds.filter(|bd| Some(bd.0) == base).map_or(0.0, |(_, lo, _)| lo[2]);
    b.spot = hit.map(|h| (standing(h.point, low), heading_of(player.heading, b.turn, b.step)));
    b.aimed = hit.and_then(|h| match h.owner {
        Owner::Ref { form_id, .. } if FormId(form_id).is_dynamic() => Some(form_id),
        // A rug has no collision: the nearest such thing lying where the line ends.
        _ => {
            let cell = here.as_deref().and_then(|l| l.interior).map(FormId);
            let off = |p: [f32; 3]| (0..3).map(|k| (p[k] - h.point[k]).powi(2)).sum::<f32>();
            sim.world
                .created()
                .filter(|(_, s)| cell.is_some() && s.cell == cell && crate::dropped::present(s) && b.items.iter().any(|i| i.base == s.base.0))
                .filter(|(_, s)| off(s.pos) < FLAT_REACH * FLAT_REACH)
                .filter(|(id, _)| !phys.has_collision(id.0))
                .min_by(|(_, x), (_, y)| off(x.pos).total_cmp(&off(y.pos)))
                .map(|(id, _)| id.0)
        }
    });
    let Some((pos, yaw)) = b.spot else {
        b.refused = None;
        return;
    };
    let cell = here.as_deref().and_then(|l| l.interior);
    b.refused = if cell.is_none_or(|c| !b.cells.contains(&c)) {
        Some(Refusal::NotHome)
    } else if cell.is_some_and(|c| doors_near(&sim, FormId(c), pos)) {
        Some(Refusal::Door)
    } else {
        // In another thing: its box, drawn in a little, against every collider but the
        // ground's and this player's own (another player's capsule counts).
        let probe = b.bounds.filter(|bd| Some(bd.0) == base).and_then(|(_, lo, hi)| probe_box(lo, hi));
        probe.and_then(|(half, mid)| {
            let centre = placed_point(pos, yaw, mid);
            let mut f = phys.player.as_ref().map_or_else(Filter::default, |c| Filter::excluding(c.key()));
            f.no_terrain = true;
            f.exclude_layers.insert(layers::TRIGGER);
            let owners = phys.world.queries().overlap(&Shape::Box { half_extents: half }, &Iso { translation: centre, rotation: ref_rotation([0.0, 0.0, yaw]) }, &f).unwrap_or_default();
            (!owners.is_empty()).then_some(Refusal::Blocked)
        })
    };
}

/// A reference's base, cell, position, rotation and scale.
type Stand = (FormId, Option<FormId>, [f32; 3], [f32; 3], f32);

/// Where a reference stands, if it is there now: its base, cell, position, rotation and
/// scale.
fn standing_ref(sim: &SimState, r: FormId) -> Option<Stand> {
    match sim.world.peek(r) {
        Some(s) => crate::dropped::present(s).then(|| (s.base, s.cell, s.pos, s.rot, s.scale.or_else(|| sim.refs.get(r).and_then(|p| p.scale)).unwrap_or(1.0))),
        None => sim.refs.get(r).filter(|p| !p.initially_disabled()).map(|p| (p.base, p.cell, p.pos, p.rot, p.scale.unwrap_or(1.0))),
    }
}

/// The thing the crosshair is on in the selecting mode, in cell `cell` (module notes):
/// what the line meets first, or, the line ending on the floor, the thing with no
/// collision (a rug) lying nearest where it ends.
fn pick(b: &Build, player: &Player, phys: &mut PhysState, control: Option<&crate::control::PlayerControl>, sim: &SimState, cell: Option<u32>, d: Option<&PlayWorld>) -> Option<Picked> {
    let cell = FormId(cell?);
    let crosshair = control.and_then(|c| c.crosshair);
    let (eye, dir) = crate::control::Crosshair::ray(crosshair.as_ref(), player.eye(), player.look_dir());
    let mut filter = Filter { no_actors: true, ..Default::default() };
    filter.exclude_layers.insert(layers::TRIGGER);
    let hit = phys.ray(eye, dir, REACH, filter)?;
    let built = |base: FormId| b.items.iter().any(|i| i.base == base.0);
    let r = match hit.owner {
        Owner::Ref { form_id, .. } if standing_ref(sim, FormId(form_id)).is_some_and(|s| s.1 == Some(cell)) => FormId(form_id),
        _ => {
            let off = |p: [f32; 3]| (0..3).map(|k| (p[k] - hit.point[k]).powi(2)).sum::<f32>();
            let made = sim.world.created().filter(|(_, s)| s.cell == Some(cell) && crate::dropped::present(s) && built(s.base)).map(|(id, _)| id);
            let own = sim.refs.by_cell.get(&cell).into_iter().flatten().copied();
            made.chain(own)
                .filter(|r| !phys.has_collision(r.0))
                .filter_map(|r| standing_ref(sim, r).filter(|s| s.1 == Some(cell) && sim.world.forms.sig(s.0).is_some_and(|g| HIDE_KINDS.contains(&&g))).map(|s| (r, off(s.2))))
                .filter(|(_, o)| *o < FLAT_REACH * FLAT_REACH)
                .min_by(|x, y| x.1.total_cmp(&y.1))?
                .0
        }
    };
    let (base, _, pos, rot, scale) = standing_ref(sim, r)?;
    let object = d.and_then(|d| fnv_world::placed::base_object(d.0.lo, d.0.schema, base.0));
    let pick = if !b.cells.contains(&cell.0) {
        Pick::Stays
    } else if r.is_dynamic() {
        if built(base) {
            Pick::Built
        } else {
            Pick::Stays
        }
    } else {
        let placed = sim.refs.get(r);
        let fixed = placed.is_none_or(|p| p.teleport.is_some() || p.enable_parent.is_some() || p.in_persistent_group);
        let scripted = sim.world.forms.get(base).is_some_and(|f| f.script.is_some());
        let sig = sim.world.forms.sig(base).unwrap_or(*b"NONE");
        if hideable(sig, object.as_ref().and_then(|o| o.model.as_deref()), scripted, fixed) {
            Pick::Own
        } else {
            Pick::Stays
        }
    };
    let name = b.items.iter().find(|i| r.is_dynamic() && i.base == base.0).map_or_else(|| thing_name(sim.world.forms, base, object.as_ref().and_then(|o| o.model.as_deref())), |i| i.name.clone());
    Some(Picked { r: r.0, name, pick, pos, rot, scale, bounds: object.and_then(|o| o.bounds) })
}

/// Whether a door out of cell `cell` (one that leads somewhere) stands within
/// [`DOOR_CLEAR`] of `pos`.
fn doors_near(sim: &SimState, cell: FormId, pos: [f32; 3]) -> bool {
    sim.refs.by_cell.get(&cell).into_iter().flatten().filter_map(|r| sim.refs.get(*r)).filter(|p| p.teleport.is_some()).any(|p| (0..3).map(|k| (p.pos[k] - pos[k]).powi(2)).sum::<f32>() < DOOR_CLEAR * DOOR_CLEAR)
}

/// The preview's root: the thing it shows.
#[derive(Component)]
struct PreviewRoot(u32);

type Cells<'w, 's> = Query<'w, 's, (Entity, &'static RenderCell, &'static Transform), Without<PreviewRoot>>;

/// The thing chosen drawn at the preview's place: its model's shapes under the house's
/// cell, with no collision and no reference (module notes). Its model's box is kept for
/// the outline and the check.
#[allow(clippy::too_many_arguments)]
fn preview(mut commands: Commands, mut build: ResMut<Build>, d: Option<Res<PlayWorld>>, here: Option<Res<Location>>, cells: Cells, mut roots: Query<(Entity, &PreviewRoot, &mut Transform, &ChildOf)>, mut models: ModelCtx, mut failed: Local<Option<u32>>) {
    let want = build.open.then(|| build.item().map(|i| i.base).zip(build.spot)).flatten();
    let cell = here.as_deref().and_then(|l| l.interior).and_then(|c| cells.iter().find(|(_, rc, _)| **rc == RenderCell::Interior(c)).map(|(e, _, t)| (e, c, t.translation)));
    let (Some((base, (pos, yaw))), Some((cell_e, cell_id, origin)), Some(d)) = (want, cell, d) else {
        for (e, ..) in &roots {
            commands.entity(e).try_despawn();
        }
        return;
    };
    let at = Placed { cell: RenderCell::Interior(cell_id), pos, rot: [0.0, 0.0, yaw] };
    let t = Transform::from_matrix(Mat4::from(Affine3A::from_translation(-origin) * at.affine()));
    let mut drawn = false;
    for (e, root, mut tr, parent) in &mut roots {
        if root.0 == base && parent.parent() == cell_e && !drawn {
            *tr = t;
            drawn = true;
        } else {
            commands.entity(e).try_despawn();
        }
    }
    if drawn || *failed == Some(base) {
        return;
    }
    let Some(model) = crate::dropped::model_path(&d, FormId(base), 0).and_then(|path| models.model_swapped(&path, false, &crate::dropped::model_swaps(&d, FormId(base), 0))) else {
        warn!("build mode: the thing {base:08X} has no model to preview");
        *failed = Some(base);
        return;
    };
    *failed = None;
    let root = commands.spawn((Name::new(format!("Build preview {base:08X}")), PreviewRoot(base), t, Visibility::default(), ChildOf(cell_e))).id();
    for s in &model.shapes {
        commands.spawn((Mesh3d(s.mesh.clone()), MeshMaterial3d(s.material.clone()), Transform::from_matrix(Mat4::from(s.transform)), ChildOf(root)));
    }
    build.bounds = model.bounds.map(|(lo, hi)| (base, lo.to_array(), hi.to_array()));
    info!("build mode: preview of {base:08X} drawn, {} shapes, box {:?}", model.shapes.len(), build.bounds.map(|b| (b.1, b.2)));
}

/// The outline's lines: drawn over everything, a little wide.
#[derive(Default, Reflect, GizmoConfigGroup)]
pub struct BuildGizmos;

fn configure(mut store: ResMut<GizmoConfigStore>) {
    let (config, _) = store.config_mut::<BuildGizmos>();
    // Over what stands in front of it, as the preview's own place is the point.
    config.depth_bias = -1.0;
    config.line.width = 2.5;
}

/// The box round the preview and its footprint on the floor, green or red (module notes).
fn outline(build: Res<Build>, mut gizmos: Gizmos<BuildGizmos>) {
    // The thing picked in the selecting mode: its box, its own turn and scale.
    if let Some(p) = build.picked.as_ref().filter(|_| build.open && build.select) {
        let Some((lo, hi)) = p.bounds else { return };
        let colour = if p.pick == Pick::Stays { BAD } else { PICK };
        let c = box_corners(p.pos, p.rot, p.scale, lo, hi);
        for (a, b) in EDGES {
            gizmos.line(space::to_bevy(c[a]), space::to_bevy(c[b]), colour);
        }
        return;
    }
    let (Some((pos, yaw)), Some((base, lo, hi))) = (build.spot, build.bounds) else { return };
    if !build.open || build.item().map(|i| i.base) != Some(base) {
        return;
    }
    let colour = if build.refused.is_some() { BAD } else { GOOD };
    let c = corners(pos, yaw, lo, hi);
    for (a, b) in EDGES {
        gizmos.line(space::to_bevy(c[a]), space::to_bevy(c[b]), colour.with_alpha(0.55));
    }
    // The footprint, on the surface it stands on, brighter: the four lower corners, and a
    // short line from its middle the way the thing faces.
    let ground = c[0][2] + 0.5;
    let floor: Vec<[f32; 3]> = [0, 1, 3, 2].iter().map(|&i| [c[i][0], c[i][1], ground]).collect();
    for i in 0..4 {
        gizmos.line(space::to_bevy(floor[i]), space::to_bevy(floor[(i + 1) % 4]), colour);
    }
    let mid = [(floor[0][0] + floor[2][0]) / 2.0, (floor[0][1] + floor[2][1]) / 2.0, ground];
    let facing = [mid[0] + 16.0 * yaw.sin(), mid[1] + 16.0 * yaw.cos(), mid[2]];
    gizmos.line(space::to_bevy(mid), space::to_bevy(facing), colour);
}

// ---- the bar [design: ours; interface units, 960 to the view's height] -----------------

/// The bar's top edge and height.
const BAR_TOP: f32 = 790.0;
const BAR_H: f32 = 104.0;
/// Its top edge in a view too narrow for it between the HUD's two corners: over them.
const BAR_TOP_NARROW: f32 = 660.0;
/// What the HUD's lower corners (health, action points) take of the view's width.
const HUD_CORNERS: f32 = 800.0;
/// The bar's width against the view's, its least (a full row of cards) and its most.
const BAR_SHARE: f32 = 0.5;
const BAR_MIN: f32 = 830.0;
const BAR_MAX: f32 = 1000.0;
/// A card's size, the chosen one's, and the room between cards.
const CARD: Vec2 = Vec2::new(138.0, 70.0);
const CHOSEN: Vec2 = Vec2::new(172.0, 88.0);
/// The one card of the selecting mode: the thing picked and what Delete does.
const PICKED: Vec2 = Vec2::new(380.0, 88.0);
const CARD_GAP: f32 = 16.0;
/// Cards either side of the chosen one.
const SIDE: usize = 2;
/// Line width of frames.
const LINE: f32 = 2.0;
const SMALL: f32 = 0.62;
const TINY: f32 = 0.5;

#[derive(Component)]
struct BarRoot;

/// The label over the preview in the world.
#[derive(Component)]
struct LabelRoot;

struct Kit {
    small: Face,
    tiny: Face,
}

/// What the bar shows: the path, each card (its name, its price, whether chosen), the
/// count in the category, the key line.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub path: String,
    pub cards: Vec<(String, String, bool)>,
    pub count: String,
    pub keys: String,
}

impl Bar {
    /// The bar of the mode as it stands (module notes).
    fn of(b: &Build) -> Option<Bar> {
        if b.select {
            let card = match &b.picked {
                Some(p) => (p.name.clone(), p.pick.words().to_string(), true),
                None => ("Aim at a thing".to_string(), String::new(), true),
            };
            let del = match b.picked.as_ref().map(|p| p.pick) {
                Some(Pick::Built) => "Del) Take away   ",
                Some(Pick::Own) => "Del) Hide   ",
                _ => "",
            };
            return Some(Bar { path: "BUILD  >  SELECT".into(), cards: vec![card], count: String::new(), keys: format!("{del}Tab) Build   F8) Exit") });
        }
        let item = b.item()?;
        let (row, at) = b.row();
        let n = row.len();
        // The chosen one in the middle and up to SIDE either side, round when the
        // category has more than the bar shows; all of a short one, in order.
        let shown = n.min(2 * SIDE + 1);
        let start = if n <= shown { 0 } else { (at + n - SIDE) % n };
        let cards = (0..shown).map(|k| row[(start + k) % n]).map(|i| (b.items[i].name.clone(), format!("{} caps", b.items[i].price), i == b.chosen)).collect();
        let keys = format!("Enter) Build   Del) Take away{}   Left/Right) Choose   PgUp/PgDn) Category   Up/Down) Turn   Tab) Select   F8) Exit", if b.aimed.is_some() { "" } else { " (aim at it)" });
        Some(Bar { path: format!("BUILD  >  {}", item.category.to_uppercase().replace(" > ", "  >  ")), cards, count: format!("{} of {}", at + 1, n), keys })
    }
}

/// The kit of faces, made once.
fn kit_of<'k>(kit: &'k mut Option<Kit>, data: Option<&GameData>, images: &mut Assets<Image>, formats: Option<&CompressedImageFormatSupport>) -> &'k Kit {
    kit.get_or_insert_with(|| {
        let large = face(crate::hud::FONT, plain_font(36.0, 15.0), data, images, crate::interface::bc_supported(formats));
        Kit { small: scaled_face(&large, SMALL), tiny: scaled_face(&large, TINY) }
    })
}

/// The bar's width and its top edge in a view `view` units wide: between the HUD's lower
/// corners, or over them when they leave too little room.
pub fn bar_place(view: f32) -> (f32, f32) {
    let w = (view * BAR_SHARE).clamp(BAR_MIN, BAR_MAX).min(view - 40.0);
    (w, if w > view - HUD_CORNERS { BAR_TOP_NARROW } else { BAR_TOP })
}

/// Each card's middle, from the row's own middle: `n` cards, the one at `chosen` wider.
pub fn card_middles(n: usize, chosen: usize) -> Vec<f32> {
    let width = |k: usize| if k == chosen { CHOSEN.x } else { CARD.x };
    let whole: f32 = (0..n).map(width).sum::<f32>() + CARD_GAP * n.saturating_sub(1) as f32;
    let mut x = -whole / 2.0;
    (0..n)
        .map(|k| {
            let mid = x + width(k) / 2.0;
            x += width(k) + CARD_GAP;
            mid
        })
        .collect()
}

/// The bar (module notes): made again when what it shows changes.
#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    build: Res<Build>,
    roots: Query<Entity, With<BarRoot>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (data, formats): (Option<Res<GameData>>, Option<Res<CompressedImageFormatSupport>>),
    mut images: ResMut<Assets<Image>>,
    mut last: Local<Option<(Bar, i32)>>,
    mut kit: Local<Option<Kit>>,
) {
    let view = windows.single().map_or(1280.0, |w| 960.0 * w.width() / w.height().max(1.0));
    let now = build.open.then(|| Bar::of(&build)).flatten().map(|b| (b, view.round() as i32));
    if now == *last {
        return;
    }
    *last = now.clone();
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some((bar, _)) = now else { return };
    let kit = kit_of(&mut kit, data.as_deref(), &mut images, formats.as_deref());
    let bright = amber(255.0);
    let dim = amber(150.0);
    let (w, top) = bar_place(view);
    let left = (view - w) / 2.0;
    let mid = view / 2.0;
    let text = crate::weapon_wheel::draw::text;
    let full = Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() };
    commands.spawn((BarRoot, full, Pickable::IGNORE, GlobalZIndex(70))).with_children(|r| {
        let rect = |r: &mut ChildSpawnerCommands, x: f32, y: f32, w: f32, h: f32, color: Color| {
            r.spawn((at(x, y, w, h), BackgroundColor(color), Pickable::IGNORE));
        };
        let frame = |r: &mut ChildSpawnerCommands, x: f32, y: f32, w: f32, h: f32, c: Color| {
            rect(r, x, y, w, LINE, c);
            rect(r, x, y + h - LINE, w, LINE, c);
            rect(r, x, y, LINE, h, c);
            rect(r, x + w - LINE, y, LINE, h, c);
        };
        // The band: dark, its top and bottom edges lit, short ends.
        rect(r, left, top, w, BAR_H, Color::BLACK.with_alpha(0.75));
        rect(r, left, top, w, LINE, bright);
        rect(r, left, top + BAR_H - LINE, w, LINE, bright);
        for x in [left, left + w - LINE] {
            rect(r, x, top, LINE, 14.0, bright);
            rect(r, x, top + BAR_H - 14.0, LINE, 14.0, bright);
        }
        // The cards, the row in the middle.
        let chosen_at = bar.cards.iter().position(|c| c.2).unwrap_or(0);
        for ((name, price, chosen), off) in bar.cards.iter().zip(card_middles(bar.cards.len(), chosen_at)) {
            let size = if build.select { PICKED } else if *chosen { CHOSEN } else { CARD };
            let cx = mid + off;
            let (x, y) = (cx - size.x / 2.0, top + (BAR_H - size.y) / 2.0);
            if *chosen {
                rect(r, x, y, size.x, size.y, bright.with_alpha(0.16));
                frame(r, x, y, size.x, size.y, bright);
                // A tick under the chosen card.
                rect(r, cx - 7.0, y + size.y + 3.0, 14.0, LINE + 1.0, bright);
            } else {
                rect(r, x, y, size.x, size.y, Color::BLACK.with_alpha(0.25));
                frame(r, x, y, size.x, size.y, dim.with_alpha(0.7));
            }
            let (f, colour) = if *chosen { (&kit.small, bright) } else { (&kit.tiny, dim) };
            text(r, f, &clip(f, name, size.x - 12.0), cx, y + size.y * 0.2, 0, colour);
            text(r, &kit.tiny, &clip(&kit.tiny, price, size.x - 12.0), cx, y + size.y * 0.6, 0, colour.with_alpha(0.85));
        }
        // The path over the band, the count at its right end, the keys under it.
        text(r, &kit.small, &bar.path, mid, top - 34.0, 0, bright);
        text(r, &kit.tiny, &bar.count, left + w - 12.0, top - 26.0, 1, dim);
        text(r, &kit.tiny, &clip(&kit.tiny, &bar.keys, view - 40.0), mid, top + BAR_H + 12.0, 0, bright.with_alpha(0.9));
    });
}

/// `s` cut, with a mark, to fit `width` in `face`.
fn clip(face: &Face, s: &str, width: f32) -> String {
    if crate::quick_loot::ink_width(face, s) <= width {
        return s.to_string();
    }
    let mut out: String = s.to_string();
    while !out.is_empty() && crate::quick_loot::ink_width(face, &format!("{out}..")) > width {
        out.pop();
    }
    format!("{}..", out.trim_end())
}

/// The thing's name and price over the preview in the world, and why it may not stand
/// there (module notes): placed each frame, its words made again when they change.
#[allow(clippy::too_many_arguments)]
fn label(
    mut commands: Commands,
    build: Res<Build>,
    cameras: Query<(&Camera, &GlobalTransform), With<PlayerCamera>>,
    mut roots: Query<(Entity, &mut Node, &mut Visibility), With<LabelRoot>>,
    (data, formats): (Option<Res<GameData>>, Option<Res<CompressedImageFormatSupport>>),
    mut images: ResMut<Assets<Image>>,
    mut last: Local<Option<(String, Option<Refusal>)>>,
    mut kit: Local<Option<Kit>>,
) {
    let words = build.open.then(|| build.item().map(|i| (format!("{}  ({} caps)", i.name.to_uppercase(), i.price), build.refused))).flatten().filter(|_| build.spot.is_some());
    // Over the box's top, or a little over the place.
    let top = build.spot.map(|(pos, yaw)| match build.bounds.filter(|b| build.item().map(|i| i.base) == Some(b.0)) {
        Some((_, lo, hi)) => {
            let c = corners(pos, yaw, lo, hi);
            [(c[0][0] + c[7][0]) / 2.0, (c[0][1] + c[7][1]) / 2.0, c.iter().map(|p| p[2]).fold(f32::MIN, f32::max) + 12.0]
        }
        None => [pos[0], pos[1], pos[2] + 60.0],
    });
    let screen = top.zip(cameras.single().ok()).and_then(|(p, (cam, t))| cam.world_to_viewport(t, space::to_bevy(p)).ok());
    if words != *last {
        *last = words.clone();
        for (e, ..) in &roots {
            commands.entity(e).despawn();
        }
        let Some((name, refused)) = words else { return };
        let f = &kit_of(&mut kit, data.as_deref(), &mut images, formats.as_deref()).small;
        let colour = if refused.is_some() { BAD } else { GOOD };
        let text = crate::weapon_wheel::draw::text;
        commands.spawn((LabelRoot, Node { position_type: PositionType::Absolute, ..default() }, Visibility::Hidden, Pickable::IGNORE, GlobalZIndex(69))).with_children(|r| {
            text(r, f, &name, 0.0, -44.0, 0, colour);
            if let Some(why) = refused {
                text(r, f, why.words(), 0.0, -22.0, 0, colour);
            }
        });
        return;
    }
    for (_, mut node, mut vis) in &mut roots {
        match screen {
            Some(at) => {
                node.left = Val::Px(at.x);
                node.top = Val::Px(at.y);
                if *vis != Visibility::Inherited {
                    *vis = Visibility::Inherited;
                }
            }
            None if *vis != Visibility::Hidden => *vis = Visibility::Hidden,
            None => {}
        }
    }
}

pub struct OnlineBuildPlugin;

impl Plugin for OnlineBuildPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Build>().add_systems(Update, (input, aim).chain().in_set(PlaySet::Ui));
        if app.world().contains_resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>() {
            app.init_gizmo_group::<BuildGizmos>().add_systems(Startup, configure).add_systems(Update, (preview, outline, draw, label).chain().after(aim).in_set(PlaySet::Ui));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(n: &str, c: &str) -> Item {
        Item { base: 1, price: 10, name: n.into(), category: c.into() }
    }

    /// A catalogue comes in parts, in order; it is held once whole, with its categories.
    #[test]
    fn a_catalogue_is_held_once_whole() {
        let mut b = Build::default();
        b.told(0, 3, 15, vec![item("a", "Storage"), item("b", "Beds")]);
        assert!(b.items.is_empty());
        // A part out of its place is not taken.
        b.told(5, 3, 15, vec![item("x", "Storage")]);
        assert!(b.items.is_empty());
        b.told(2, 3, 15, vec![item("c", "Storage")]);
        assert_eq!(b.items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(b.categories, ["Storage", "Beds"]);
        assert_eq!(b.step, 15.0);
        // A new one replaces it.
        b.told(0, 1, 30, vec![item("z", "Other")]);
        assert_eq!((b.items.len(), b.step), (1, 30.0));
        b.clear();
        assert!(b.items.is_empty());
    }

    /// Left and Right go round the chosen one's category; Page Up and Down go to the
    /// first thing of the category before or after, round.
    #[test]
    fn things_are_chosen_within_a_category_and_categories_in_turn() {
        let mut b = Build::default();
        b.told(0, 5, 15, vec![item("box", "Storage"), item("bed", "Beds"), item("locker", "Storage"), item("cot", "Beds"), item("rug", "Decor")]);
        assert_eq!(b.item().unwrap().name, "box");
        b.step_item(1);
        assert_eq!(b.item().unwrap().name, "locker");
        b.step_item(1);
        assert_eq!(b.item().unwrap().name, "box", "round");
        b.step_item(-1);
        assert_eq!(b.item().unwrap().name, "locker");
        b.step_category(1);
        assert_eq!(b.item().unwrap().name, "bed");
        b.step_category(1);
        assert_eq!(b.item().unwrap().name, "rug");
        b.step_category(1);
        assert_eq!(b.item().unwrap().name, "box", "round");
        b.step_category(-1);
        assert_eq!(b.item().unwrap().name, "rug");
    }

    /// A model whose box starts below its origin is lifted onto the surface, one that
    /// starts above it is let down.
    #[test]
    fn a_thing_stands_on_its_boxs_bottom() {
        assert_eq!(standing([1.0, 2.0, 100.0], -30.0), [1.0, 2.0, 130.0]);
        assert_eq!(standing([1.0, 2.0, 100.0], 9.0), [1.0, 2.0, 91.0]);
    }

    /// The cards keep their gaps, whichever is chosen, and fit the bar, which stays
    /// clear of the HUD's corners or goes over them.
    #[test]
    fn the_cards_fit_the_bar() {
        for chosen in 0..5 {
            let mids = card_middles(5, chosen);
            let half = |k: usize| if k == chosen { CHOSEN.x / 2.0 } else { CARD.x / 2.0 };
            for k in 0..4 {
                assert!((mids[k + 1] - half(k + 1) - mids[k] - half(k) - CARD_GAP).abs() < 0.01);
            }
            assert!((mids[4] + half(4) + mids[0] - half(0)).abs() < 0.01, "centred");
            assert!(mids[4] + half(4) < BAR_MIN / 2.0);
        }
        let (w, top) = bar_place(960.0 * 16.0 / 9.0);
        assert!(w <= 960.0 * 16.0 / 9.0 - HUD_CORNERS && top == BAR_TOP);
        assert_eq!(bar_place(1280.0), (BAR_MIN, BAR_TOP_NARROW));
    }

    /// The bar: the path, the chosen card in the middle of up to five, the count.
    #[test]
    fn the_bar_shows_the_chosen_thing_in_the_middle() {
        let mut b = Build::default();
        let things: Vec<Item> = (0..7).map(|i| item(&format!("t{i}"), "Furniture > Seats")).collect();
        b.told(0, 7, 15, things);
        let bar = Bar::of(&b).unwrap();
        assert_eq!(bar.path, "BUILD  >  FURNITURE  >  SEATS");
        assert_eq!(bar.cards.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), ["t5", "t6", "t0", "t1", "t2"]);
        assert!(bar.cards[2].2 && bar.cards.iter().filter(|c| c.2).count() == 1);
        assert_eq!(bar.count, "1 of 7");
        // A short category: all of it, in order.
        let mut s = Build::default();
        s.told(0, 2, 15, vec![item("a", "Decor"), item("b", "Decor")]);
        s.step_item(1);
        let bar = Bar::of(&s).unwrap();
        assert_eq!(bar.cards.iter().map(|c| (c.0.as_str(), c.2)).collect::<Vec<_>>(), [("a", false), ("b", true)]);
    }

    /// What of a house's own the owner may hide: clutter and furniture, not the house
    /// itself, a door out, a quest's or a scripted thing.
    #[test]
    fn only_clutter_and_furniture_of_the_house_are_hidden() {
        assert!(hideable(*b"STAT", Some("Clutter\\Office\\Desk01.nif"), false, false));
        assert!(hideable(*b"STAT", Some("meshes/furniture/bed01.nif"), false, false));
        assert!(!hideable(*b"STAT", Some("Architecture\\Goodsprings\\Wall01.nif"), false, false));
        assert!(!hideable(*b"STAT", None, false, false));
        assert!(hideable(*b"FURN", Some("Dungeons\\Chair.nif"), false, false));
        assert!(hideable(*b"CONT", None, false, false));
        assert!(!hideable(*b"LIGH", None, false, false), "a light with no model is not seen to be picked");
        assert!(!hideable(*b"DOOR", Some("Clutter\\Door.nif"), false, false));
        assert!(!hideable(*b"ACTI", Some("Clutter\\Radio.nif"), false, false));
        assert!(!hideable(*b"FURN", Some("Furniture\\Bed.nif"), true, false), "scripted");
        assert!(!hideable(*b"CONT", None, false, true), "fixed");
    }

    /// A thing with no name is called by its model's file.
    #[test]
    fn a_model_file_reads_as_words() {
        assert_eq!(model_words("Clutter\\Office\\OfficeDesk01.nif"), "Office Desk");
        assert_eq!(model_words("architecture/shack/NVShackWall_02.NIF"), "NV Shack Wall");
        assert_eq!(model_words("clutter\\bucket01.nif"), "Bucket");
    }

    /// A reference's box follows its scale; with no turn, the corners are the box's own.
    #[test]
    fn a_picked_box_follows_its_scale() {
        let c = box_corners([10.0, 0.0, 0.0], [0.0; 3], 2.0, [-1.0, -2.0, 0.0], [1.0, 2.0, 3.0]);
        assert_eq!(c[0], [8.0, -4.0, 0.0]);
        assert_eq!(c[7], [12.0, 4.0, 6.0]);
        assert_eq!(box_corners([0.0; 3], [0.0; 3], 1.0, [0.0; 3], [1.0; 3])[7], corners([0.0; 3], 0.0, [0.0; 3], [1.0; 3])[7]);
    }

    /// The selecting mode's bar: one card, what Delete does in the keys.
    #[test]
    fn the_selecting_bar_says_what_delete_does() {
        let mut b = Build::default();
        b.told(0, 1, 15, vec![item("box", "Storage")]);
        b.select = true;
        let bar = Bar::of(&b).unwrap();
        assert_eq!((bar.path.as_str(), bar.cards.len()), ("BUILD  >  SELECT", 1));
        assert!(!bar.keys.contains("Del)"));
        b.picked = Some(Picked { r: 1, name: "Desk".into(), pick: Pick::Own, pos: [0.0; 3], rot: [0.0; 3], scale: 1.0, bounds: None });
        let bar = Bar::of(&b).unwrap();
        assert!(bar.keys.starts_with("Del) Hide") && bar.cards[0].0 == "Desk");
    }

    /// A thing faces the player, on the step, and turns by whole steps.
    #[test]
    fn a_thing_faces_the_player_on_the_step() {
        assert!((heading_of(0.0, 0, 15.0).to_degrees() - 180.0).abs() < 1e-2);
        assert!((heading_of(50f32.to_radians(), 0, 15.0).to_degrees() - 225.0).abs() < 1e-2);
        assert!((heading_of(50f32.to_radians(), 2, 15.0).to_degrees() - 255.0).abs() < 1e-2);
        assert!((heading_of(0.0, -13, 15.0).to_degrees() - 345.0).abs() < 1e-2);
    }

    /// The box's corners follow the place; the probe is drawn in and lifted, and a box
    /// too thin is not tried.
    #[test]
    fn the_box_follows_the_place_and_the_probe_is_drawn_in() {
        let c = corners([100.0, 0.0, 10.0], 0.0, [-10.0, -20.0, 0.0], [10.0, 20.0, 30.0]);
        assert_eq!(c[0], [90.0, -20.0, 10.0]);
        assert_eq!(c[7], [110.0, 20.0, 40.0]);
        // Turned half round, a point on +x goes to -x (whichever way the engine turns).
        let t = corners([0.0; 3], std::f32::consts::PI, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
        assert!((t[1][0] + 10.0).abs() < 1e-3 && t[1][1].abs() < 1e-3);
        let (half, mid) = probe_box([-10.0, -20.0, 0.0], [10.0, 20.0, 30.0]).unwrap();
        assert_eq!(half, [7.0, 17.0, 12.0]);
        assert_eq!(mid, [0.0, 0.0, 18.0]);
        assert_eq!(probe_box([0.0; 3], [4.0, 40.0, 40.0]), None);
    }
}
