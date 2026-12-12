//! The downed player's own screen in online play (the fork's own; queue item 46, the owner's
//! picks, mockups 4A, 4B and 4D of 2026-11-06): while this player is down the death
//! camera fades the view to black (`nvforever`'s `death_cam.rs`), and on it, centred, the
//! Life Giver perk picture in the HUD's colour with one or two lines in the HUD's font:
//!
//! - while the respawn waits: "Respawn in 42" over "at <spawn point>", the picture
//!   dimmed (4A);
//! - once the wait is over: "Respawning" over "at <spawn point>" for the moment until the
//!   server has brought the player back. Nothing is pressed: the respawn is the server's
//!   own step (owner, 2026-12-12, online-server.md §26.114; before, "E) Respawn at
//!   <spawn point>", mockup 4B).
//!
//! Nobody revives a player (owner, 2026-12-12, online-server.md §26.111): a dead player
//! only waits and comes back at a spawn point.
//!
//! What to show is written by `nvforever`'s `online.rs` ([`DownedScreen`]); this module
//! only draws it. No backing and no border: the black is the death camera's.
//!
//! **The syncing screen** (queue item 186, the owner's addition of 2026-11-10): a guest
//! that has just joined, or come back by loading a save after going down, sees a black
//! screen in the same style, the Swift Learner perk picture drawn as the owner's
//! outlines without its "XP" letters (queue item 208, [`crate::sync_icon`]) over
//! a progress bar (once only "Syncing..."; the bar and the player's own background
//! picture: [`super::sync_screen`], online-server.md §26.91), until its game holds the host's
//! world as it is now (`nvforever`'s `online/syncing.rs` decides; [`SyncingScreen`]). Its
//! black is its own, drawn over the game and under the loading screen.

use crate::interface::{amber, at, face, plain_font, Face, Pictures};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use nvf_assets::GameData;

/// The Life Giver perk's Pip-Boy picture [observed: `textures\interface\icons\
/// pipboyimages\perks\perk_life giver.dds` in Fallout - Textures2.bsa; the owner's pick,
/// 2026-11-06].
pub const ICON: &str = r"Interface\Icons\PipboyImages\Perks\perk_life giver.dds";
/// The Swift Learner perk's Pip-Boy picture, the syncing screen's (item 186's pick), drawn
/// as the owner's outlines (item 208, [`crate::sync_icon`]).
pub const SYNC_ICON: &str = crate::sync_icon::SOURCE;
/// The syncing screen's one line [design: the owner's words, item 186].
pub const SYNC_TEXT: &str = "Syncing...";
/// The picture's side, interface units (960 high) [design: mockups 4A-4D].
const ICON_SIZE: f32 = 128.0;
/// The picture's strength while the respawn waits [design: mockup 4A, "dimmed"].
const DIM: f32 = 0.45;
/// The second line's size against the first's [design: mockups 4A, 4B].
const SMALL: f32 = 0.72;

/// What the downed screen says now.
#[derive(Debug, Clone, PartialEq)]
pub enum Downed {
    /// Dead on an online server (nobody is revived): the server brings it back in
    /// `seconds` (0: now) at `point` (none: where the server puts it).
    Online { seconds: u32, point: Option<String> },
}

impl Downed {
    /// The lines shown, and whether the picture is dimmed.
    pub fn lines(&self) -> (String, Option<String>, bool) {
        let Downed::Online { seconds, point } = self;
        let at = point.as_ref().map(|p| format!("at {p}"));
        if *seconds > 0 {
            (format!("Respawn in {seconds}"), at, true)
        } else {
            ("Respawning".to_string(), at, false)
        }
    }
}

/// Written by `online.rs`: what to show, `None` when this player is not down.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct DownedScreen(pub Option<Downed>);

/// Written by `nvforever`'s `online/syncing.rs`: whether the syncing screen is up.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncingScreen(pub bool);

/// Written by `nvforever`'s `online::plugin_sync`: a line under the syncing screen's
/// words (the server's plugins being fetched, and how far), `None` for none.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct SyncingDetail(pub Option<String>);

/// Written by `nvforever`'s `online/syncing.rs`: how far the join is, for the syncing
/// screen's bar ([`super::sync_screen`], online-server.md §26.91).
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct SyncingProgress {
    /// 0 to 1.
    pub fraction: f32,
    /// The step's own words, over the bar ("" for the screen's own).
    pub label: &'static str,
    /// Measured (bytes fetched of a known total): shown as it is. Otherwise a step
    /// reached: the bar eases to it, creeps on a little and never goes back.
    pub measured: bool,
}

pub struct OnlineDownedPlugin;

impl Plugin for OnlineDownedPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DownedScreen>().init_resource::<SyncingScreen>().init_resource::<SyncingDetail>().init_resource::<SyncingProgress>();
        if app.world().contains_resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>() {
            app.add_systems(Update, (draw, super::sync_screen::draw).in_set(PlaySet::Ui));
        }
    }
}

#[derive(Component)]
struct DownedRoot;

struct Kit {
    large: Face,
    small: Face,
    pictures: Pictures,
}

fn scaled(face: &Face, k: f32) -> Face {
    crate::interface::scaled_face(face, k)
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    screen: Res<DownedScreen>,
    roots: Query<Entity, With<DownedRoot>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (data, formats): (Option<Res<GameData>>, Option<Res<CompressedImageFormatSupport>>),
    mut images: ResMut<Assets<Image>>,
    mut last: Local<Option<(Downed, i32)>>,
    mut kit: Local<Option<Kit>>,
) {
    let width = windows.single().map_or(1280.0, |w| 960.0 * w.width() / w.height().max(1.0));
    let now = screen.0.clone().map(|d| (d, width.round() as i32));
    if now == *last {
        return;
    }
    *last = now.clone();
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some((shown, _)) = now else { return };
    let bc = crate::interface::bc_supported(formats.as_deref());
    let data = data.as_deref();
    let kit = kit.get_or_insert_with(|| {
        let large = face(crate::hud::FONT, plain_font(36.0, 15.0), data, &mut images, bc);
        Kit { small: scaled(&large, SMALL), large, pictures: Pictures::load(data) }
    });
    let (first, second, dim) = shown.lines();
    let bright = amber(255.0);
    let (cx, top) = (width / 2.0, 960.0 / 2.0 - ICON_SIZE + 20.0);
    let full = Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() };
    commands.spawn((DownedRoot, full, GlobalZIndex(104))).with_children(|r| {
        if let Some((image, rect)) = kit.pictures.picture(ICON, data, &mut images, bc) {
            let color = bright.with_alpha(if dim { DIM } else { 1.0 });
            r.spawn((at(cx - ICON_SIZE / 2.0, top, ICON_SIZE, ICON_SIZE), ImageNode { rect, color, image_mode: NodeImageMode::Stretch, ..ImageNode::new(image) }));
        }
        let y = top + ICON_SIZE + 10.0;
        crate::weapon_wheel::draw::text(r, &kit.large, &first, cx, y, 0, bright);
        if let Some(s) = &second {
            crate::weapon_wheel::draw::text(r, &kit.small, s, cx, y + kit.large.font.size + 2.0, 0, bright.with_alpha(0.75));
        }
    });
    info!("online downed screen: {first}{}", second.as_ref().map_or(String::new(), |s| format!(" / {s}")));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_follow_the_mockups() {
        // An online server's dead player: no revive, a spawn point to come back at.
        let at = |seconds| Downed::Online { seconds, point: Some("Goodsprings".into()) };
        assert_eq!(at(3).lines(), ("Respawn in 3".into(), Some("at Goodsprings".into()), true));
        // The wait over: nothing to press, the server brings the player back (§26.114).
        assert_eq!(at(0).lines(), ("Respawning".into(), Some("at Goodsprings".into()), false));
        assert_eq!(Downed::Online { seconds: 0, point: None }.lines(), ("Respawning".into(), None, false));
    }
}
