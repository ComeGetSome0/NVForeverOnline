//! Stand-in for the parent repository's Seamless doors (not ported: a door's far side is
//! not staged in an online game; render port, docs/design/online-server.md §26.127). The
//! ported render code reads these resources to cut its history at a crossing; neither is
//! ever inserted here, so there is no crossing and no door's black.
use bevy::prelude::*;

/// Seamless door crossings so far: never present.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct SwapCount(pub u32);

/// A door's far side staged for a crossing: never present.
#[derive(Resource, Debug, Default)]
pub struct Staged;

impl Staged {
    /// Whether the door's black is up and only settles (`Some(true)`): never here.
    pub fn arrival_black(&self) -> Option<bool> {
        None
    }
}
