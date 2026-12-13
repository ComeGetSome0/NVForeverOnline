//! Building in one's own house on an online server, the player's side (docs/design/
//! online-server.md §26.126; the owner, 2026-12-12: furniture and containers built in
//! one's own property): a placing mode with a preview.
//!
//! The server owns what is built and what there is to build (nvforever
//! `online::server::building`); it tells this game the catalogue ([`Build::told`]), and
//! nvforever's `online::houses` sends what this player asks ([`Build::place`],
//! [`Build::remove`]). Here:
//!
//! - **The mode** opens and closes with [`KEY`] while playing on a server that has things
//!   to build. Open, the thing chosen is drawn where the crosshair's line first meets the
//!   world within [`REACH`] (the floor, a table's top, a shelf: a free place), facing the
//!   player, its heading on the server's turn step: a preview only this player sees, with
//!   no collision ([`preview`]).
//! - **Keys** [design]: Left and Right choose the thing, Up and Down turn it one step,
//!   Enter builds it there (the server takes its price, checks the place and answers in
//!   words), Delete takes away the built thing the crosshair is on.
//! - **A panel** at the top names the thing, its price and the keys ([`draw`]).
//!
//! Whether this player may build here (its own house) is the server's to say: asked
//! elsewhere, it answers in words and nothing is built.
//!
//! The words are this game's own, in English: the HUD's font has no Cyrillic letters yet.
//!
//! Log lines: `build mode: …`.

use crate::dropped::Placed;
use crate::interface::{bc_supported, u};
use crate::phys::PhysState;
use crate::player::Player;
use crate::start_menu::{text, Faces};
use crate::{Location, PlaySet, PlayWorld, RenderCell};
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::math::Affine3A;
use bevy::prelude::*;
use fnv_phys::{layers, Filter, Owner};
use fnv_sim::FormId;
use nvf_assets::model::ModelCtx;
use nvf_assets::GameData;

/// The key that opens and closes the mode [design].
pub const KEY: KeyCode = KeyCode::F8;
/// How far along the crosshair's line a thing is placed (units) [design: across a room;
/// the server's own limit is from the player's feet, `building::PLACE_REACH`].
pub const REACH: f32 = 450.0;
const WIDTH: f32 = 820.0;
const LINE_H: f32 = 24.0;
const PAD: f32 = 10.0;

/// A thing to build, as the server tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub base: u32,
    pub price: u32,
    pub name: String,
}

/// The building mode (module notes).
#[derive(Resource, Debug, Default)]
pub struct Build {
    /// The catalogue, whole (empty: nothing to build on this server, or not told yet).
    items: Vec<Item>,
    /// The parts of a catalogue still coming in, and how many things it has in all.
    coming: (Vec<Item>, usize),
    /// Degrees every heading is brought to.
    step: f32,
    open: bool,
    chosen: usize,
    /// Steps the thing is turned from facing the player.
    turn: i32,
    /// Where the preview stands now: position and heading (radians).
    spot: Option<([f32; 3], f32)>,
    /// The run-time reference the crosshair is on.
    aimed: Option<u32>,
    /// What this player asks to build, for nvforever to send: the thing's number, where,
    /// its heading.
    pub place: Vec<(u16, [f32; 3], f32)>,
    /// The built things this player asks to take away, for nvforever to send.
    pub remove: Vec<u32>,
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
            self.step = f32::from(step.max(1));
            self.chosen = self.chosen.min(self.items.len().saturating_sub(1));
            info!("build mode: {} things to build, turn step {} degrees", self.items.len(), self.step);
        }
    }

    /// Off the server: nothing to build.
    pub fn clear(&mut self) {
        if !self.items.is_empty() || self.open || !self.place.is_empty() || !self.remove.is_empty() {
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

/// The mode's keys (module notes).
fn input(mut build: ResMut<Build>, keys: Res<ButtonInput<KeyCode>>, mut typed: MessageReader<KeyboardInput>, state: Res<State<crate::PlayState>>, capture: Option<Res<crate::bindings::KeyboardCapture>>) {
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
        info!("build mode: {}", if b.open { "open" } else { "closed" });
        return;
    }
    if !b.open {
        return;
    }
    let n = b.items.len();
    for k in events.iter().filter(|k| k.state.is_pressed()) {
        match &k.logical_key {
            Key::ArrowLeft => b.chosen = (b.chosen + n - 1) % n,
            Key::ArrowRight => b.chosen = (b.chosen + 1) % n,
            Key::ArrowUp => b.turn += 1,
            Key::ArrowDown => b.turn -= 1,
            Key::Enter => {
                if let (Some((pos, yaw)), Some(item)) = (b.spot, b.item()) {
                    info!("build mode: asks for {} at ({:.0}, {:.0}, {:.0}) heading {:.0}", item.name, pos[0], pos[1], pos[2], yaw.to_degrees());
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

/// Where the crosshair's line meets the world: the preview's place, and the run-time
/// reference there (module notes).
fn aim(mut build: ResMut<Build>, player: Option<Res<Player>>, phys: Option<ResMut<PhysState>>, control: Option<Res<crate::control::PlayerControl>>) {
    let b = &mut *build;
    if !b.open {
        b.spot = None;
        b.aimed = None;
        return;
    }
    let (Some(player), Some(mut phys)) = (player, phys) else { return };
    let crosshair = control.as_deref().and_then(|c| c.crosshair);
    let (eye, dir) = crate::control::Crosshair::ray(crosshair.as_ref(), player.eye(), player.look_dir());
    let mut filter = Filter { no_actors: true, ..Default::default() };
    // Trigger volumes do not block the view (`crate::activate`).
    filter.exclude_layers.insert(layers::TRIGGER);
    let hit = phys.ray(eye, dir, REACH, filter);
    b.spot = hit.map(|h| (h.point, heading_of(player.heading, b.turn, b.step)));
    b.aimed = hit.and_then(|h| match h.owner {
        Owner::Ref { form_id, .. } if FormId(form_id).is_dynamic() => Some(form_id),
        _ => None,
    });
}

/// The preview's root: the thing it shows.
#[derive(Component)]
struct PreviewRoot(u32);

type Cells<'w, 's> = Query<'w, 's, (Entity, &'static RenderCell, &'static Transform), Without<PreviewRoot>>;

/// The thing chosen drawn at the preview's place: its model's shapes under the house's
/// cell, with no collision and no reference (module notes).
#[allow(clippy::too_many_arguments)]
fn preview(mut commands: Commands, build: Res<Build>, d: Option<Res<PlayWorld>>, here: Option<Res<Location>>, cells: Cells, mut roots: Query<(Entity, &PreviewRoot, &mut Transform, &ChildOf)>, mut models: ModelCtx, mut failed: Local<Option<u32>>) {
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
    info!("build mode: preview of {base:08X} drawn, {} shapes", model.shapes.len());
}

#[derive(Resource)]
struct BuildLook(Faces);

#[derive(Component)]
struct PanelRoot;

/// What the panel says: the thing's line, and whether a place is found.
type Drawn = (String, bool, bool);

/// The panel (module notes).
#[allow(clippy::too_many_arguments)]
fn draw(mut commands: Commands, build: Res<Build>, look: Option<Res<BuildLook>>, data: Option<Res<GameData>>, mut images: ResMut<Assets<Image>>, formats: Option<Res<CompressedImageFormatSupport>>, roots: Query<Entity, With<PanelRoot>>, mut last: Local<Option<Option<Drawn>>>) {
    let key = build.open.then(|| build.item().map(|i| (format!("< {} of {}: {}, {} caps >", build.chosen + 1, build.items.len(), i.name, i.price), build.spot.is_some(), build.aimed.is_some()))).flatten();
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key.clone());
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some((line, placed, aimed)) = key else { return };
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(BuildLook(faces));
        *last = None;
        return;
    };
    let f = &look.0;
    let amber = Color::srgb(1.0, 0.75, 0.3);
    let grey = Color::srgb(0.7, 0.7, 0.7);
    let lines = [
        ("Build: Left/Right choose, Up/Down turn, Enter build, Delete take away, F8 close".to_string(), amber),
        (line, Color::WHITE),
        (if placed { "Enter: build it here".to_string() } else { "Aim at a place nearer to build".to_string() }, if placed { Color::WHITE } else { grey }),
        (if aimed { "Delete: take away what you aim at (a part of its price back)".to_string() } else { String::new() }, Color::WHITE),
    ];
    commands
        .spawn((
            PanelRoot,
            Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), top: Val::Percent(6.0), margin: UiRect::left(u(-WIDTH / 2.0)), width: u(WIDTH), height: u(lines.len() as f32 * LINE_H + PAD * 2.0), ..default() },
            GlobalZIndex(75),
            Pickable::IGNORE,
            BackgroundColor(Color::BLACK.with_alpha(0.7)),
            BorderColor::all(amber),
        ))
        .with_children(|p| {
            for (i, (t, c)) in lines.iter().enumerate() {
                p.spawn(Node { position_type: PositionType::Absolute, left: u(PAD), top: u(PAD + i as f32 * LINE_H), width: u(WIDTH - PAD * 2.0), height: u(LINE_H), ..default() }).with_children(|n| text(n, &f.small, t, 4.0, LINE_H * 0.8, *c));
            }
        });
}

pub struct OnlineBuildPlugin;

impl Plugin for OnlineBuildPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Build>().add_systems(Update, (input, aim).chain().in_set(PlaySet::Ui));
        if app.world().contains_resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>() {
            app.add_systems(Update, (preview, draw).after(aim).in_set(PlaySet::Ui));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(n: &str) -> Item {
        Item { base: 1, price: 10, name: n.into() }
    }

    /// A catalogue comes in parts, in order; it is held once whole.
    #[test]
    fn a_catalogue_is_held_once_whole() {
        let mut b = Build::default();
        b.told(0, 3, 15, vec![item("a"), item("b")]);
        assert!(b.items.is_empty());
        // A part out of its place is not taken.
        b.told(5, 3, 15, vec![item("x")]);
        assert!(b.items.is_empty());
        b.told(2, 3, 15, vec![item("c")]);
        assert_eq!(b.items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert_eq!(b.step, 15.0);
        // A new one replaces it.
        b.told(0, 1, 30, vec![item("z")]);
        assert_eq!((b.items.len(), b.step), (1, 30.0));
        b.clear();
        assert!(b.items.is_empty());
    }

    /// A thing faces the player, on the step, and turns by whole steps.
    #[test]
    fn a_thing_faces_the_player_on_the_step() {
        assert!((heading_of(0.0, 0, 15.0).to_degrees() - 180.0).abs() < 1e-2);
        assert!((heading_of(50f32.to_radians(), 0, 15.0).to_degrees() - 225.0).abs() < 1e-2);
        assert!((heading_of(50f32.to_radians(), 2, 15.0).to_degrees() - 255.0).abs() < 1e-2);
        assert!((heading_of(0.0, -13, 15.0).to_degrees() - 345.0).abs() < 1e-2);
    }
}
