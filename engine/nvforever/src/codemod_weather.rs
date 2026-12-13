//! Stand-in for the parent repository's code-mod weather layers (code mods are not ported:
//! render port, docs/design/online-server.md §26.127). The ported sky keeps its
//! `SkyState::codemod_override` field, which is always `None` here; the struct is the
//! parent's, without its precipitation part.
use bevy::prelude::*;

/// Resolved per-frame override installed on [`SkyState::codemod_override`] when
/// at least one `weather-sky` layer is active. `None` on [`SkyState`] is the
/// empty-layer fast path.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CodemodSkyOverride {
    pub sky_zenith: Option<[f32; 3]>,
    pub sky_horizon: Option<[f32; 3]>,
    pub sky_lower: Option<[f32; 3]>,
    pub sun_color: Option<[f32; 3]>,
    /// Normalized game-space direction towards the sun.
    pub sun_direction_game: Option<[f32; 3]>,
    pub ambient_color: Option<[f32; 3]>,
    pub ambient_intensity: Option<f32>,
    pub directional_color: Option<[f32; 3]>,
    pub directional_intensity: Option<f32>,
    pub rtgi_tint: Option<[f32; 3]>,
    pub rtgi_bounce_multiplier: Option<f32>,
    pub fog_start: Option<f32>,
    pub fog_end: Option<f32>,
    pub fog_density: Option<f32>,
    pub fog_color: Option<[f32; 3]>,
    pub cloud_speed: Option<f32>,
    /// Continuously integrated UV scroll phase (0..1) when `cloud_speed` is overridden.
    pub cloud_phase: f32,
    pub cloud_coverage: Option<f32>,
    pub cloud_opacity: Option<f32>,
    pub cloud_tint: Option<[f32; 3]>,
    /// Unified effective wind vector in game space (units/s).
    pub wind_vector_game: Option<[f32; 3]>,
    pub wind_turbulence: Option<f32>,
    /// Additive linear flash light from mod `trigger-lightning` calls this frame.
    pub lightning_flash: [f32; 3],
}

/// The parent's fold of the active layers into [`CodemodSkyOverride`]: nothing to fold here.
pub fn sync_and_fold(_sky: Option<ResMut<crate::sky::SkyState>>) {}
