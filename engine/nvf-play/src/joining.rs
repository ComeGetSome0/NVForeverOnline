//! Joining an online server as one flow (the fork; the owner, 2026-12-01). nvforever's
//! `online::syncing::join_flow` sets the phase; this module holds the controls and draws
//! the backdrop.
//!
//! - **Backdrop**: logging in and making the character. The world is not seen (a black
//!   backdrop under the log-in form and the character's menus; not while the character
//!   creator draws in its studio, which is a picture of its own) and nobody walks.
//! - **Covered**: the character is ready, the server is putting it in its place: the
//!   syncing screen (`crate::online::downed`) is over everything, the trip there behind it;
//!   nobody walks.
//! - **Playing**: in its place.
//!
//! Log: `joining: ...`.

use crate::PlaySet;
use bevy::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};

/// Under the tile menus ([`crate::tiles::draw::TILES_Z`] 60), the log-in form and the
/// S.P.E.C.I.A.L. window; over the world and the HUD.
const BACKDROP_Z: i32 = 55;

/// Where the join is (module notes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Playing,
    Backdrop,
    Covered,
}

/// The join's phase (module notes).
#[derive(Resource, Default)]
pub struct Joining {
    pub phase: Phase,
}

/// Whether a join holds the controls now (read by `crate::script::ScriptState::locks`).
static HOLDS: AtomicBool = AtomicBool::new(false);

/// Whether this game is joining an online server and holds every control (module notes).
pub fn joining() -> bool {
    HOLDS.load(Ordering::Relaxed)
}

impl Joining {
    pub fn set(&mut self, phase: Phase) {
        if self.phase != phase {
            info!("joining: {:?} -> {phase:?}", self.phase);
            self.phase = phase;
            HOLDS.store(phase != Phase::Playing, Ordering::Relaxed);
        }
    }
}

#[derive(Component)]
struct BackdropRoot;

pub struct JoiningPlugin;

impl Plugin for JoiningPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Joining>().add_systems(Update, backdrop.in_set(PlaySet::Ui));
    }
}

fn backdrop(mut commands: Commands, joining: Res<Joining>, creator: Option<Res<crate::creator::CreatorMenu>>, roots: Query<Entity, With<BackdropRoot>>) {
    let want = joining.phase == Phase::Backdrop && !creator.is_some_and(|c| c.in_studio());
    let have = !roots.is_empty();
    if want == have {
        return;
    }
    if want {
        commands.spawn((BackdropRoot, Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() }, BackgroundColor(Color::BLACK), GlobalZIndex(BACKDROP_Z), Pickable::IGNORE));
    } else {
        for e in &roots {
            commands.entity(e).despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controls_are_held_until_playing() {
        let mut j = Joining::default();
        j.set(Phase::Backdrop);
        assert!(joining());
        j.set(Phase::Covered);
        assert!(joining());
        j.set(Phase::Playing);
        assert!(!joining());
    }
}
