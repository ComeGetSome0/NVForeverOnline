//! A SpeedTree as the view has it: the wood and the leaves the game's client grows from the
//! tree's file (`fnv_spt`, docs/spec-notes/speedtree.md), standing still.

use super::model::{Look, Mesh, Model, Vertex};
use fnv_pbr::shape::NifAlpha;
use fnv_vfs::Vfs;
use fnv_world::placed::TreeRecord;

/// The tree of the record; `None`: its file is not there, or not one that can be read.
pub fn grown(vfs: &Vfs, r: &TreeRecord) -> Option<Model> {
    let data = vfs.read(&r.model)?.ok()?;
    // A broken file is no reason to lose the reader's thread.
    let made = std::panic::catch_unwind(|| {
        let t = fnv_spt::Tree::parse(&data).ok()?;
        let g = fnv_spt::generate(&t);
        Some((t, g))
    });
    let (tree, g) = made.ok().flatten()?;
    let size = r.size? / g.width().max(g.top()).max(1e-6);
    let big = |p: [f32; 3]| p.map(|v| v * size);
    // Darker the deeper in the crown.
    let shade = |dim: Option<f32>, z: f32| {
        let c = (dim.map_or(1.0, |d| g.brightness(d, z)).clamp(0.0, 1.0) * 255.0) as u8;
        [c, c, c, 255]
    };
    let mut meshes = Vec::new();
    let wood = (0..g.positions.len()).map(|i| Vertex { at: big(g.positions[i]), normal: g.normals[i], uv: g.uvs[i], color: shade(r.branch_dimming, g.positions[i][2]) });
    meshes.push(Mesh { look: Look { texture: bark(&tree.bark_texture), ..Default::default() }, vertices: wood.collect(), triangles: g.indices.as_chunks::<3>().0.to_vec(), ..Default::default() });
    if let Some(texture) = &r.leaf_texture {
        let look = Look { texture: Some(fnv_vfs::texture_path(texture)), alpha: NifAlpha::Mask(0.5), two_sided: true, card: true, ..Default::default() };
        let mut m = Mesh { look, ..Default::default() };
        for l in &g.leaves {
            let ([w, h], [px, py]) = (l.size, l.pivot);
            // The corners of the leaf's part of the picture: bottom right, bottom left, top
            // left, top right (speedtree.md §3, tag 10002).
            let c = tree.leaf_uvs.get(l.map).copied().unwrap_or([1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0]);
            let first = m.vertices.len() as u32;
            for (k, x, y) in [(1, -px, -py), (0, 1.0 - px, -py), (3, 1.0 - px, 1.0 - py), (2, -px, 1.0 - py)] {
                m.vertices.push(Vertex { at: big(l.position), normal: [x * w * size, y * h * size, 0.0], uv: [c[2 * k], c[2 * k + 1]], color: shade(r.leaf_dimming, l.position[2]) });
            }
            m.triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
        }
        meshes.push(m);
    }
    Model::new(meshes)
}

/// Where the archives have the bark the tree's author named (speedtree.md §6).
fn bark(authored: &str) -> Option<String> {
    let name = authored.rsplit(['\\', '/']).next()?.trim();
    let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
    (!stem.is_empty()).then(|| format!("textures\\trees\\branches\\{}.dds", stem.to_ascii_lowercase()))
}
