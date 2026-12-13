//! Stand-in for the parent repository's benchmark mode (not ported: render port,
//! docs/design/online-server.md §26.127). The ported render code asks whether a benchmark
//! runs through these resources; neither is ever inserted here.
use bevy::prelude::*;

/// The benchmark's synthetic pool of water: never present.
#[derive(Resource, Debug, Default)]
pub struct Pool {
    pub center: Vec3,
    pub half_width: f32,
}

/// A benchmark run: never present.
#[derive(Resource, Debug, Default)]
pub struct Runtime;
