//! The reader of the world: a thread that has the game's plugins and archives open and
//! hands the view the cells around the camera, the nearest first: their ground, what stands
//! on it, and the models and textures of it all, each once. It alone knows what the view
//! holds: it says what to take in and what to drop.

use super::body::{Body, Morgue};
use super::far::{self, Piece};
use super::gl::Stood;
use super::model::{retexture, shapes, still, Image, Look, Mesh, Model, Vertex};
use fnv_actor::ActorForms;
use fnv_esm::loadorder::{after_masters, drop_unloadable, LoadOrder};
use fnv_esm::plugin::Plugin;
use fnv_esm::schema::Schema;
use fnv_pbr::shape::NifAlpha;
use fnv_sim::FormStore;
use fnv_vfs::Vfs;
use fnv_world::grass;
use fnv_world::index::{Cell, WorldIndex, Worldspace};
use fnv_world::land::{land_texture, load_land, LandParts, DEFAULT_DIFFUSE, QUAD_SIDE, SIDE, SPACING};
use fnv_world::land_surface::{grid_height_at, grid_triangles};
use fnv_world::placed::{archive_path, base_object, placement, tree_billboard, tree_record, Placement};
use fnv_world::{cell_of, CELL_SIZE};
use glam::{Affine3A, Mat3, Quat, Vec2, Vec3};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::Arc;

/// Where the game is read from.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub data: PathBuf,
    pub mods: Option<PathBuf>,
    pub plugins: Vec<PathBuf>,
    /// The size and the time of each: another version of one is another world.
    pub stamp: Vec<Option<(u64, Option<std::time::SystemTime>)>>,
}

/// A square of the outdoors; an interior is all in one.
pub type Square = (i32, i32);

/// What a place of the list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// A mark of the player's map.
    Marker,
    /// A named cell of the outdoors.
    Outdoors,
    Interior,
    World,
}

/// A place of the game to go to.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub kind: Kind,
    /// The Editor ID a point says it by: the interior's, or the worldspace's.
    pub cell: String,
    /// As players see it.
    pub name: String,
    /// The Editor ID of a named outdoor cell.
    pub edid: String,
    /// Outdoors: a spot in it, its height unknown for a cell.
    pub at: Option<[f32; 3]>,
}

pub enum Ask {
    /// The middle of the place: answered by [`Tell::Start`].
    Open(Place),
    /// The camera is here: bring what is around it, `reach` squares each way, the grass near
    /// it and the land far off where they are wanted.
    Go { cell: String, at: [f32; 2], reach: i32, grass: bool, far: bool },
    /// The body of an NPC of the author's: like the one with this Editor ID, in the clothes
    /// of these; none: in its own.
    Body { edid: String, wear: Vec<String> },
    /// The model of a base by its Editor ID ([`own_thing`]), which stays.
    Thing(String),
    /// The model of the container with this Editor ID.
    Chest(String),
    /// Where the reference stands: answered by [`Tell::Where`].
    Where(String),
}

/// A thing standing in the world.
#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    pub model: String,
    pub at: Affine3A,
    pub reference: u32,
    /// The plugin it is of: its number begins with that one's place in the load order here.
    pub plugin: String,
    /// The reference's own Editor ID.
    pub name: Option<String>,
    /// The Editor ID of what it is, and its kind (`CONT`, `TERM`...).
    pub what: String,
    pub sig: [u8; 4],
    /// A person or a creature.
    pub alive: bool,
}

pub enum Tell {
    /// What the reader is doing before it is ready.
    Stage(&'static str, &'static str),
    /// It can go no further.
    Failed(String),
    Ready(Vec<Place>),
    Start { cell: String, at: [f32; 3], yaw: f32 },
    /// Everything held is dropped: the camera is in another place.
    Clear,
    Ground(Square, Vec3, Option<Arc<Model>>),
    Things(Square, Vec<Thing>),
    DropGround(Square),
    DropThings(Square),
    Model(String, Option<Arc<Model>>),
    DropModel(String),
    Texture(String, Option<Image>),
    DropTexture(String),
    /// The body of an NPC of the author's by its name ([`own_body`]), or a container
    /// ([`own_chest`]), which is the model's too, and why there is none.
    Body(String, Option<String>),
    Grass(Square, Vec<(String, Vec<Stood>)>),
    DropGrass(Square),
    /// A piece of the land far off, by its name; `None`: there is none of it.
    Far(Piece, Option<Arc<Model>>),
    DropFar(Piece),
    /// Where a reference named by its Editor ID or its number stands.
    Where(String, Option<(String, [f32; 3])>),
    /// How many models are still to come.
    Left(usize),
}

/// The name an author's NPC's body goes by.
pub fn own_body(edid: &str, wear: &[String]) -> String {
    format!("own:{}:{}", edid, wear.join(",")).to_ascii_lowercase()
}

/// The name of the model of a base that an author has something stand as.
pub fn own_thing(edid: &str) -> String {
    format!("thing:{edid}").to_ascii_lowercase()
}

/// The name the model of an author's container goes by.
pub fn own_chest(edid: &str) -> String {
    format!("chest:{edid}").to_ascii_lowercase()
}

/// Ground is brought this many squares further than what stands on it.
const FURTHER: i32 = 2;
/// Grass is brought so many squares around the camera's own; it is seen no further than
/// [`super::GRASS_SEEN`].
const GRASS: i32 = 1;
/// Models made at a time: between them the reader listens.
const HANDFUL: usize = 24;

/// How to make a model.
#[derive(Clone)]
enum Make {
    Nif { path: String, base: u32 },
    Tree(u32),
    Grass(String),
    Alive { base: u32, reference: u32, creature: bool },
}

/// What of the view's a square holds.
#[derive(Default)]
struct Held {
    ground: Option<Vec<String>>,
    things: Option<Vec<String>>,
    grass: Option<Vec<String>>,
}

#[derive(Default)]
struct Shelf {
    /// By name: how many hold it, and its textures once it is made.
    models: HashMap<String, (usize, Option<Vec<String>>)>,
    textures: HashMap<String, usize>,
}

pub(super) struct Reader<'a> {
    pub(super) lo: &'a LoadOrder<'a>,
    schema: &'a Schema,
    pub(super) index: &'a WorldIndex,
    pub(super) vfs: &'a Vfs,
    pub(super) nif: &'a fnv_nif::Schema,
    morgue: Morgue<'a>,
    /// The persistent references of a worldspace by the square they stand in.
    persistent: HashMap<u32, HashMap<Square, Vec<u32>>>,
    pub(super) tell: &'a dyn Fn(Tell),
    shelf: Shelf,
    pub(super) here: Option<Here>,
    squares: HashMap<Square, Held>,
    to_make: VecDeque<(String, Make)>,
    alive: VecDeque<(String, Make)>,
    pub(super) far: far::Far,
    /// The references that have an Editor ID, once one was asked for.
    named: Option<HashMap<String, u32>>,
}

/// What a model is made from, for many hands at once.
struct Game<'a> {
    lo: &'a LoadOrder<'a>,
    schema: &'a Schema,
    vfs: &'a Vfs,
    nif: &'a fnv_nif::Schema,
}

impl Game<'_> {
    fn still(&self, m: &Make) -> Option<Model> {
        match m {
            Make::Nif { path, base } => {
                let mut s = shapes(&self.vfs.read(path)?.ok()?, self.nif).ok()?;
                let alt = base_object(self.lo, self.schema, *base).map(|b| b.world_alt_textures).unwrap_or_default();
                retexture(&mut s, &alt);
                still(s)
            }
            Make::Tree(base) => super::tree::grown(self.vfs, &tree_record(self.lo, self.schema, *base)?).or_else(|| {
                let ([w, h], texture) = tree_billboard(self.lo, self.schema, *base)?;
                crossed(w, h, texture)
            }),
            Make::Grass(path) => {
                let mut s = shapes(&self.vfs.read(path)?.ok()?, self.nif).ok()?;
                for m in &mut s.shapes {
                    // Lit as the ground it stands on.
                    // Its plants share one picture, and a tip a little past the picture's edge
                    // would show the feet of another (the game clamps, `nvforever::grass`).
                    for v in &mut m.mesh.vertices {
                        v.normal = [0.0, 0.0, 1.0];
                        v.uv = v.uv.map(|x| x.clamp(0.0, 1.0));
                    }
                    (m.mesh.look.two_sided, m.mesh.look.even) = (true, true);
                    if !matches!(m.mesh.look.alpha, NifAlpha::Mask(_)) {
                        m.mesh.look.alpha = NifAlpha::Mask(0.5);
                    }
                }
                let root = s.root;
                Model::new(s.shapes.into_iter().map(|s| s.mesh.moved_flat(&(root * s.at))).collect())
            }
            Make::Alive { .. } => None,
        }
    }
}

/// What of a square is brought at a time.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Part {
    Ground,
    Things,
    Grass,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Here {
    /// The interior, or the worldspace.
    pub(super) form: u32,
    pub(super) inside: bool,
    pub(super) at: Vec2,
    pub(super) reach: i32,
    pub(super) grass: bool,
    pub(super) far: bool,
}

fn esm_schema() -> Result<Schema, String> {
    let mut s = Schema::default();
    macro_rules! files {
        ($($name:literal),*) => { [$(($name, include_str!(concat!("../../../../schemas/fnv/", $name, ".json")))),*] };
    }
    for (name, text) in files!["ai", "audio", "combat", "common", "effects", "gameplay", "objects", "placed", "sky", "world"] {
        s.merge_str(text, name).map_err(|e| e.to_string())?;
    }
    s.validate().map_err(|e| e.to_string())?;
    Ok(s)
}

pub fn nif_schema() -> Result<fnv_nif::Schema, String> {
    macro_rules! files {
        ($($name:literal),*) => { [$(($name, include_str!(concat!("../../../../schemas/nif/", $name, ".json")))),*] };
    }
    fnv_nif::Schema::from_strs(files!["anim", "core", "havok", "particles", "scene"]).map_err(|e| e.to_string())
}

/// Read the game and answer `asks` until their other end is gone.
pub fn run(source: &Source, asks: &Receiver<Ask>, tells: &Sender<Tell>, wake: &dyn Fn()) {
    let tell = |t: Tell| {
        let _ = tells.send(t);
        wake();
    };
    if let Err(e) = read(source, asks, &tell) {
        tell(Tell::Failed(e));
    }
}

fn read(source: &Source, asks: &Receiver<Ask>, tell: &dyn Fn(Tell)) -> Result<(), String> {
    tell(Tell::Stage("reading the plugins", "читаю плагины"));
    let mut plugins = Vec::new();
    for p in &source.plugins {
        // A mod's is read whole: a file held open could not be written over by the next one
        // the server sends (Windows).
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let read = if p.starts_with(&source.data) { Plugin::open(p).map_err(|e| e.to_string()) } else { std::fs::read(p).map_err(|e| e.to_string()).and_then(|d| Plugin::parse(&d, name).map_err(|e| e.to_string())) };
        plugins.push(read.map_err(|e| format!("{}: {e}", p.display()))?);
    }
    let (plugins, _) = drop_unloadable(plugins);
    let (plugins, _) = after_masters(plugins);
    if plugins.is_empty() {
        return Err(format!("no plugins in {}", source.data.display()));
    }
    let names: Vec<String> = plugins.iter().map(|p| p.name.clone()).collect();
    let (schema, nif) = (esm_schema()?, nif_schema()?);
    let lo = LoadOrder::new(&plugins).map_err(|e| e.to_string())?;
    let vfs = Vfs::open_for_plugins_in(&source.data, source.mods.as_deref(), &names).map_err(|e| e.to_string())?;
    tell(Tell::Stage("listing the cells", "собираю список cells"));
    let index = WorldIndex::build(&lo, &schema);
    tell(Tell::Stage("reading people and creatures", "читаю NPC и существ"));
    let actors = ActorForms::build(&lo, &schema);
    let forms = FormStore::build(&lo, &schema);
    let mut r = Reader {
        lo: &lo,
        schema: &schema,
        index: &index,
        vfs: &vfs,
        nif: &nif,
        morgue: Morgue { vfs: &vfs, nif: &nif, actors: &actors, forms: &forms },
        persistent: HashMap::new(),
        tell,
        shelf: Shelf::default(),
        here: None,
        squares: HashMap::new(),
        to_make: VecDeque::new(),
        alive: VecDeque::new(),
        far: far::Far::default(),
        named: None,
    };
    tell(Tell::Ready(r.places()));
    loop {
        // Everything asked by now, or the next thing asked when there is nothing to do.
        let mut next = if r.busy() { asks.try_recv() } else { asks.recv().map_err(|_| TryRecvError::Disconnected) };
        loop {
            match next {
                Ok(a) => r.asked(a),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
            next = asks.try_recv();
        }
        r.step();
    }
}

fn text_of(fields: &fnv_world::fields::Fields, sig: &[u8; 4]) -> Option<String> {
    let data = &fields.raw(sig)?.data;
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    Some(fnv_util::text::decode(&data[..end])).filter(|t| !t.trim().is_empty())
}

/// The mark of the player's map [documented: xEdit's hardcoded forms, MapMarker].
const MAP_MARKER: u32 = 0x10;

/// Models that are only for the game's own editor (`script_draw::is_marker`).
fn is_marker(path: &str) -> bool {
    path.rsplit('\\').next().unwrap_or(path).starts_with("marker") || path.contains("\\markers\\")
}

impl Reader<'_> {
    fn placement(&self, reference: u32) -> Option<Placement> {
        placement(self.lo, self.schema, reference)
    }

    /// Everywhere there is to go, by name.
    fn places(&mut self) -> Vec<Place> {
        let mut out = Vec::new();
        for w in self.index.worldspaces.values() {
            let Some(cell) = w.edid.clone() else { continue };
            let name = w.name.clone().unwrap_or_default();
            let squares = w.grid.len().max(1) as f32;
            let middle = w.grid.keys().fold(Vec2::ZERO, |m, (x, y)| m + Vec2::new(*x as f32, *y as f32)) / squares;
            let at = (middle + 0.5) * CELL_SIZE;
            out.push(Place { kind: Kind::World, cell: cell.clone(), name, edid: String::new(), at: Some([at.x, at.y, f32::NAN]) });
            for r in w.persistent_cell.and_then(|c| self.index.cells.get(&c)).into_iter().flat_map(|c| &c.refs) {
                let Some((pi, record)) = fnv_world::fields::winner(self.lo, *r) else { continue };
                let Ok(f) = fnv_world::fields::Fields::new(record, pi, self.schema) else { continue };
                if f.formid(b"NAME", self.lo) != Some(MAP_MARKER) {
                    continue;
                }
                let (Some(name), Some(p)) = (text_of(&f, b"FULL"), self.placement(*r)) else { continue };
                out.push(Place { kind: Kind::Marker, cell: cell.clone(), name, edid: String::new(), at: Some(p.position) });
            }
        }
        for c in self.index.cells.values() {
            let Some(edid) = c.edid.clone().filter(|e| !e.is_empty()) else { continue };
            let name = c.name.clone().unwrap_or_default();
            if c.is_interior() {
                out.push(Place { kind: Kind::Interior, cell: edid, name, edid: String::new(), at: None });
            } else if let (Some((x, y)), Some(cell)) = (c.grid, c.world.and_then(|w| self.index.worldspaces.get(&w)?.edid.clone())) {
                let at = [(x as f32 + 0.5) * CELL_SIZE, (y as f32 + 0.5) * CELL_SIZE, f32::NAN];
                out.push(Place { kind: Kind::Outdoors, cell, name, edid, at: Some(at) });
            }
        }
        out.sort_by_cached_key(|p| (p.kind, p.name.is_empty(), p.name.to_lowercase(), p.edid.to_lowercase(), p.cell.to_lowercase()));
        out
    }

    /// The interior or the worldspace of the Editor ID.
    fn find(&self, cell: &str) -> Option<(u32, bool)> {
        let same = |e: &Option<String>| e.as_ref().is_some_and(|e| e.eq_ignore_ascii_case(cell));
        self.index.worldspaces.values().find(|w| same(&w.edid)).map(|w| (w.form_id, false)).or_else(|| self.index.cells.values().find(|c| c.is_interior() && same(&c.edid)).map(|c| (c.form_id, true)))
    }

    fn asked(&mut self, a: Ask) {
        match a {
            Ask::Open(p) => {
                if let Some((at, yaw)) = self.start(&p) {
                    (self.tell)(Tell::Start { cell: p.cell, at, yaw });
                }
            }
            Ask::Go { cell, at, reach, grass, far } => {
                let Some((form, inside)) = self.find(&cell) else { return };
                if self.here.is_none_or(|h| h.form != form) {
                    self.clear();
                }
                self.here = Some(Here { form, inside, at: at.into(), reach, grass, far });
                self.drop_far();
                self.look_far();
            }
            Ask::Thing(edid) => {
                let base = self.morgue.forms.by_edid(&edid).map(|f| f.0).or_else(|| self.still(&edid));
                if let Some((base, path)) = base.and_then(|b| Some((b, base_object(self.lo, self.schema, b)?.world_model_path()?))) {
                    self.hold_model(&own_thing(&edid), Make::Nif { path, base });
                }
            }
            Ask::Where(name) => {
                let at = self.stands(&name);
                (self.tell)(Tell::Where(name, at));
            }
            Ask::Body { edid, wear } => {
                let name = own_body(&edid, &wear);
                if self.shelf.models.contains_key(&name) {
                    return;
                }
                let by = |e: &String| self.morgue.actors.by_edid(e);
                let worn: Vec<_> = wear.iter().filter_map(by).filter(|f| self.morgue.actors.armors.contains_key(f)).collect();
                let made = by(&edid).ok_or_else(|| format!("no {edid}")).and_then(|f| {
                    let worn = (!wear.is_empty()).then_some(worn.as_slice());
                    self.morgue.person(f.0, 0, worn).or_else(|e| self.morgue.creature(f.0, 0).map_err(|_| e))
                });
                self.shelf.models.insert(name.clone(), (1, None));
                let why = made.as_ref().err().cloned();
                self.made(name.clone(), made.ok().map(|b| (b.model, b.textures)));
                (self.tell)(Tell::Body(name, why));
            }
            Ask::Chest(edid) => {
                let name = own_chest(&edid);
                if self.shelf.models.contains_key(&name) {
                    return;
                }
                let base = self.morgue.forms.by_edid(&edid).map(|f| f.0);
                let path = base.and_then(|b| base_object(self.lo, self.schema, b)).ok_or_else(|| format!("no {edid}")).and_then(|o| o.world_model_path().ok_or_else(|| format!("{edid} has no model")));
                let why = path.as_ref().err().cloned();
                if let (Ok(path), Some(base)) = (path, base) {
                    // Held for good: the author may turn back to it.
                    self.hold_model(&name, Make::Nif { path, base });
                }
                (self.tell)(Tell::Body(name, why));
            }
        }
    }

    /// Where to stand on coming to `p`: beside the way in, or on the ground.
    fn start(&self, p: &Place) -> Option<([f32; 3], f32)> {
        let (form, inside) = self.find(&p.cell)?;
        if !inside {
            let [x, y, z] = p.at?;
            let z = if z.is_finite() { z } else { self.ground(form, x, y).unwrap_or(0.0) };
            return Some(([x, y, z], 0.0));
        }
        let refs = &self.index.cells.get(&form)?.refs;
        for r in refs {
            // The door's other side says where one stands on coming through it.
            let Some(out) = fnv_world::teleport::door_xtel(self.lo, self.schema, *r) else { continue };
            if let Some(back) = fnv_world::teleport::door_xtel(self.lo, self.schema, out.door) {
                return Some((back.pos, back.rot[2].to_degrees()));
            }
        }
        let all: Vec<Vec3> = refs.iter().filter_map(|r| self.placement(*r)).map(|p| p.position.into()).collect();
        Some(((all.iter().sum::<Vec3>() / all.len().max(1) as f32).into(), 0.0))
    }

    fn ground(&self, world: u32, x: f32, y: f32) -> Option<f32> {
        let g = cell_of(x, y);
        let cell = self.index.cells.get(self.index.worldspaces.get(&world)?.grid.get(&g)?)?;
        let heights = load_land(self.lo, self.schema, cell.land?, LandParts::HEIGHTS)?.heights?;
        grid_height_at(&heights, SIDE, SPACING, x - g.0 as f32 * CELL_SIZE, y - g.1 as f32 * CELL_SIZE)
    }

    fn clear(&mut self) {
        let squares: Vec<Square> = self.squares.keys().copied().collect();
        for s in squares {
            self.drop_square(s, true);
        }
        self.forget_far();
        (self.tell)(Tell::Clear);
    }

    /// Drop what is left behind, one square further than it is brought: going back and
    /// forth over an edge reads nothing twice.
    fn drop_far(&mut self) {
        let Some(h) = self.here.filter(|h| !h.inside) else { return };
        let (cx, cy) = cell_of(h.at.x, h.at.y);
        let far: Vec<(Square, i32)> = self.squares.keys().map(|s| (*s, (s.0 - cx).abs().max((s.1 - cy).abs()))).collect();
        for (s, d) in far {
            if d > GRASS + 1 || !h.grass {
                self.drop_grass(s);
            }
            if d > h.reach + 1 {
                self.drop_square(s, d > h.reach + FURTHER + 1);
            }
        }
    }

    fn drop_grass(&mut self, s: Square) {
        if let Some(models) = self.squares.get_mut(&s).and_then(|h| h.grass.take()) {
            (self.tell)(Tell::DropGrass(s));
            models.iter().for_each(|m| self.drop_model(m));
        }
    }

    fn drop_square(&mut self, s: Square, ground: bool) {
        self.drop_grass(s);
        let Some(held) = self.squares.get_mut(&s) else { return };
        let things = held.things.take();
        let land = if ground { held.ground.take() } else { None };
        if held.ground.is_none() {
            self.squares.remove(&s);
        }
        if let Some(t) = things {
            (self.tell)(Tell::DropThings(s));
            for m in t {
                self.drop_model(&m);
            }
        }
        if let Some(t) = land {
            (self.tell)(Tell::DropGround(s));
            for m in t {
                self.drop_texture(&m);
            }
        }
    }

    fn drop_model(&mut self, name: &str) {
        let Some(m) = self.shelf.models.get_mut(name) else { return };
        m.0 -= 1;
        if m.0 > 0 {
            return;
        }
        // One not made yet is passed over when its turn comes.
        if let Some((_, Some(textures))) = self.shelf.models.remove(name) {
            (self.tell)(Tell::DropModel(name.to_string()));
            textures.iter().for_each(|t| self.drop_texture(t));
        }
    }

    pub(super) fn drop_texture(&mut self, name: &str) {
        let Some(n) = self.shelf.textures.get_mut(name) else { return };
        *n -= 1;
        if *n == 0 {
            self.shelf.textures.remove(name);
            (self.tell)(Tell::DropTexture(name.to_string()));
        }
    }

    /// Hold `names`; those not held yet are read and told.
    pub(super) fn hold_textures(&mut self, names: &[String], own: Vec<(String, Image)>) {
        let mut new: Vec<&String> = Vec::new();
        for n in names {
            let held = self.shelf.textures.entry(n.clone()).or_insert(0);
            *held += 1;
            if *held == 1 {
                new.push(n);
            }
        }
        let mut own: HashMap<String, Image> = own.into_iter().collect();
        let (made, files): (Vec<&String>, Vec<&String>) = new.into_iter().partition(|n| own.contains_key(*n));
        for n in made {
            (self.tell)(Tell::Texture(n.clone(), own.remove(n)));
        }
        let vfs = self.vfs;
        for few in files.chunks(HANDFUL) {
            let read: Vec<(String, Option<Image>)> = few.par_iter().map(|n| ((*n).clone(), vfs.read(n).and_then(Result::ok).and_then(|d| Image::read(&d)))).collect();
            for (n, i) in read {
                (self.tell)(Tell::Texture(n, i));
            }
        }
    }

    fn made(&mut self, name: String, m: Option<(Model, Vec<(String, Image)>)>) {
        let (model, own) = m.map_or((None, Vec::new()), |(m, t)| (Some(m), t));
        let mut textures: Vec<String> = model.iter().flat_map(Model::textures).cloned().collect();
        textures.sort();
        textures.dedup();
        self.hold_textures(&textures, own);
        if let Some(m) = self.shelf.models.get_mut(&name) {
            m.1 = Some(textures);
        }
        (self.tell)(Tell::Model(name, model.map(Arc::new)));
    }

    fn busy(&self) -> bool {
        !self.to_make.is_empty() || !self.alive.is_empty() || self.next_square().is_some() || self.far.waits()
    }

    /// The nearest square something of which is still to bring, and what: its ground, what
    /// stands on it, or its grass.
    fn next_square(&self) -> Option<(Square, Part)> {
        let h = self.here?;
        if h.inside {
            return self.squares.get(&(0, 0)).is_none_or(|h| h.things.is_none()).then_some(((0, 0), Part::Things));
        }
        let w = self.index.worldspaces.get(&h.form)?;
        let (cx, cy) = cell_of(h.at.x, h.at.y);
        let far = h.reach + FURTHER;
        let mut best: Option<(f32, Square, Part)> = None;
        for x in cx - far..=cx + far {
            for y in cy - far..=cy + far {
                let s = (x, y);
                if !w.grid.contains_key(&s) {
                    continue;
                }
                let held = self.squares.get(&s);
                let away = (x - cx).abs().max((y - cy).abs());
                let part = if held.is_none_or(|h| h.ground.is_none()) {
                    Part::Ground
                } else if away <= h.reach && held.is_none_or(|h| h.things.is_none()) {
                    Part::Things
                } else if h.grass && away <= GRASS && held.is_none_or(|h| h.grass.is_none()) {
                    Part::Grass
                } else {
                    continue;
                };
                // The land first: it shows where one is.
                let d = Vec2::new(x as f32 + 0.5, y as f32 + 0.5).distance(h.at / CELL_SIZE) + match part { Part::Ground => 0.0, Part::Things => 1.5, Part::Grass => 4.0 };
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, s, part));
                }
            }
        }
        best.map(|b| (b.1, b.2))
    }

    /// One piece of work: a square, or a handful of models.
    fn step(&mut self) {
        if let Some((s, part)) = self.next_square() {
            match part {
                Part::Ground => self.land(s),
                Part::Things => self.things(s),
                Part::Grass => self.grass(s),
            }
        } else if !self.to_make.is_empty() {
            let n = self.to_make.len().min(HANDFUL);
            let few: Vec<(String, Make)> = self.to_make.drain(..n).collect();
            let few: Vec<(String, Make)> = few.into_iter().filter(|(k, _)| self.waited(k)).collect();
            let game = Game { lo: self.lo, schema: self.schema, vfs: self.vfs, nif: self.nif };
            let made: Vec<(String, Option<Model>)> = few.par_iter().map(|(k, m)| (k.clone(), game.still(m))).collect();
            for (k, m) in made {
                self.made(k, m.map(|m| (m, Vec::new())));
            }
        } else if self.far.waits() {
            self.bring_far();
        } else if let Some((k, Make::Alive { base, reference, creature })) = self.alive.pop_front() {
            if self.waited(&k) {
                let b = self.alive(base, reference, creature);
                self.made(k, b.ok().map(|b| (b.model, b.textures)));
            }
        } else {
            return;
        }
        (self.tell)(Tell::Left(self.to_make.len() + self.alive.len()));
    }

    /// Whether the model is still wanted and not made.
    fn waited(&self, name: &str) -> bool {
        self.shelf.models.get(name).is_some_and(|m| m.1.is_none())
    }

    fn alive(&self, base: u32, reference: u32, creature: bool) -> Result<Body, String> {
        if creature {
            return self.morgue.creature(base, reference);
        }
        self.morgue.person(base, reference, None).or_else(|e| self.morgue.creature(base, reference).map_err(|_| e))
    }

    /// Whether the reference is there at the start of a game: what its parent is decides
    /// for it.
    fn there(&self, p: &Placement, depth: u8) -> bool {
        if p.deleted() {
            return false;
        }
        match p.enable_parent.filter(|_| depth < 8) {
            Some((parent, opposite)) => self.placement(parent).is_none_or(|q| self.there(&q, depth + 1) != opposite),
            None => !p.initially_disabled(),
        }
    }

    fn cell(&self, s: Square) -> Option<(&Cell, Option<&Worldspace>)> {
        let h = self.here?;
        if h.inside {
            return Some((self.index.cells.get(&h.form)?, None));
        }
        let w = self.index.worldspaces.get(&h.form)?;
        Some((self.index.cells.get(w.grid.get(&s)?)?, Some(w)))
    }

    fn land(&mut self, s: Square) {
        let corner = Vec3::new(s.0 as f32 * CELL_SIZE, s.1 as f32 * CELL_SIZE, 0.0);
        let mut meshes = Vec::new();
        if let Some((cell, world)) = self.cell(s) {
            meshes.extend(cell.land.map(|l| self.earth(l)).unwrap_or_default());
            if let Some(z) = cell.water_surface(world.and_then(|w| w.default_water_height)) {
                meshes.push(water([0.0, 0.0], [CELL_SIZE; 2], z));
            }
        }
        let model = Model::new(meshes);
        let mut textures: Vec<String> = model.iter().flat_map(Model::textures).cloned().collect();
        textures.sort();
        textures.dedup();
        self.squares.entry(s).or_default().ground = Some(textures.clone());
        (self.tell)(Tell::Ground(s, corner, model.map(Arc::new)));
        self.hold_textures(&textures, Vec::new());
    }

    /// The ground of the LAND `land`: each quarter in its own texture, and the others
    /// painted over it.
    fn earth(&self, land: u32) -> Vec<Mesh> {
        let Some(land) = load_land(self.lo, self.schema, land, LandParts::ALL) else { return Vec::new() };
        let Some(heights) = &land.heights else { return Vec::new() };
        let path = |t: Option<u32>| fnv_vfs::texture_path(&t.and_then(|t| land_texture(self.lo, self.schema, t)?.diffuse).unwrap_or_else(|| DEFAULT_DIFFUSE.to_string()));
        let mut out = Vec::new();
        for q in 0..4u8 {
            let (r0, c0) = ((q as usize / 2) * (QUAD_SIDE - 1), (q as usize % 2) * (QUAD_SIDE - 1));
            let vertex = |i: usize, opacity: f32| {
                let (r, c) = (r0 + i / QUAD_SIDE, c0 + i % QUAD_SIDE);
                let k = r * SIDE + c;
                let (x, y) = (c as f32 * SPACING, r as f32 * SPACING);
                let n = land.normals.as_ref().and_then(|n| n.get(k)).map_or(Vec3::Z, |n| Vec3::new(n[0] as f32, n[1] as f32, n[2] as f32).normalize_or(Vec3::Z));
                let [red, green, blue] = land.colors.as_ref().and_then(|n| n.get(k)).copied().unwrap_or([255; 3]);
                Vertex { at: [x, y, heights[k]], normal: n.into(), uv: [x / REPEAT, y / REPEAT], color: [red, green, blue, (opacity.clamp(0.0, 1.0) * 255.0) as u8] }
            };
            let all = grid_triangles(QUAD_SIDE);
            let base = land.layers.iter().find(|l| l.quadrant == q && l.base).and_then(|l| l.texture);
            out.push(Mesh { look: Look { texture: Some(path(base)), ..Default::default() }, vertices: (0..QUAD_SIDE * QUAD_SIDE).map(|i| vertex(i, 1.0)).collect(), triangles: all.clone(), ..Default::default() });
            let mut layers: Vec<_> = land.layers.iter().filter(|l| l.quadrant == q && !l.base).collect();
            layers.sort_by_key(|l| l.layer);
            for l in layers {
                let mut opacity = [0.0f32; QUAD_SIDE * QUAD_SIDE];
                for (i, a) in &l.alpha {
                    if let Some(o) = opacity.get_mut(*i as usize) {
                        *o = *a;
                    }
                }
                let triangles: Vec<[u32; 3]> = all.iter().filter(|t| t.iter().any(|i| opacity[*i as usize] > 0.0)).copied().collect();
                let look = Look { texture: Some(path(l.texture)), alpha: NifAlpha::Blend, paint: true, ..Default::default() };
                out.push(Mesh { look, vertices: opacity.iter().enumerate().map(|(i, o)| vertex(i, *o)).collect(), triangles, ..Default::default() });
            }
        }
        out
    }

    fn things(&mut self, s: Square) {
        let Some(h) = self.here else { return };
        let mut refs: Vec<u32> = self.cell(s).map(|(c, _)| c.refs.clone()).unwrap_or_default();
        if !h.inside {
            refs.extend(self.persistent(h.form).get(&s).into_iter().flatten());
        }
        let mut seen = HashSet::new();
        let mut things = Vec::new();
        let mut held = Vec::new();
        let (mut low, mut high) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
        for r in refs.into_iter().filter(|r| seen.insert(*r)) {
            let Some(p) = self.placement(r).filter(|p| p.draws_base_model() && self.there(p, 0)) else { continue };
            let at = Vec3::from(p.position);
            if !at.is_finite() {
                continue;
            }
            (low, high) = (low.min(at.truncate()), high.max(at.truncate()));
            let Some(base) = p.base.filter(|b| *b != MAP_MARKER) else { continue };
            let alive = matches!(&p.sig, b"ACHR" | b"ACRE");
            let Some(o) = base_object(self.lo, self.schema, base) else { continue };
            let (name, make) = if alive {
                (format!("alive:{base:08X}:{r:08X}"), Make::Alive { base, reference: r, creature: &p.sig == b"ACRE" })
            } else if o.is_speedtree() {
                (format!("tree:{base:08X}"), Make::Tree(base))
            } else {
                let Some(path) = o.world_model_path().filter(|m| !is_marker(m)) else { continue };
                let name = if o.world_alt_textures.is_empty() { path.clone() } else { format!("{path}:{base:08X}") };
                (name, Make::Nif { path, base })
            };
            let size = if p.scale.is_finite() && p.scale > 0.0 { p.scale } else { 1.0 };
            let turn = Mat3::from_cols_array(&fnv_world::transform::ref_rotation(p.rotation)).transpose();
            things.push(Thing { model: name.clone(), at: Affine3A::from_mat3_translation(turn * size, at), reference: r, plugin: self.lo.plugins.get((r >> 24) as usize).map(|p| p.name.clone()).unwrap_or_default(), name: self.edid(r), sig: o.sig, what: o.edid.unwrap_or_default(), alive });
            self.hold_model(&name, make);
            held.push(name);
        }
        if h.inside && low.x <= high.x {
            // An interior's water is as wide as the place.
            let z = self.cell(s).and_then(|(c, _)| c.water_surface(None));
            let model = z.and_then(|z| Model::new(vec![water((low - 512.0).into(), (high - low + 1024.0).into(), z)]));
            (self.tell)(Tell::Ground(s, Vec3::ZERO, model.map(Arc::new)));
            self.squares.entry(s).or_default().ground = Some(Vec::new());
        }
        self.squares.entry(s).or_default().things = Some(held);
        (self.tell)(Tell::Things(s, things));
    }

    /// Hold the model `name`; one not held yet is to be made.
    fn hold_model(&mut self, name: &str, make: Make) {
        let m = self.shelf.models.entry(name.to_string()).or_insert((0, None));
        m.0 += 1;
        if m.0 == 1 {
            if matches!(make, Make::Alive { .. }) { &mut self.alive } else { &mut self.to_make }.push_back((name.to_string(), make));
        }
    }

    /// The grass of a square, where the game would have it grow [`fnv_world::grass`].
    fn grass(&mut self, s: Square) {
        let mut all: HashMap<String, Vec<Stood>> = HashMap::new();
        if let Some((cell, world)) = self.cell(s) {
            let water = cell.water_surface(world.and_then(|w| w.default_water_height));
            if let Some(land) = cell.land.and_then(|l| load_land(self.lo, self.schema, l, LandParts::ALL)) {
                let set = grass::GrassSettings::default();
                let mut kinds: Vec<grass::Grass> = Vec::new();
                let mut by: HashMap<u32, Vec<usize>> = HashMap::new();
                for t in land.layers.iter().filter_map(|l| l.texture) {
                    by.entry(t).or_insert_with(|| {
                        let of = grass::texture_grasses(self.lo, self.schema, t).into_iter().take(set.max_types_per_texture);
                        of.filter_map(|g| match kinds.iter().position(|k| k.form_id == g) {
                            Some(i) => Some(i),
                            None => grass::load_grass(self.lo, self.schema, g).map(|g| {
                                kinds.push(g);
                                kinds.len() - 1
                            }),
                        })
                        .collect()
                    });
                }
                let corner = Vec3::new(s.0 as f32 * CELL_SIZE, s.1 as f32 * CELL_SIZE, 0.0);
                for p in grass::place(&land, s, water, &kinds, &by, &set) {
                    let k = &kinds[p.kind];
                    let Some(path) = k.model.as_deref().and_then(archive_path) else { continue };
                    let lean = if k.fit_to_slope { Quat::from_rotation_arc(Vec3::Z, Vec3::from(p.normal).normalize_or(Vec3::Z)) } else { Quat::IDENTITY };
                    let at = Affine3A::from_scale_rotation_translation(Vec3::new(p.scale[0], p.scale[0], p.scale[1]), lean * Quat::from_rotation_z(p.yaw), corner + Vec3::from(p.position));
                    all.entry(path).or_default().push(Stood { at, over: [0.0, 0.0, 0.0, 1.0 - p.shade], near: Some(super::GRASS_SEEN) });
                }
            }
        }
        let all: Vec<(String, Vec<Stood>)> = all.into_iter().map(|(p, s)| (format!("grass:{p}"), s)).collect();
        for (name, _) in &all {
            self.hold_model(name, Make::Grass(name["grass:".len()..].to_string()));
        }
        self.squares.entry(s).or_default().grass = Some(all.iter().map(|a| a.0.clone()).collect());
        (self.tell)(Tell::Grass(s, all));
    }

    /// Where the reference stands, and in which interior or worldspace.
    fn stands(&mut self, name: &str) -> Option<(String, [f32; 3])> {
        let number = Some(name.trim_start_matches("0x")).filter(|n| n.len() == 8).and_then(|n| u32::from_str_radix(n, 16).ok());
        let named = self.named.get_or_insert_with(|| {
            let mut out = HashMap::new();
            for r in self.index.cells.values().flat_map(|c| &c.refs) {
                let Some((_, record)) = fnv_world::fields::winner(self.lo, *r) else { continue };
                // The Editor ID comes first: the rest is not looked through.
                let Ok(p) = record.payload() else { continue };
                if p.get(..4) == Some(b"EDID") {
                    let n = p.get(4..6).map_or(0, |n| u16::from_le_bytes([n[0], n[1]]) as usize);
                    let text: Vec<u8> = p.get(6..6 + n).unwrap_or_default().iter().copied().take_while(|b| *b != 0).collect();
                    out.insert(String::from_utf8_lossy(&text).to_lowercase(), *r);
                }
            }
            out
        });
        let r = number.or_else(|| named.get(&name.to_lowercase()).copied())?;
        let c = self.index.cells.values().find(|c| c.refs.contains(&r))?;
        let cell = c.world.map_or_else(|| c.edid.clone(), |w| self.index.worldspaces.get(&w)?.edid.clone())?;
        Some((cell, self.placement(r)?.position))
    }

    /// The static of the Editor ID: the forms know those of the things a player can use alone.
    fn still(&self, edid: &str) -> Option<u32> {
        let stat = |f: &u32| fnv_world::fields::winner(self.lo, *f).is_some_and(|(_, r)| r.header.sig == *b"STAT");
        self.lo.index.keys().copied().find(|f| stat(f) && self.edid(*f).is_some_and(|e| e.eq_ignore_ascii_case(edid)))
    }

    /// The Editor ID of the record: it comes first in it.
    fn edid(&self, r: u32) -> Option<String> {
        let (_, record) = fnv_world::fields::winner(self.lo, r)?;
        let p = record.payload().ok()?;
        let n = p.get(4..6).filter(|_| p.get(..4) == Some(b"EDID"))?;
        let text = p.get(6..6 + u16::from_le_bytes([n[0], n[1]]) as usize)?;
        Some(String::from_utf8_lossy(text).trim_end_matches('\0').to_string()).filter(|t| !t.is_empty())
    }

    fn persistent(&mut self, world: u32) -> &HashMap<Square, Vec<u32>> {
        if !self.persistent.contains_key(&world) {
            let refs = self.index.worldspaces.get(&world).and_then(|w| w.persistent_cell).and_then(|c| self.index.cells.get(&c)).map(|c| c.refs.as_slice()).unwrap_or_default();
            let mut by: HashMap<Square, Vec<u32>> = HashMap::new();
            for p in refs.iter().filter_map(|r| self.placement(*r)) {
                by.entry(cell_of(p.position[0], p.position[1])).or_default().push(p.form_id);
            }
            self.persistent.insert(world, by);
        }
        &self.persistent[&world]
    }
}

/// The ground's textures come round every so many units [hypothesis:
/// docs/spec-notes/world.md, as the game's own drawing has it].
const REPEAT: f32 = 256.0;

fn water(corner: [f32; 2], size: [f32; 2], z: f32) -> Mesh {
    let vertex = |x: f32, y: f32| Vertex { at: [corner[0] + x * size[0], corner[1] + y * size[1], z], normal: [0.0, 0.0, 1.0], uv: [x, y], color: [70, 110, 120, 255] };
    Mesh {
        look: Look { alpha: NifAlpha::Blend, two_sided: true, opacity: 0.6, ..Default::default() },
        vertices: vec![vertex(0.0, 0.0), vertex(1.0, 0.0), vertex(1.0, 1.0), vertex(0.0, 1.0)],
        triangles: vec![[0, 1, 2], [0, 2, 3]],
        ..Default::default()
    }
}

/// A tree as two pictures of it across each other.
fn crossed(w: f32, h: f32, texture: String) -> Option<Model> {
    let mut m = Mesh { look: Look { texture: Some(texture), alpha: NifAlpha::Mask(0.35), two_sided: true, ..Default::default() }, ..Default::default() };
    for (x, y) in [(w * 0.5, 0.0), (0.0, w * 0.5)] {
        let first = m.vertices.len() as u32;
        for (side, up) in [(-1.0, 0.0), (1.0, 0.0), (1.0, 1.0), (-1.0, 1.0)] {
            m.vertices.push(Vertex { at: [x * side, y * side, up * h], normal: [0.0, 0.0, 1.0], uv: [side * 0.5 + 0.5, 1.0 - up], color: [255; 4] });
        }
        m.triangles.extend([[first, first + 1, first + 2], [first, first + 2, first + 3]]);
    }
    Model::new(vec![m])
}
