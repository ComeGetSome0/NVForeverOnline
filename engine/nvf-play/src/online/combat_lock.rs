//! Combat on an online server, made simple (the owner, 2026-12-21: "an endless combat; I
//! would make it simpler: took damage, 30 seconds you cannot go into cells; and some
//! indicator of combat mode, top right, red"; online-server.md §26.220).
//!
//! - **The rule**: a player hurt (a hit from an NPC or another player, as the server sends
//!   it to this game: nvforever's `online`, `Event::Hit`) is in combat for [`SECONDS`]
//!   from that hit; each new hit starts the count again ([`hurt`]). Nothing else holds it
//!   (an NPC that still hunts the player after the hits stop does not), so it always ends.
//!   A hit effect's drain (a poison's tick) does not count, and a hit that took nothing
//!   (a god's) neither. Dying ends it, and so does leaving the server.
//! - **While it lasts**: a door to another place (a load door) is not gone through; E on
//!   one says so in the corner ([`door_line`], `crate::activate`). The server keeps the
//!   same count from the same hits and refuses such a trip itself (nvforever's
//!   `online::server::combat_lock`), so a game that skips this check is put back.
//! - **The indicator** ([`CombatLockPlugin`]): a red box at the HUD's top right, "COMBAT"
//!   and the seconds left, shown with the HUD [design: the owner's "top right, red"].
//!
//! Off a server nothing here happens: a game alone gets no such hits. Log: `combat lock: ...`.

use crate::hud::{HudSet, HudView, MARGIN_X, MARGIN_Y};
use crate::interface::{bc_supported, u};
use crate::script::ScriptState;
use crate::start_menu::{text, Faces};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_assets::GameData;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a hit keeps a player in combat (seconds) [design: the owner's 30].
pub const SECONDS: f32 = 30.0;

/// The box's red and its words' colour [design: the owner's "red"].
const RED: Color = Color::srgba(0.62, 0.06, 0.04, 0.88);
const WORDS: Color = Color::srgba(1.0, 0.93, 0.88, 1.0);
/// The box's height and its words' inset left and right, interface units [design].
const HEIGHT: f32 = 40.0;
const PAD: f32 = 14.0;

/// When the combat ends, if it lasts.
static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

fn until() -> std::sync::MutexGuard<'static, Option<Instant>> {
    UNTIL.lock().unwrap_or_else(|e| e.into_inner())
}

/// This player was hurt now (module notes): in combat for [`SECONDS`] from now.
pub fn hurt() {
    let mut u = until();
    if u.is_none_or(|t| t <= Instant::now()) {
        info!("combat lock: hurt: in combat for {SECONDS:.0} s, no doors to other places");
    }
    *u = Some(Instant::now() + Duration::from_secs_f32(SECONDS));
}

/// The combat ends now (death, off the server).
pub fn clear() {
    if until().take().is_some_and(|t| t > Instant::now()) {
        info!("combat lock: ended early (dead, or off the server)");
    }
}

/// The seconds of combat left, or none out of combat.
pub fn left() -> Option<f32> {
    seconds_left(*until(), Instant::now())
}

fn seconds_left(until: Option<Instant>, now: Instant) -> Option<f32> {
    until.and_then(|t| t.checked_duration_since(now)).map(|d| d.as_secs_f32()).filter(|s| *s > 0.0)
}

/// The seconds shown: whole ones, rounded up, so the box never reads 0 while it stands.
pub fn shown_seconds(left: f32) -> u32 {
    left.ceil().max(1.0) as u32
}

/// The corner's line for a load door refused in combat (`fnv_util::words`: a language
/// file names it).
pub fn door_line(left: f32) -> String {
    format!("{} ({} s)", fnv_util::words::tr("You cannot go through doors in combat"), shown_seconds(left))
}

/// The indicator's words, in English when the install's font has no letters for the
/// language's (`crate::combat_text::writable`).
fn badge_text(face: &crate::interface::Face, left: f32) -> String {
    let word = fnv_util::words::tr("COMBAT");
    let word = if crate::combat_text::writable(face, word) { word } else { "COMBAT" };
    format!("{word} {}", shown_seconds(left))
}

#[derive(Component)]
struct CombatRoot;

pub struct CombatLockPlugin;

impl Plugin for CombatLockPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, draw.after(HudSet).in_set(PlaySet::Ui));
    }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    view: Res<HudView>,
    script: Option<Res<ScriptState>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    (mut faces, mut last): (Local<Option<Faces>>, Local<Option<u32>>),
    (roots, mut rebuild): (Query<Entity, With<CombatRoot>>, crate::interface::HudRebuild),
) {
    let _hud = crate::interface::hud_units();
    let rebuilt = rebuild.stale();
    // Dying ends it (module notes).
    if script.as_deref().and_then(|s| s.rt.as_ref()).is_some_and(|rt| rt.game.is_dead(FormId::PLAYER_REF)) {
        clear();
    }
    let on = view.shown && !view.pipboy_up && !view.kill_cam && !view.end_view && !view.slideshow;
    let now = left().filter(|_| on).map(shown_seconds);
    if !rebuilt && *last == now {
        return;
    }
    for e in &roots {
        commands.entity(e).try_despawn();
    }
    *last = now;
    let Some(secs) = now else { return };
    let faces = faces.get_or_insert_with(|| Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref())));
    let face = &faces.entry;
    let words = badge_text(face, secs as f32);
    let width = crate::quick_loot::ink_width(face, &words) + 2.0 * PAD;
    let base = (HEIGHT + crate::quick_loot::cap(face)) / 2.0;
    let root = Node { position_type: PositionType::Absolute, right: u(MARGIN_X), top: u(MARGIN_Y), width: u(width), height: u(HEIGHT), ..default() };
    commands.spawn((CombatRoot, root, BackgroundColor(RED), GlobalZIndex(60), Pickable::IGNORE)).with_children(|p| {
        text(p, face, &words, PAD + 1.5, base + 1.5, Color::BLACK.with_alpha(0.7));
        text(p, face, &words, PAD, base, WORDS);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combat_lasts_its_seconds_and_then_is_over() {
        let t = Instant::now();
        let until = Some(t + Duration::from_secs(30));
        assert!(seconds_left(until, t).is_some_and(|s| (s - 30.0).abs() < 0.01));
        assert!(seconds_left(until, t + Duration::from_secs(29)).is_some());
        assert_eq!(seconds_left(until, t + Duration::from_secs(30)), None);
        assert_eq!(seconds_left(until, t + Duration::from_secs(31)), None);
        assert_eq!(seconds_left(None, t), None);
    }

    #[test]
    fn the_seconds_shown_never_read_zero() {
        assert_eq!(shown_seconds(29.2), 30);
        assert_eq!(shown_seconds(0.1), 1);
        assert_eq!(shown_seconds(30.0), 30);
    }
}
