//! Stand-in for the parent repository's Android performance module (not ported: this
//! fork builds no Android game; render port, docs/design/online-server.md §26.125). Only
//! what the ported render code reads: the thermal policy's logic (`policy`, the parent's
//! file as it is), which the Adaptive quality governor reuses, and a runtime that is
//! never present, so every cap is the page's own.
use bevy::prelude::*;

#[path = "mobile_performance_policy.rs"]
pub(crate) mod policy;

/// The parent's thermal runtime: never inserted here.
#[derive(Resource, Debug, Default)]
pub(crate) struct ThermalRuntime {
    policy: policy::Policy,
}

impl ThermalRuntime {
    pub(crate) fn cap(&self, requested: u32) -> u32 {
        self.policy.cap(requested)
    }

    /// The upscaler the policy asks for: the page's own (no thermal policy here).
    pub(crate) fn render_request(&self, requested: crate::upscaler::UpscalerChoice, _supported: bool) -> crate::upscaler::UpscalerChoice {
        requested
    }
}

/// The frame cap in force: the page's own (no thermal runtime on a desktop).
pub(crate) fn runtime_cap(world: &World, requested: u32) -> u32 {
    world.get_resource::<ThermalRuntime>().map_or(requested, |t| t.cap(requested))
}
