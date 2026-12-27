//! The game's models and textures as the view draws them: a NIF's shapes with what of their
//! materials a plain picture needs (the diffuse texture, how its alpha is drawn, vertex
//! colours), all in the model's own space; a DDS's levels as the graphics card takes them.

use fnv_dds::{Dds, Format};
use fnv_nif::file::NifFile;
use fnv_nif::scene::{geometry_order, mesh_data, scene_objects, segment_triangles, Decoded, SceneObject, Transform, SHAPE_TYPES};
use fnv_nif::{Schema, Struct, Value};
use fnv_pbr::shape::{is_decal, nif_alpha, refracts, stencil_double_sided, NifAlpha};
use fnv_world::alt_textures::AltTexture;
use glam::{Affine3A, Mat3, Vec3};
use std::collections::HashMap;

/// A corner of a triangle, as it lies in the card's memory.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Vertex {
    pub at: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

/// How a mesh is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    /// The archive path of its texture, or the name of one made here.
    pub texture: Option<String>,
    pub alpha: NifAlpha,
    pub two_sided: bool,
    /// Full bright: lamps, signs, glows.
    pub unlit: bool,
    /// It lies on another surface.
    pub decal: bool,
    /// Ground painted over the ground under it.
    pub paint: bool,
    /// Leaves: each corner is at its leaf's place, and `normal` says how far right and up of
    /// it, as the eye sees it.
    pub card: bool,
    /// Lit the same from both sides.
    pub even: bool,
    pub tint: [f32; 3],
    pub opacity: f32,
}

impl Default for Look {
    fn default() -> Self {
        Look { texture: None, alpha: NifAlpha::Opaque, two_sided: false, unlit: false, decal: false, paint: false, card: false, even: false, tint: [1.0; 3], opacity: 1.0 }
    }
}

impl Look {
    /// Drawn after everything solid, over it.
    pub fn over(&self) -> bool {
        self.opacity < 1.0 || !matches!(self.alpha, NifAlpha::Opaque | NifAlpha::Mask(_))
    }

    /// The pointer stops at it: glass, dust, light and paint are clicked through.
    pub fn solid(&self) -> bool {
        !self.over() && !self.paint
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Mesh {
    pub look: Look,
    pub vertices: Vec<Vertex>,
    pub triangles: Vec<[u32; 3]>,
    /// Of a block of the distant land's objects: how many triangles each of its cells has, in
    /// their order.
    pub cells: Vec<u32>,
}

/// A thing in one piece, in its own space.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub meshes: Vec<Mesh>,
    pub low: Vec3,
    pub high: Vec3,
}

impl Model {
    /// `None`: there is nothing to see in it.
    pub fn new(meshes: Vec<Mesh>) -> Option<Model> {
        let meshes: Vec<Mesh> = meshes.into_iter().filter(|m| !m.triangles.is_empty()).collect();
        let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for (card, v) in meshes.iter().flat_map(|m| m.vertices.iter().map(|v| (m.look.card, v))) {
            let p = Vec3::from(v.at);
            let wide = if card { Vec3::splat(v.normal[0].abs().max(v.normal[1].abs())) } else { Vec3::ZERO };
            if p.is_finite() {
                (low, high) = (low.min(p - wide), high.max(p + wide));
            }
        }
        (low.x <= high.x).then_some(Model { meshes, low, high })
    }

    /// The ball around it.
    pub fn ball(&self) -> (Vec3, f32) {
        ((self.low + self.high) * 0.5, (self.high - self.low).length() * 0.5)
    }

    pub fn textures(&self) -> impl Iterator<Item = &String> {
        self.meshes.iter().filter_map(|m| m.look.texture.as_ref())
    }
}

/// A node's or a shape's transform; the file has its matrix by rows.
pub fn affine(t: &Transform) -> Affine3A {
    let m = Mat3::from_cols_array(&t.rotation).transpose();
    Affine3A::from_mat3_translation(m * t.scale, Vec3::from_array(t.translation))
}

/// The bones of a skinned shape and, for each vertex, up to four of them with their shares.
#[derive(Debug, Clone, Default)]
pub struct Skin {
    pub bones: Vec<String>,
    pub inverse: Vec<Affine3A>,
    pub shares: Vec<[(u16, f32); 4]>,
}

/// One shape of a file, before it is put anywhere.
#[derive(Debug, Clone)]
pub struct Shape {
    pub name: String,
    /// Its place among the file's shapes, as records count them.
    pub order: usize,
    /// Its transform under the file's root node.
    pub at: Affine3A,
    /// Its own transform, and the nodes above it below the root, the nearest first.
    pub own: Affine3A,
    pub above: Vec<(String, Affine3A)>,
    pub mesh: Mesh,
    pub skin: Option<Skin>,
    /// Its shader is the one of skin, or of hair.
    pub is_skin: bool,
    pub is_hair: bool,
    /// The inside of a cut limb: an intact body does not show it.
    pub cap: bool,
}

pub struct Shapes {
    /// The root node's own transform.
    pub root: Affine3A,
    pub shapes: Vec<Shape>,
    /// `Prn` of the root: the bone an unskinned part hangs from.
    pub hangs: Option<String>,
}

#[derive(Default)]
struct Props {
    look: Look,
    textures: Vec<String>,
    /// The unlit shader named the texture itself.
    named: bool,
    vertex_alpha: bool,
    skin: bool,
    hair: bool,
    refracts: bool,
}

fn property(file: &NifFile, dec: &Decoded, r: i32, p: &mut Props) {
    let Some(s) = dec.get(r) else { return };
    let kind = file.blocks[r as usize].type_name.as_str();
    if let Some(set) = s.block_ref("texture_set").and_then(|t| dec.get(t)) {
        p.textures = match set.get("textures") {
            Some(Value::List(l)) => l.iter().map(|v| if let Value::Str { text: Some(t), .. } = v { t.clone() } else { String::new() }).collect(),
            _ => Vec::new(),
        };
    }
    let unlit = kind == "BSShaderNoLightingProperty";
    if dec.is_a(r as usize, "BSShaderProperty") {
        let flags = s.int("shader_flags").unwrap_or(0);
        // nif.xml's names [documented]: 3 Vertex_Alpha, 19 Dynamic_Alpha; which shapes take
        // it: docs/spec-notes/nif.md §6 "Vertex colours".
        p.vertex_alpha = flags & (1 << 3) != 0 || (unlit && flags & (1 << 19) != 0);
        p.skin = fnv_pbr::shape::skin_shader(s.int("shader_type"));
        p.hair = fnv_pbr::shape::hair_flag(flags);
        p.look.decal = is_decal(flags);
        p.refracts = refracts(flags);
    }
    match kind {
        "BSShaderNoLightingProperty" => {
            p.look.unlit = true;
            if let Some(f) = s.text("file_name") {
                p.textures = vec![f.to_string()];
                p.named = !f.is_empty();
            }
        }
        // The game's grass names its texture so (docs/spec-notes/grass.md §2).
        "TallGrassShaderProperty" => p.textures = s.text("file_name").map(str::to_string).into_iter().collect(),
        "NiTexturingProperty" if !p.named => {
            if let Some(f) = s.strukt("base_texture").and_then(|b| b.block_ref("source")).and_then(|r| dec.get(r)).and_then(|t| t.text("file_name")) {
                p.textures = vec![f.to_string()];
            }
        }
        "NiAlphaProperty" => p.look.alpha = nif_alpha(s.int("flags").unwrap_or(0), s.int("threshold").unwrap_or(128)),
        "NiMaterialProperty" => p.look.opacity = s.float("alpha").filter(|a| a.is_finite()).unwrap_or(1.0).clamp(0.0, 1.0),
        "NiStencilProperty" => {
            // Its draw mode, or bits 10-11 of its flags in the game's files [documented: nif.xml].
            let mode = s.int("draw_mode").or_else(|| s.int("flags").map(|f| (f >> 10) & 3)).unwrap_or(0);
            p.look.two_sided = stencil_double_sided(mode);
        }
        _ => {}
    }
}

/// The skin's bones, their inverse bind transforms and each vertex's shares (the four
/// biggest).
fn skin(dec: &Decoded, shape: &Struct, vertices: usize) -> Option<Skin> {
    let si = shape.block_ref("skin_instance").and_then(|r| dec.get(r))?;
    let bones: Vec<String> = si.refs("bones")?.iter().map(|&b| dec.get(b).and_then(|b| b.text("name")).unwrap_or_default().to_string()).collect();
    let list = si.block_ref("data").and_then(|r| dec.get(r))?.list("bone_list")?;
    let mut out = Skin { bones, shares: vec![[(0, 0.0); 4]; vertices], ..Default::default() };
    let mut any = false;
    for (b, bone) in list.iter().enumerate() {
        let Value::Struct(bone) = bone else { return None };
        out.inverse.push(affine(&Transform::from_struct(bone.strukt("skin_transform")?)?));
        for w in bone.list("vertex_weights").unwrap_or_default() {
            let Value::Struct(w) = w else { continue };
            let (Some(i), Some(share)) = (w.int("index"), w.float("weight")) else { continue };
            let Some(four) = usize::try_from(i).ok().and_then(|i| out.shares.get_mut(i)) else { continue };
            let least = four.iter_mut().min_by(|x, y| x.1.total_cmp(&y.1)).expect("four of them");
            if share > least.1 {
                *least = (b as u16, share);
                any = true;
            }
        }
    }
    for four in &mut out.shares {
        let sum: f32 = four.iter().map(|x| x.1).sum();
        if sum > 0.0 {
            four.iter_mut().for_each(|x| x.1 /= sum);
        } else {
            four[0].1 = 1.0;
        }
    }
    (any && out.inverse.len() == out.bones.len()).then_some(out)
}

/// The triangles of the partitions that show only once a limb is off, as sorted corners
/// (docs/spec-notes/dismemberment.md §2.5: a partition of the parts 100-299 without the
/// flag "editor visible"), and whether the shape has no others.
fn cut(dec: &Decoded, shape: &Struct) -> (Vec<[u32; 3]>, bool) {
    let none = (Vec::new(), false);
    let Some(si) = shape.block_ref("skin_instance").and_then(|r| dec.get(r)) else { return none };
    let Some(parts) = si.list("partitions").filter(|p| !p.is_empty()) else { return none };
    let hidden: Vec<bool> = parts.iter().map(|p| matches!(p, Value::Struct(p) if p.int("part_flag").unwrap_or(1) & 1 == 0)).collect();
    if hidden.iter().all(|h| *h) {
        return (Vec::new(), true);
    }
    let Some(lists) = si.block_ref("skin_partition").and_then(|r| dec.get(r)).and_then(|p| p.list("partitions")).filter(|l| l.len() == parts.len()) else { return none };
    let ints = |v: Option<&Value>| -> Vec<i64> {
        match v {
            Some(Value::IntList(l)) => l.clone(),
            Some(Value::List(l)) => l.iter().filter_map(Value::as_int).collect(),
            _ => Vec::new(),
        }
    };
    let mut out = Vec::new();
    for ((p, list), hidden) in parts.iter().zip(lists).zip(hidden) {
        let (Value::Struct(p), Value::Struct(list)) = (p, list) else { continue };
        if !hidden || !(100..300).contains(&p.int("body_part").unwrap_or(0)) {
            continue;
        }
        let map = ints(list.get("vertex_map"));
        let mut add = |t: [i64; 3]| {
            let of = |i: i64| usize::try_from(i).ok().and_then(|i| if map.is_empty() { Some(i as u32) } else { map.get(i).map(|v| *v as u32) });
            if let [Some(a), Some(b), Some(c)] = t.map(of) {
                out.push(sorted([a, b, c]));
            }
        };
        ints(list.get("triangles")).as_chunks::<3>().0.iter().for_each(|t| add(*t));
        if let Some(Value::List(strips)) = list.get("strips") {
            for strip in strips {
                ints(Some(strip)).windows(3).for_each(|w| add([w[0], w[1], w[2]]));
            }
        }
    }
    (out, false)
}

fn sorted(mut t: [u32; 3]) -> [u32; 3] {
    t.sort_unstable();
    t
}

/// Nodes the game keeps for its own editor (docs/spec-notes/nif.md).
fn is_marker(name: Option<&str>) -> bool {
    name.is_some_and(|n| n.len() >= 12 && n.is_char_boundary(12) && n[..12].eq_ignore_ascii_case("editormarker"))
}

/// The shapes of the file `data` that are to be seen.
pub fn shapes(data: &[u8], schema: &Schema) -> Result<Shapes, String> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| e.to_string())?;
    let dec = Decoded::new(&file, data, schema);
    let objects = scene_objects(&file, &dec);
    let by: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let order = geometry_order(&objects);
    let hides = |o: &SceneObject| is_marker(o.name.as_deref()) || dec.blocks[o.block].as_ref().is_ok_and(|s| s.int("flags").unwrap_or(0) & 1 != 0);
    let mut out = Shapes { root: objects.first().map_or(Affine3A::IDENTITY, |o| affine(&o.transform)), shapes: Vec::new(), hangs: fnv_actor::mesh::analyse(&file, &dec).prn };
    let root = objects.first().map(|o| o.block);
    for o in objects.iter().filter(|o| SHAPE_TYPES.contains(&o.type_name.as_str())) {
        // From the shape up to the root.
        let mut chain = vec![o];
        while let Some(p) = chain.last().and_then(|o| o.parent).and_then(|p| by.get(&p)).filter(|_| chain.len() < 512) {
            chain.push(p);
        }
        if chain.iter().any(|o| hides(o)) {
            continue;
        }
        let Ok(s) = &dec.blocks[o.block] else { continue };
        let Some(d) = s.block_ref("data").and_then(|r| dec.get(r)) else { continue };
        let mut p = Props::default();
        for r in chain.iter().rev().filter_map(|o| dec.blocks[o.block].as_ref().ok()?.refs("properties")).flatten() {
            property(&file, &dec, *r, &mut p);
        }
        if p.refracts {
            continue;
        }
        p.look.texture = p.textures.first().filter(|t| !t.trim().is_empty()).map(|t| fnv_vfs::texture_path(t));
        let m = mesh_data(d);
        let n = m.positions.len();
        let (hidden, cap) = cut(&dec, s);
        let clean = |c: f32| if c.is_finite() { (c.clamp(0.0, 1.0) * 255.0) as u8 } else { 255 };
        let vertices = (0..n)
            .map(|i| {
                let [r, g, b, a] = m.colors.get(i).copied().unwrap_or([1.0; 4]);
                Vertex {
                    at: m.positions[i],
                    normal: m.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]),
                    uv: m.uv_sets.first().and_then(|u| u.get(i)).copied().unwrap_or_default(),
                    color: [clean(r), clean(g), clean(b), if p.vertex_alpha { clean(a) } else { 255 }],
                }
            })
            .collect();
        let hidden: std::collections::HashSet<[u32; 3]> = hidden.into_iter().collect();
        let cells = segment_triangles(s, m.triangles.len()).filter(|_| hidden.is_empty()).map(|c| c.iter().map(|r| r.len() as u32).collect()).unwrap_or_default();
        let triangles = m.triangles.into_iter().filter(|t| t.iter().all(|i| (*i as usize) < n) && !hidden.contains(&sorted(*t))).collect();
        let above: Vec<(String, Affine3A)> = chain[1..].iter().filter(|o| Some(o.block) != root).map(|o| (o.name.clone().unwrap_or_default(), affine(&o.transform))).collect();
        let own = affine(&o.transform);
        out.shapes.push(Shape {
            name: o.name.clone().unwrap_or_default(),
            order: order.get(&o.block).copied().unwrap_or(usize::MAX),
            at: above.iter().fold(own, |at, (_, t)| *t * at),
            own,
            above,
            skin: skin(&dec, s, n),
            mesh: Mesh { look: p.look, vertices, triangles, cells },
            is_skin: p.skin,
            is_hair: p.hair,
            cap,
        });
    }
    Ok(out)
}

/// Put `shapes`' textures in place as a record's alternate textures say.
pub fn retexture(shapes: &mut Shapes, alt: &[AltTexture]) {
    let rows: Vec<(String, usize)> = shapes.shapes.iter().map(|s| (s.name.clone(), s.order)).collect();
    let rows: Vec<(Option<&str>, usize)> = rows.iter().map(|(n, o)| (Some(n.as_str()), *o)).collect();
    for a in alt {
        let Some(t) = a.textures[0].as_deref().filter(|t| !t.is_empty()) else { continue };
        for i in fnv_world::alt_textures::targets(a, &rows) {
            shapes.shapes[i].mesh.look.texture = Some(fnv_vfs::texture_path(t));
        }
    }
}

impl Mesh {
    /// Move it by `t`.
    pub fn moved(mut self, t: &Affine3A) -> Mesh {
        let turn = Mat3::from(t.matrix3);
        for v in &mut self.vertices {
            v.at = t.transform_point3(Vec3::from(v.at)).into();
            v.normal = (turn * Vec3::from(v.normal)).normalize_or(Vec3::Z).into();
        }
        self
    }
}

impl Mesh {
    /// Move it by `t`, its light left as it is.
    pub fn moved_flat(mut self, t: &Affine3A) -> Mesh {
        self.vertices.iter_mut().for_each(|v| v.at = t.transform_point3(Vec3::from(v.at)).into());
        self
    }
}

/// The whole of a file as one thing standing still.
pub fn still(shapes: Shapes) -> Option<Model> {
    let root = shapes.root;
    Model::new(shapes.shapes.into_iter().filter(|s| !s.cap).map(|s| s.mesh.moved(&(root * s.at))).collect())
}

/// A texture for the card.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// `None`: four bytes a texel; else its blocks as the file has them.
    pub blocks: Option<Format>,
    /// Width, height and bytes of each level, the biggest first.
    pub levels: Vec<(u32, u32, Vec<u8>)>,
}

/// The biggest side kept: the levels above are left out, so that a town fits any card.
const SIDE: u32 = 512;

impl Image {
    pub fn read(data: &[u8]) -> Option<Image> {
        let dds = Dds::parse(data).ok()?;
        let faces = dds.levels.first()?;
        let all = (0..faces.len() as u32).map(|i| (dds.header.level_dims(i), faces[i as usize]));
        // Any one will do when none is small enough.
        let skip = all.clone().take_while(|((w, h), _)| *w.max(h) > SIDE).count().min(faces.len() - 1);
        let blocks = Some(dds.format).filter(|f| matches!(f, Format::Dxt1 | Format::Dxt3 | Format::Dxt5));
        let levels: Vec<(u32, u32, Vec<u8>)> = all
            .skip(skip)
            .map_while(|((w, h), b)| {
                Some((w, h, match blocks {
                    Some(_) => b.to_vec(),
                    None => plain(dds.format, w, h, b)?,
                }))
            })
            .collect();
        (!levels.is_empty()).then_some(Image { blocks, levels })
    }

    /// The same with four bytes a texel.
    pub fn plain(&self) -> Option<Image> {
        let Some(f) = self.blocks else { return Some(self.clone()) };
        let levels = self.levels.iter().map(|(w, h, b)| Some((*w, *h, plain(f, *w, *h, b)?))).collect::<Option<_>>()?;
        Some(Image { blocks: None, levels })
    }

    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.2.len()).sum()
    }
}

fn plain(f: Format, w: u32, h: u32, b: &[u8]) -> Option<Vec<u8>> {
    fnv_dds::to_rgba8(f, b).or_else(|| fnv_dds::decode_blocks(f, w, h, b)).filter(|p| p.len() == w as usize * h as usize * 4)
}
