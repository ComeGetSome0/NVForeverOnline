//! People and creatures as the view shows them: the parts a record is made of
//! (`fnv-actor`), put together on their skeleton as it stands idle, in one piece. The rules
//! of putting them together are the game's own drawing's (docs/spec-notes/actors.md §1-§4,
//! §10; `nvf-assets` `actor.rs`).

use super::model::{affine, retexture, shapes, Image, Mesh, Model, Shape, Shapes};
use fnv_actor::facegen::{add_offset, Egm, Egt};
use fnv_actor::mesh::{hidden_for_pipboy, DEFAULT_RIGID_BONE};
use fnv_actor::{ActorForms, Resolver};
use fnv_nif::anim::{sequences, TrackData};
use fnv_nif::file::NifFile;
use fnv_nif::scene::{scene_objects, Decoded};
use fnv_nif::Schema;
use fnv_sim::{FormId, FormStore};
use fnv_vfs::Vfs;
use glam::{Affine3A, Mat3, Quat, Vec3};
use std::collections::{BTreeMap, HashMap};

/// A body and the textures made for it alone.
pub struct Body {
    pub model: Model,
    pub textures: Vec<(String, Image)>,
}

/// What bodies are read from.
pub struct Morgue<'a> {
    pub vfs: &'a Vfs,
    pub nif: &'a Schema,
    pub actors: &'a ActorForms,
    pub forms: &'a FormStore,
}

/// A skeleton: where each bone is as made, and as it stands idle.
#[derive(Default)]
struct Bones {
    by: HashMap<String, usize>,
    made: Vec<Affine3A>,
    stands: Vec<Affine3A>,
}

impl Bones {
    fn at(&self, name: &str) -> Option<usize> {
        self.by.get(&name.to_ascii_lowercase()).copied()
    }
}

fn read(vfs: &Vfs, path: &str) -> Option<Vec<u8>> {
    vfs.read(path)?.ok()
}

/// The first frame of the clip: a part of each bone's transform by its name.
type Stance = HashMap<String, (Option<[f32; 3]>, Option<[f32; 4]>, Option<f32>)>;

fn stance(vfs: &Vfs, nif: &Schema, path: &str) -> Stance {
    let mut out = Stance::new();
    let Some(data) = read(vfs, path) else { return out };
    let Ok(file) = NifFile::parse(&data, Some(nif)) else { return out };
    let dec = Decoded::new(&file, &data, nif);
    let Some(seq) = sequences(&file, &dec).into_iter().next() else { return out };
    for t in &seq.tracks {
        if let (Some(name), TrackData::Transform(x)) = (&t.node_name, &t.data) {
            let at = seq.start_time;
            out.insert(name.to_ascii_lowercase(), (x.translation.sample(at), x.rotation_at(at), x.scale.sample(at).map(|[s]| s)));
        }
    }
    out
}

fn bones(vfs: &Vfs, nif: &Schema, path: &str) -> Option<Bones> {
    let data = read(vfs, path)?;
    let file = NifFile::parse(&data, Some(nif)).ok()?;
    let dec = Decoded::new(&file, &data, nif);
    let folder = path.rsplit_once('\\').map_or("", |f| f.0);
    let idle = stance(vfs, nif, &format!("{folder}\\locomotion\\mtidle.kf"));
    let objects = scene_objects(&file, &dec);
    // Each bone's own transform, as made and as it stands idle; the root is where it is.
    let own: Vec<(Affine3A, Affine3A)> = objects
        .iter()
        .enumerate()
        .map(|(i, o)| {
            if i == 0 {
                return (Affine3A::IDENTITY, Affine3A::IDENTITY);
            }
            let rest = affine(&o.transform);
            let Some((at, turn, size)) = o.name.as_ref().and_then(|n| idle.get(&n.to_ascii_lowercase())) else { return (rest, rest) };
            let turn = turn.map_or(Mat3::from_cols_array(&o.transform.rotation).transpose(), |[w, x, y, z]| Mat3::from_quat(Quat::from_xyzw(x, y, z, w).normalize()));
            let size = size.filter(|s| *s > 0.0).unwrap_or(o.transform.scale);
            (rest, Affine3A::from_mat3_translation(turn * size, Vec3::from(at.unwrap_or(o.transform.translation))))
        })
        .collect();
    // A file may name a bone before the one it hangs from.
    let by_block: HashMap<usize, usize> = objects.iter().enumerate().map(|(i, o)| (o.block, i)).collect();
    let mut out = Bones::default();
    for (i, o) in objects.iter().enumerate() {
        let (mut made, mut stands) = own[i];
        let mut up = o.parent;
        while let Some(p) = up.and_then(|p| by_block.get(&p)) {
            (made, stands) = (own[*p].0 * made, own[*p].1 * stands);
            up = objects[*p].parent;
        }
        out.made.push(made);
        out.stands.push(stands);
        if let Some(name) = o.name.as_ref().filter(|n| !n.is_empty()) {
            out.by.entry(name.to_ascii_lowercase()).or_insert(i);
        }
    }
    (!out.made.is_empty()).then_some(out)
}

/// The skinned `shape` where its bones stand; `None` when the skeleton lacks one that
/// carries a vertex.
fn posed(shape: &Shape, bones: &Bones) -> Option<Mesh> {
    let skin = shape.skin.as_ref()?;
    let to: Vec<Option<Affine3A>> = skin.bones.iter().zip(&skin.inverse).map(|(n, inv)| Some(bones.stands[bones.at(n)?] * *inv)).collect();
    let mut mesh = shape.mesh.clone();
    for (v, shares) in mesh.vertices.iter_mut().zip(&skin.shares) {
        let (mut at, mut normal) = (Vec3::ZERO, Vec3::ZERO);
        for (b, share) in shares.iter().filter(|s| s.1 > 0.0) {
            let t = to.get(*b as usize).copied()??;
            at += t.transform_point3(Vec3::from(v.at)) * *share;
            normal += t.transform_vector3(Vec3::from(v.normal)) * *share;
        }
        (v.at, v.normal) = (at.into(), normal.normalize_or(Vec3::Z).into());
    }
    Some(mesh)
}

/// The bounds of a part's unskinned shapes in the part's own space.
fn bounds(part: &Shapes) -> Option<(Vec3, Vec3)> {
    let (mut low, mut high) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for s in part.shapes.iter().filter(|s| s.skin.is_none() && !s.cap) {
        for v in &s.mesh.vertices {
            let p = (part.root * s.at).transform_point3(Vec3::from(v.at));
            (low, high) = (low.min(p), high.max(p));
        }
    }
    (low.is_finite() && high.is_finite()).then_some((low, high))
}

/// Where a person's unskinned part sits on the bone `b`: the game's own drawing's rules for
/// hats, glasses and heads (`nvf-assets` `rigid_part_frame`, `centre_in_bone_axes`).
fn frame(part: &Shapes, bones: &Bones, b: usize) -> Affine3A {
    let turn = Mat3::from(bones.made[b].matrix3);
    if bones.at(DEFAULT_RIGID_BONE) != Some(b) || !turn.is_finite() || turn.determinant().abs() < 1e-12 {
        return part.root;
    }
    let back = turn.inverse();
    if let Some((low, high)) = bounds(part) {
        let c = (low + high) * 0.5;
        let along = low.z <= 0.0 && high.z >= 0.0 && c.normalize_or_zero().dot((back * Vec3::Z).normalize_or_zero()) >= 0.9;
        if along || c.x > c.z.abs() + 2.0 {
            return part.root;
        }
    }
    let undone = (Mat3::from(part.root.matrix3) - back).to_cols_array().iter().all(|d| d.abs() < 0.02);
    if undone { part.root } else { Affine3A::from_mat3(back) * part.root }
}

fn person_part(part: &Shapes, bones: &Bones, out: &mut Vec<Mesh>) {
    let hangs = part.hangs.as_deref().unwrap_or(DEFAULT_RIGID_BONE);
    let rigid = bones.at(hangs).map(|b| bones.stands[b] * frame(part, bones, b));
    for s in part.shapes.iter().filter(|s| !s.cap) {
        out.extend(match &s.skin {
            Some(_) => posed(s, bones),
            None => rigid.map(|r| s.mesh.clone().moved(&(r * s.at))),
        });
    }
}

/// A creature's unskinned shape hangs from the nearest node above it that the skeleton has.
fn creature_part(part: &Shapes, bones: &Bones, out: &mut Vec<Mesh>) {
    for s in part.shapes.iter().filter(|s| !s.cap) {
        if s.skin.is_some() {
            out.extend(posed(s, bones));
            continue;
        }
        let mut below = s.own;
        let mut at = None;
        for (name, t) in &s.above {
            if let Some(b) = bones.at(name) {
                at = Some(bones.stands[b] * below);
                break;
            }
            below = *t * below;
        }
        let prn = || part.hangs.as_deref().and_then(|p| bones.at(p)).map(|b| bones.stands[b] * part.root * s.at);
        out.push(s.mesh.clone().moved(&at.or_else(prn).unwrap_or(bones.stands[0] * s.at)));
    }
}

impl Morgue<'_> {
    fn part(&self, path: &str) -> Option<Shapes> {
        shapes(&read(self.vfs, path)?, self.nif).ok()
    }

    /// `texture` with `egt`'s tints added as `fgts` weighs them, under a name of its own.
    fn tinted(&self, texture: &str, egt: &str, fgts: &[f64], whose: &str, made: &mut BTreeMap<String, Image>) -> Option<String> {
        let name = format!("{whose}:{texture}:{egt}");
        if !made.contains_key(&name) {
            let egt = Egt::parse(&read(self.vfs, egt)?).ok()?;
            let offset = egt.offset(fgts, &[]);
            let mut image = Image::read(&read(self.vfs, texture)?)?.plain()?;
            for (w, h, rgba) in &mut image.levels {
                add_offset(rgba, *w as usize, *h as usize, &offset, egt.rows, egt.columns);
            }
            made.insert(name.clone(), image);
        }
        Some(name)
    }

    /// The person `base` (an NPC_ or a leveled one) as the reference `reference` picks among
    /// its chances, in its own clothes or in the best of `wear`.
    pub fn person(&self, base: u32, reference: u32, wear: Option<&[FormId]>) -> Result<Body, String> {
        let r = Resolver { actors: self.actors, forms: self.forms };
        let a = r.resolve_wearing(FormId(base), FormId(reference), wear).map_err(|e| e.to_string())?;
        let bones = bones(self.vfs, self.nif, &a.skeleton).ok_or_else(|| format!("no {}", a.skeleton))?;
        let (face, tints) = (a.shape_facegen(true), a.skin_fgts(true));
        let whose = format!("{:08X}", a.npc.0);
        let hair = a.hair_color.map(|c| c.map(|c| 2.0 * f32::from(c) / 255.0));
        let mut made = BTreeMap::new();
        let mut meshes = Vec::new();
        for p in &a.parts {
            let Some(mut part) = self.part(&p.model) else { continue };
            retexture(&mut part, self.actors.part_alt_textures(p, a.female));
            let (is_hair, is_head) = (p.role == "hair", p.role.starts_with("head:"));
            let hidden = if a.hat { "nohat" } else { "hat" };
            part.shapes.retain(|s| !(is_hair && s.name.eq_ignore_ascii_case(hidden)) && !hidden_for_pipboy(&s.name, false));
            let beside = |x: &str| p.model.strip_suffix(".nif").map(|m| format!("{m}.{x}"));
            if let Some((face, egm)) = face.as_ref().filter(|_| is_head || is_hair || p.role == "head_part").zip(beside("egm")).and_then(|(f, e)| Some((f, Egm::parse(&read(self.vfs, &e)?).ok()?))) {
                for s in part.shapes.iter_mut().filter(|s| !s.cap) {
                    let mut at: Vec<[f32; 3]> = s.mesh.vertices.iter().map(|v| v.at).collect();
                    egm.apply(&mut at, &face.fggs, &face.fgga);
                    s.mesh.vertices.iter_mut().zip(at).for_each(|(v, at)| v.at = at);
                }
            }
            let any_skin = part.shapes.iter().any(|s| s.is_skin);
            for s in &mut part.shapes {
                let look = &mut s.mesh.look;
                if let Some(t) = p.texture.as_ref().filter(|_| s.is_skin || !any_skin) {
                    look.texture = Some(t.clone());
                } else if p.role == "armor" && s.is_skin {
                    if let Some(t) = a.worn_skin_texture(look.texture.as_deref()) {
                        look.texture = Some(t.to_string());
                    }
                }
                if is_hair || (p.role == "head_part" && s.is_hair) {
                    look.tint = hair.unwrap_or(look.tint);
                }
                let (Some(fgts), true, Some(t)) = (&tints, s.is_skin, look.texture.clone()) else { continue };
                // The face has its tints beside its model, the rest of the skin the race's.
                let egt = if is_head {
                    beside("egt")
                } else if a.hand_texture.as_deref() == Some(t.as_str()) {
                    a.body_egt.as_deref().and_then(|e| fnv_actor::resolve::hand_egt(e, true))
                } else if a.body_texture.as_deref() == Some(t.as_str()) {
                    a.body_egt.clone()
                } else {
                    None
                };
                if let Some(t) = egt.and_then(|e| self.tinted(&t, &e, fgts, &whose, &mut made)) {
                    look.texture = Some(t);
                }
            }
            person_part(&part, &bones, &mut meshes);
        }
        self.whole(meshes, (a.race_height * a.height) as f32, made)
    }

    /// The creature `base` (a CREA or a leveled one).
    pub fn creature(&self, base: u32, reference: u32) -> Result<Body, String> {
        let r = Resolver { actors: self.actors, forms: self.forms };
        let a = r.resolve_creature(FormId(base), FormId(reference)).map_err(|e| e.to_string())?;
        let bones = bones(self.vfs, self.nif, &a.skeleton).ok_or_else(|| format!("no {}", a.skeleton))?;
        let mut meshes = Vec::new();
        for p in &a.parts {
            if let Some(mut part) = self.part(&p.model) {
                retexture(&mut part, self.actors.part_alt_textures(p, false));
                creature_part(&part, &bones, &mut meshes);
            }
        }
        self.whole(meshes, a.base_scale as f32, BTreeMap::new())
    }

    fn whole(&self, meshes: Vec<Mesh>, size: f32, made: BTreeMap<String, Image>) -> Result<Body, String> {
        let size = if size.is_finite() && size > 0.0 { size } else { 1.0 };
        let grown = Affine3A::from_scale(Vec3::splat(size));
        let model = Model::new(meshes.into_iter().map(|m| m.moved(&grown)).collect()).ok_or("it has no body to show")?;
        let used: std::collections::BTreeSet<String> = model.textures().cloned().collect();
        Ok(Body { textures: made.into_iter().filter(|(k, _)| used.contains(k)).collect(), model })
    }
}
