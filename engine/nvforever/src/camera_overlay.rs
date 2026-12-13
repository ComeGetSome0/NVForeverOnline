//! Stand-in for upstream's script camera overlays (§26.125): the overlays come from
//! code mods and extender script calls, which online play does not port. Only the
//! render layers stay reserved, so the cameras' layer lists match upstream's.

/// The layer of overlay geometry drawn before the image-space pass (none online).
pub const OVERLAY_PRE_IS_LAYER: usize = 18;
/// The layer of overlay geometry drawn over the image-space pass, under the UI (none online).
#[allow(dead_code)] // reserved as upstream has it (terrain_surface's layer table test)
pub const OVERLAY_PRE_UI_LAYER: usize = 19;
