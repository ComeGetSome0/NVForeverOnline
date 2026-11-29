//! A headless game's world without its drawn shapes (an online server without a window or
//! a GPU, or a bot: docs/design/online-server.md §25, P8).
//!
//! Nothing is drawn there, yet every model it loads was spawned as it is for a drawn game:
//! each shape an entity with a mesh and a material, which the renderer's main-world
//! systems walk every frame (material specialisation, light and view visibility). With a
//! few players' areas loaded those were most of what a server's frame still spent while
//! an area came in [observed 2026-11-29, P8's profile with 5 bots]. This takes the mesh and
//! the material off each shape as it appears, once its bounds are known
//! (`VisibilitySystems::CalculateBounds`). The entity stays, with its transform, its
//! reference ([`RefVisual`]) and its bounds: scripts, animations and doors act on it as
//! before; collision is the physics' own (`nvf_play::phys`), read from the models' data,
//! not from these meshes.
//!
//! Kept whole [design]: the shapes an actor's bounds may come from
//! ([`ActorBoundsCandidate`]: its hit volumes and where it blocks are sized from them,
//! `nvf_play::hitvol`), skinned shapes (their bounds follow the pose), a held weapon's
//! (`limbs`: where its muzzle is), and a shape with no reference.

use bevy::camera::primitives::Aabb;
use bevy::mesh::skinning::SkinnedMesh;
use bevy::prelude::*;
use nvf_assets::NifMaterial;
use nvf_assets::nif_surface_blend::NifBlendMaterial;
use nvf_play::hitvol::ActorBoundsCandidate;
use nvf_play::RefVisual;

use crate::weapons::HeldWeapon;

/// How many shapes [`strip`] has taken the drawing off, logged every [`LOG_EVERY`] s while
/// it changes.
#[derive(Resource, Default)]
pub struct Stripped {
    count: u64,
    logged: u64,
    at: f32,
}

/// Seconds between [`Stripped`]'s log lines.
const LOG_EVERY: f32 = 10.0;

/// What [`strip`] reads of a shape just given a material.
type NewShape = (Entity, Has<Aabb>, Has<ActorBoundsCandidate>, Has<SkinnedMesh>, Has<HeldWeapon>);

/// Whether a shape keeps its mesh and material on a headless game (module notes).
fn kept(bounds: bool, actor: bool, skinned: bool, held: bool) -> bool {
    !bounds || actor || skinned || held
}

/// The headless game's shapes lose their mesh and material (module notes).
pub fn strip(
    mut commands: Commands,
    nif: Query<NewShape, (Added<MeshMaterial3d<NifMaterial>>, With<RefVisual>)>,
    blend: Query<NewShape, (Added<MeshMaterial3d<NifBlendMaterial>>, With<RefVisual>)>,
    mut stripped: ResMut<Stripped>,
    time: Res<Time>,
) {
    for (e, bounds, actor, skinned, held) in nif.iter().chain(blend.iter()) {
        if kept(bounds, actor, skinned, held) {
            continue;
        }
        commands.entity(e).try_remove::<(Mesh3d, MeshMaterial3d<NifMaterial>, MeshMaterial3d<NifBlendMaterial>)>();
        stripped.count += 1;
    }
    let now = time.elapsed_secs();
    if stripped.count != stripped.logged && now - stripped.at >= LOG_EVERY {
        info!("headless: {} shapes not drawn (mesh and material taken off; {} since the last line)", stripped.count, stripped.count - stripped.logged);
        stripped.logged = stripped.count;
        stripped.at = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_static_shape_with_bounds_loses_its_drawing() {
        assert!(!kept(true, false, false, false));
        assert!(kept(false, false, false, false), "no bounds yet: kept, its box unknown");
        assert!(kept(true, true, false, false), "an actor's: its hit volume is sized from it");
        assert!(kept(true, false, true, false), "skinned: its bounds follow the pose");
        assert!(kept(true, false, false, true), "a held weapon's: its muzzle");
    }
}
