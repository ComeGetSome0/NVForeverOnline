//! The land far off: the game's own pre-built pieces of it (docs/spec-notes/world.md §7), the
//! ground in pieces of 4 to 32 cells a side, the nearest the finest, and the big things on it
//! in blocks of 4 cells a side. Where the cells themselves are brought the view leaves a
//! hole in it. A world without such files has none.

use super::model::{shapes, still, Image, Look, Model, Vertex};
use super::world::{Reader, Tell};
use fnv_pbr::shape::NifAlpha;
use fnv_world::CELL_SIZE;
use glam::{Vec2, Vec3};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// The ground is seen this far, and the things on it this far: less than the client's own
/// reach, so that a town stays quick to look around [design].
pub const LAND: f32 = 110_000.0;
const THINGS: f32 = 60_000.0;
/// A piece is parted into its quarters nearer than this many of its sides, as the client does
/// it (`lod.rs`).
const PART: f32 = 1.5;
/// Pieces brought at a time.
const HANDFUL: usize = 6;

/// A piece of the land far off: its cells a side, and its south-west cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Piece {
    Land(i32, i32, i32),
    /// Four cells a side.
    Things(i32, i32),
}

impl Piece {
    /// The name its model goes by.
    pub fn name(&self) -> String {
        format!("far:{self:?}")
    }

    fn away(&self, from: Vec2) -> f32 {
        let (side, x, y) = match *self {
            Piece::Land(l, x, y) => (l, x, y),
            Piece::Things(x, y) => (4, x, y),
        };
        let low = Vec2::new(x as f32, y as f32) * CELL_SIZE;
        from.clamp(low, low + side as f32 * CELL_SIZE).distance(from)
    }

    fn path(&self, world: &str) -> String {
        match self {
            Piece::Land(l, x, y) => format!("meshes\\landscape\\lod\\{world}\\{world}.level{l}.x{x}.y{y}.nif"),
            Piece::Things(x, y) => format!("meshes\\landscape\\lod\\{world}\\blocks\\{world}.level4.x{x}.y{y}.nif"),
        }
    }

    /// The piece the file of that path is.
    fn of(world: &str, path: &str) -> Option<Piece> {
        let file = path.strip_prefix("meshes\\landscape\\lod\\")?.strip_prefix(world)?.strip_prefix('\\')?;
        let (things, file) = file.strip_prefix("blocks\\").map_or((false, file), |f| (true, f));
        let (level, at) = file.strip_prefix(world)?.strip_prefix(".level")?.strip_suffix(".nif")?.split_once(".x")?;
        let (x, y) = at.split_once(".y")?;
        let (l, x, y): (i32, i32, i32) = (level.parse().ok()?, x.parse().ok()?, y.parse().ok()?);
        if things { (l == 4).then_some(Piece::Things(x, y)) } else { matches!(l, 4 | 8 | 16 | 32).then_some(Piece::Land(l, x, y)) }
    }
}

/// What the reader knows of the land far off.
#[derive(Default)]
pub struct Far {
    /// The worldspace whose files these are, and their name in the archives.
    world: Option<(u32, String)>,
    files: HashSet<Piece>,
    /// What the camera is to see, the nearest first, and what the view holds, with its
    /// textures.
    wanted: Vec<Piece>,
    held: HashMap<Piece, Vec<String>>,
}

impl Far {
    fn next(&self) -> Vec<Piece> {
        self.wanted.iter().filter(|p| !self.held.contains_key(p)).take(HANDFUL).copied().collect()
    }

    pub fn waits(&self) -> bool {
        self.wanted.iter().any(|p| !self.held.contains_key(p))
    }

    /// The pieces to see from `at`: none lies in another.
    fn choose(&self, at: Vec2) -> Vec<Piece> {
        let top = self.files.iter().filter_map(|p| if let Piece::Land(l, ..) = p { Some(*l) } else { None }).max().unwrap_or(0);
        let mut out = Vec::new();
        let mut parts: Vec<Piece> = self.files.iter().filter(|p| matches!(p, Piece::Land(l, ..) if *l == top)).copied().collect();
        while let Some(p) = parts.pop() {
            let Piece::Land(l, x, y) = p else { continue };
            let away = p.away(at);
            if away > LAND {
                continue;
            }
            let half = l / 2;
            let quarters = [(0, 0), (half, 0), (0, half), (half, half)].map(|(a, b)| Piece::Land(half, x + a, y + b));
            // One whose quarters are not all there stays whole.
            if away < PART * l as f32 * CELL_SIZE && quarters.iter().all(|q| self.files.contains(q)) {
                parts.extend(quarters);
            } else {
                out.push(p);
            }
        }
        out.extend(self.files.iter().filter(|p| matches!(p, Piece::Things(..)) && p.away(at) < THINGS));
        out.sort_by(|a, b| a.away(at).total_cmp(&b.away(at)).then(a.cmp(b)));
        out
    }
}

impl Reader<'_> {
    pub(super) fn forget_far(&mut self) {
        let held: Vec<Piece> = self.far.held.keys().copied().collect();
        held.into_iter().for_each(|p| self.drop_piece(p));
        self.far.wanted.clear();
    }

    fn drop_piece(&mut self, p: Piece) {
        if let Some(textures) = self.far.held.remove(&p) {
            (self.tell)(Tell::DropFar(p));
            textures.iter().for_each(|t| self.drop_texture(t));
        }
    }

    /// Choose anew what is to be seen far off.
    pub(super) fn look_far(&mut self) {
        let Some(h) = self.here.filter(|h| h.far && !h.inside) else { return self.forget_far() };
        let world = self.index.lod_world(h.form);
        if self.far.world.as_ref().is_none_or(|w| w.0 != world) {
            let name = self.index.worldspaces.get(&world).and_then(|w| w.edid.clone()).unwrap_or_default().to_ascii_lowercase();
            self.far.files = self.vfs.paths(|p| Piece::of(&name, p).is_some()).iter().filter_map(|p| Piece::of(&name, p)).collect();
            self.far.world = Some((world, name));
        }
        self.far.wanted = self.far.choose(h.at);
        self.tidy_far();
    }

    /// Drop what is no more to be seen, once what takes its place is there.
    fn tidy_far(&mut self) {
        if !self.far.waits() {
            let wanted: HashSet<Piece> = self.far.wanted.iter().copied().collect();
            let old: Vec<Piece> = self.far.held.keys().filter(|p| !wanted.contains(p)).copied().collect();
            old.into_iter().for_each(|p| self.drop_piece(p));
        }
    }

    pub(super) fn bring_far(&mut self) {
        let Some((_, world)) = self.far.world.clone() else { return };
        let (vfs, nif) = (self.vfs, self.nif);
        let read = |p: &Piece| {
            let s = shapes(&vfs.read(&p.path(&world))?.ok()?, nif).ok()?;
            let m = still(s)?;
            if let Piece::Land(l, ..) = p { land(m, *l) } else { things(m) }
        };
        let made: Vec<(Piece, Option<Model>)> = self.far.next().par_iter().map(|p| (*p, read(p))).collect();
        for (p, m) in made {
            let mut textures: Vec<String> = m.iter().flat_map(Model::textures).cloned().collect();
            textures.sort();
            textures.dedup();
            self.hold_textures(&textures, Vec::<(String, Image)>::new());
            self.far.held.insert(p, textures);
            (self.tell)(Tell::Far(p, m.map(Arc::new)));
        }
        self.tidy_far();
    }
}

/// The blocks' picture has its holes in its alpha, though no property says so (world.md §7).
fn things(mut m: Model) -> Option<Model> {
    for mesh in &mut m.meshes {
        mesh.look.alpha = NifAlpha::Mask(0.5);
    }
    Some(m)
}

/// The ground of a piece: its light by its own slopes (the files have none for the vertices),
/// and a hem hanging from its edge, over the seams between the pieces. The shape without a
/// picture lies at the water's height [observed: world.md §7]: it is shown as water
/// [hypothesis].
fn land(m: Model, side: i32) -> Option<Model> {
    let mut meshes = m.meshes;
    for mesh in &mut meshes {
        if mesh.look.texture.is_none() {
            mesh.look = Look { alpha: NifAlpha::Blend, two_sided: true, opacity: 0.6, ..Default::default() };
            mesh.vertices.iter_mut().for_each(|v| (v.normal, v.color) = ([0.0, 0.0, 1.0], [70, 110, 120, 255]));
            continue;
        }
        let mut slopes = vec![Vec3::ZERO; mesh.vertices.len()];
        let mut edges: HashMap<(u32, u32), (u32, u32, u32)> = HashMap::new();
        for t in &mesh.triangles {
            let [a, b, c] = t.map(|i| Vec3::from(mesh.vertices[i as usize].at));
            let n = (b - a).cross(c - a);
            for (i, j) in [(0, 1), (1, 2), (2, 0)] {
                slopes[t[i] as usize] += n;
                edges.entry((t[i].min(t[j]), t[i].max(t[j]))).or_insert((0, t[i], t[j])).0 += 1;
            }
        }
        for (v, n) in mesh.vertices.iter_mut().zip(slopes) {
            v.normal = n.normalize_or(Vec3::Z).into();
        }
        let mut hem: Vec<(u32, u32)> = edges.into_values().filter(|e| e.0 == 1).map(|e| (e.1, e.2)).collect();
        hem.sort_unstable();
        for (a, b) in hem {
            let first = mesh.vertices.len() as u32;
            for v in [a, b] {
                let v = mesh.vertices[v as usize];
                mesh.vertices.push(Vertex { at: [v.at[0], v.at[1], v.at[2] - 128.0 * side as f32], ..v });
            }
            mesh.triangles.extend([[a, first, first + 1], [a, first + 1, b]]);
        }
    }
    Model::new(meshes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_named_as_its_file_is() {
        for p in [Piece::Land(8, -64, 16), Piece::Things(-10, 3)] {
            assert_eq!(Piece::of("wasteland", &p.path("wasteland")), Some(p));
        }
        assert_eq!(Piece::of("wasteland", "meshes\\landscape\\lod\\wasteland\\blocks\\wasteland.level4.high.x1.y2.nif"), None);
        assert_eq!(Piece::of("wasteland", "meshes\\landscape\\lod\\other\\other.level4.x0.y0.nif"), None);
    }

    #[test]
    fn the_near_is_fine_and_nothing_lies_twice() {
        let mut f = Far::default();
        for l in [4, 8, 16, 32] {
            f.files.extend((-64..64).step_by(l as usize).flat_map(|x| (-64..64).step_by(l as usize).map(move |y| Piece::Land(l, x, y))));
        }
        f.files.insert(Piece::Things(0, 0));
        let got = f.choose(Vec2::new(5000.0, 5000.0));
        let mut cells = HashSet::new();
        for p in &got {
            if let Piece::Land(l, x, y) = *p {
                assert!(p.away(Vec2::splat(5000.0)) >= PART * l as f32 * CELL_SIZE || l == 4);
                for (a, b) in (0..l).flat_map(|a| (0..l).map(move |b| (a, b))) {
                    assert!(cells.insert((x + a, y + b)));
                }
            }
        }
        assert!(cells.contains(&(1, 1)) && got.contains(&Piece::Land(4, 0, 0)) && got.contains(&Piece::Things(0, 0)));
    }
}
