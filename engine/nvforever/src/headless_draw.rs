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
//!
//! **The meshes' data** (docs/design/online-server.md §26.61). A game that draws sends a
//! mesh made for the GPU alone (`RenderAssetUsages::RENDER_WORLD`, every model's shapes,
//! the actors' parts, the terrain, the trees) to the GPU at the end of the frame it was
//! added in and keeps in the main world only its box (`Mesh::final_aabb`) and a skinned
//! mesh's joint boxes: its vertices and triangles are gone from the main world, so nothing
//! the simulation runs can read them [documented: `bevy_mesh` `Mesh::take_gpu_data`, the
//! render world's extraction]. A headless game has no render world, so nothing took them
//! and every mesh it ever loaded kept its vertices in memory for as long as its model was
//! cached. [`release_mesh_data`] does what the extraction does, at the same point of the
//! frame (`Last`): the data is taken out and dropped, the box stays. A mesh the main world
//! reads (`MAIN_WORLD`: vertex morphs, a skinned copy's source, the sky's dome) is left
//! whole, as a drawn game leaves it. A shape's entity gets its bounds as before
//! (`calculate_bounds` reads `final_aabb`), so [`strip`] still sees them.

use bevy::asset::RenderAssetUsages;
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

/// How much mesh data [`release_mesh_data`] has dropped, logged as [`Stripped`] is.
#[derive(Resource, Default)]
pub struct Released {
    meshes: u64,
    bytes: u64,
    logged: u64,
    at: f32,
}

/// Whether a mesh's data goes, as a drawn game's extraction takes it (module notes).
fn released(usage: RenderAssetUsages) -> bool {
    !usage.contains(RenderAssetUsages::MAIN_WORLD)
}

/// A headless game drops the data of each mesh made for the GPU alone, keeping its box
/// (module notes, "The meshes' data").
pub fn release_mesh_data(mut events: MessageReader<AssetEvent<Mesh>>, mut meshes: ResMut<Assets<Mesh>>, mut out: ResMut<Released>, time: Res<Time>) {
    for event in events.read() {
        let (AssetEvent::Added { id } | AssetEvent::Modified { id }) = event else { continue };
        let Some(mesh) = meshes.get_mut_untracked(*id) else { continue };
        if !released(mesh.asset_usage) {
            continue;
        }
        // An error: taken already (nothing left to drop).
        if let Ok(data) = mesh.take_gpu_data() {
            out.meshes += 1;
            out.bytes += (data.get_vertex_buffer_size() + data.get_index_buffer_bytes().map_or(0, <[u8]>::len)) as u64;
        }
    }
    let now = time.elapsed_secs();
    if out.meshes != out.logged && now - out.at >= LOG_EVERY {
        info!("headless: {} meshes' data dropped, {:.1} MB (only their boxes kept, as a drawn game's extraction leaves them; {} since the last line)", out.meshes, out.bytes as f64 / 1_048_576.0, out.meshes - out.logged);
        out.logged = out.meshes;
        out.at = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gpu_only_meshs_data_goes_its_box_stays() {
        use bevy::camera::primitives::MeshAabb;
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default())).init_asset::<Mesh>().init_resource::<Released>().add_systems(Last, release_mesh_data);
        let tri = |usage| {
            Mesh::new(bevy::mesh::PrimitiveTopology::TriangleList, usage)
                .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32, 0.0, 0.0], [2.0, 0.0, 0.0], [0.0, 3.0, -1.0]])
                .with_inserted_indices(bevy::mesh::Indices::U32(vec![0, 1, 2]))
        };
        let mut meshes = app.world_mut().resource_mut::<Assets<Mesh>>();
        let gpu = meshes.add(tri(RenderAssetUsages::RENDER_WORLD));
        let read = meshes.add(tri(RenderAssetUsages::default()));
        app.update();
        let meshes = app.world().resource::<Assets<Mesh>>();
        let gpu = meshes.get(&gpu).unwrap();
        assert!(gpu.try_attribute(Mesh::ATTRIBUTE_POSITION).is_err(), "its vertices are gone");
        let b = gpu.get_aabb().unwrap();
        assert_eq!((Vec3::from(b.min()), Vec3::from(b.max())), (Vec3::new(0.0, 0.0, -1.0), Vec3::new(2.0, 3.0, 0.0)), "its box stays");
        assert!(meshes.get(&read).unwrap().try_attribute(Mesh::ATTRIBUTE_POSITION).is_ok(), "a mesh the main world reads stays whole");
        assert_eq!(app.world().resource::<Released>().meshes, 1);
    }

    #[test]
    fn only_a_static_shape_with_bounds_loses_its_drawing() {
        assert!(!kept(true, false, false, false));
        assert!(kept(false, false, false, false), "no bounds yet: kept, its box unknown");
        assert!(kept(true, true, false, false), "an actor's: its hit volume is sized from it");
        assert!(kept(true, false, true, false), "skinned: its bounds follow the pose");
        assert!(kept(true, false, false, true), "a held weapon's: its muzzle");
    }
}
