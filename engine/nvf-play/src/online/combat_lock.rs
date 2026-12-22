//! Combat on an online server, made simple (the owner, 2026-12-21: "an endless combat; I
//! would make it simpler: took damage, 30 seconds you cannot go into cells; and some
//! indicator of combat mode, top right, red"; online-server.md §26.223. The owner,
//! 2026-12-22: "the attacker must enter combat too, combat 10 seconds; and the badge
//! minimalist, just a red crosshair and the time", §26.239).
//!
//! - **The rule**: a player is in combat for [`SECONDS`] after the last hit that took
//!   health, the one it took (an NPC's or another player's, as the server sends it to this
//!   game: nvforever's `online`, `Event::Hit`) and the one it dealt (the server's hit
//!   credit, `crate::online::progress`); each new hit starts the count again
//!   ([`engaged`]). Nothing else holds it (an NPC that still hunts the player after the
//!   hits stop does not), so it always ends. A hit effect's drain (a poison's tick) does
//!   not count, nor a god's hits either way. Dying ends it, and so does leaving the server.
//! - **While it lasts**: a door to another place (a load door) is not gone through; E on
//!   one says so in the corner ([`door_line`], `crate::activate`). The server keeps the
//!   same count from the same hits and refuses such a trip itself (nvforever's
//!   `online::server::combat_lock`), so a game that skips this check is put back.
//! - **The indicator** ([`CombatLockPlugin`]): at the HUD's top right, a red crosshair (a
//!   ring, four ticks and a dot) and the whole seconds left beside it, red with a dark
//!   shadow, no box [design: the owner's "just a red crosshair and the time"]; shown with
//!   the HUD.
//!
//! Off a server nothing here happens: a game alone gets no such hits. Log: `combat lock: ...`.

use crate::hud::{HudSet, HudView, MARGIN_X, MARGIN_Y};
use crate::interface::{at, bc_supported, u};
use crate::script::ScriptState;
use crate::start_menu::{text, Faces};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_assets::GameData;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a hit keeps a player in combat (seconds) [design: the owner's 10, 2026-12-22].
pub const SECONDS: f32 = 10.0;

/// The crosshair's and the seconds' red, and their shadow [design: the owner's "red"].
const RED: Color = Color::srgba(0.92, 0.12, 0.08, 1.0);
const SHADOW: Color = Color::srgba(0.0, 0.0, 0.0, 0.7);
/// The crosshair's size, its ring's line, its ticks' length, the dot, and the gap to the
/// seconds, interface units [design].
const CROSS: f32 = 36.0;
const LINE: f32 = 3.0;
const TICK: f32 = 9.0;
const DOT: f32 = 5.0;
const GAP: f32 = 8.0;

/// When the combat ends, if it lasts.
static UNTIL: Mutex<Option<Instant>> = Mutex::new(None);

fn until() -> std::sync::MutexGuard<'static, Option<Instant>> {
    UNTIL.lock().unwrap_or_else(|e| e.into_inner())
}

/// This player was hurt, or struck someone, now (`why`, for the log; module notes): in
/// combat for [`SECONDS`] from now.
pub fn engaged(why: &str) {
    let mut u = until();
    if u.is_none_or(|t| t <= Instant::now()) {
        info!("combat lock: {why}: in combat for {SECONDS:.0} s, no doors to other places");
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
    let words = secs.to_string();
    let width = CROSS + GAP + crate::quick_loot::ink_width(face, "00");
    let base = (CROSS + crate::quick_loot::cap(face)) / 2.0;
    let root = Node { position_type: PositionType::Absolute, right: u(MARGIN_X), top: u(MARGIN_Y), width: u(width), height: u(CROSS), ..default() };
    commands.spawn((CombatRoot, root, GlobalZIndex(60), Pickable::IGNORE)).with_children(|p| {
        // The crosshair, its shadow first: a ring, four ticks from its edge inwards, a dot.
        for (d, colour) in [(1.5, SHADOW), (0.0, RED)] {
            for (x, y, w, h, round) in crosshair() {
                let mut node = at(x + d, y + d, w, h);
                if round {
                    node.border = UiRect::all(u(LINE));
                    node.border_radius = BorderRadius::MAX;
                    p.spawn((node, BorderColor::all(colour)));
                } else {
                    node.border_radius = if w == h { BorderRadius::MAX } else { BorderRadius::ZERO };
                    p.spawn((node, BackgroundColor(colour)));
                }
            }
        }
        // The seconds beside it, right after the crosshair.
        let x = CROSS + GAP;
        text(p, face, &words, x + 1.5, base + 1.5, SHADOW);
        text(p, face, &words, x, base, RED);
    });
}

/// The crosshair's pieces in its square of [`CROSS`]: (left, top, width, height, a ring).
fn crosshair() -> [(f32, f32, f32, f32, bool); 6] {
    let mid = (CROSS - LINE) / 2.0;
    let dot = (CROSS - DOT) / 2.0;
    [
        (0.0, 0.0, CROSS, CROSS, true),
        (mid, 0.0, LINE, TICK, false),
        (mid, CROSS - TICK, LINE, TICK, false),
        (0.0, mid, TICK, LINE, false),
        (CROSS - TICK, mid, TICK, LINE, false),
        (dot, dot, DOT, DOT, false),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combat_lasts_its_seconds_and_then_is_over() {
        let t = Instant::now();
        let until = Some(t + Duration::from_secs(10));
        assert!(seconds_left(until, t).is_some_and(|s| (s - 10.0).abs() < 0.01));
        assert!(seconds_left(until, t + Duration::from_secs(9)).is_some());
        assert_eq!(seconds_left(until, t + Duration::from_secs(10)), None);
        assert_eq!(seconds_left(until, t + Duration::from_secs(11)), None);
        assert_eq!(seconds_left(None, t), None);
    }

    #[test]
    fn the_crosshairs_pieces_stand_in_its_square() {
        for (x, y, w, h, _) in crosshair() {
            assert!(x >= 0.0 && y >= 0.0 && x + w <= CROSS + 0.01 && y + h <= CROSS + 0.01);
        }
    }

    #[test]
    fn the_seconds_shown_never_read_zero() {
        assert_eq!(shown_seconds(9.2), 10);
        assert_eq!(shown_seconds(0.1), 1);
        assert_eq!(shown_seconds(10.0), 10);
    }
}
