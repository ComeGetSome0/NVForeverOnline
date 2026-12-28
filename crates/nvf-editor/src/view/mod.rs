//! The view of the world (docs/design/online-server.md §26.270): the game's places as they
//! are, to put points and one's own NPCs in with the mouse. [`world`] reads them on a thread
//! of its own, [`gl`] draws them; here is what lies between: the camera, what is in sight,
//! what the pointer is on. The page around it is [`tab`].

mod body;
pub mod captures;
mod chests;
mod far;
#[cfg(test)]
mod fake;
mod gl;
mod model;
mod sites;
mod tab;
mod tree;
mod world;

use eframe::egui;
use eframe::glow;
use gl::{Beyond, Mask, Renderer, Shot, Stood, MASK};
use glam::camera::rh::proj::opengl;
use glam::camera::rh::view::look_to_mat4;
use glam::{Affine3A, Mat4, Vec2, Vec3};
use model::{Look, Mesh, Model, Vertex};
use far::Piece;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
pub use tab::World;
use world::{Kind, Place, Source};
use world::{Ask, Square, Tell, Thing};

/// Degrees of height the camera sees.
const SEES: f32 = 60.0;
const NEAR: f32 = 6.0;
/// The picture's far edge indoors, where nothing fades.
const FAR: f32 = 60_000.0;
const DAY: [f32; 3] = [0.62, 0.68, 0.72];
const DARK: [f32; 3] = [0.09, 0.095, 0.10];
/// A wall is what leans less than this from upright (the up of its normal).
const WALL: f32 = 0.45;
/// How far grass is seen.
const GRASS_SEEN: f32 = 5_000.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub eye: Vec3,
    /// Degrees, clockwise from north, as the game counts them.
    pub yaw: f32,
    /// Degrees up.
    pub pitch: f32,
}

impl Camera {
    pub fn ahead(&self) -> Vec3 {
        let (s, c) = self.yaw.to_radians().sin_cos();
        let (up, flat) = self.pitch.to_radians().sin_cos();
        Vec3::new(s * flat, c * flat, up)
    }

    pub fn right(&self) -> Vec3 {
        let (s, c) = self.yaw.to_radians().sin_cos();
        Vec3::new(c, -s, 0.0)
    }

    /// Of the world with the eye in its middle.
    fn clip(&self, size: egui::Vec2, near: f32, far: f32) -> Mat4 {
        opengl::perspective(SEES.to_radians(), (size.x / size.y).max(0.01), near, far) * look_to_mat4(Vec3::ZERO, self.ahead(), Vec3::Z)
    }

    /// Where on `rect` the spot is seen; `None`: it is behind.
    pub fn seen(&self, rect: egui::Rect, at: Vec3) -> Option<egui::Pos2> {
        let p = self.clip(rect.size(), NEAR, FAR) * (at - self.eye).extend(1.0);
        (p.w > NEAR).then(|| egui::pos2(rect.left() + (p.x / p.w * 0.5 + 0.5) * rect.width(), rect.top() + (0.5 - p.y / p.w * 0.5) * rect.height()))
    }

    /// The way from the eye through a spot of the picture.
    pub fn through(&self, rect: egui::Rect, at: egui::Pos2) -> Vec3 {
        let tall = (SEES.to_radians() * 0.5).tan();
        let x = ((at.x - rect.left()) / rect.width() * 2.0 - 1.0) * tall * rect.width() / rect.height();
        let y = 1.0 - (at.y - rect.top()) / rect.height() * 2.0;
        let up = self.right().cross(self.ahead());
        (self.ahead() + self.right() * x + up * y * tall).normalize()
    }
}

/// Where the way of the pointer ends.
#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub at: Vec3,
    /// Towards the eye.
    pub normal: Vec3,
    /// The Editor ID of what is there; the ground has none.
    pub what: Option<String>,
}

/// A cell as the points have it, and a spot there.
pub type Spot = (String, [f32; 3]);

#[derive(Default)]
struct Seen {
    ground: Option<(Vec3, Arc<Model>)>,
    things: Vec<Thing>,
    /// Its things were brought, were there any or none.
    full: bool,
    grass: Vec<(String, Vec<Stood>)>,
}

/// The reader's thread, for as long as `ask` lives.
struct Reader {
    ask: Sender<Ask>,
    tells: Receiver<Tell>,
}

/// The world as the window holds it.
pub struct Viewport {
    source: Option<Source>,
    reader: Option<Reader>,
    /// What the reader does before it is ready, in both languages.
    pub stage: Option<(&'static str, &'static str)>,
    /// Why there is nothing to see.
    pub failed: Option<String>,
    pub places: Vec<Place>,
    /// How many models are still to come.
    pub left: usize,
    pub camera: Camera,
    /// The Editor ID of the interior or the worldspace it is in; empty: nowhere yet.
    pub cell: String,
    pub inside: bool,
    /// Squares each way with all that stands on them.
    pub reach: i32,
    /// The game's own people are shown.
    pub people: bool,
    /// Grass, the land far off and the sun's shade are shown.
    pub sights: Sights,
    went: Option<(String, Square, i32, Sights)>,
    far: BTreeMap<Piece, String>,
    /// Where the references asked about stand.
    stands: HashMap<String, Option<Option<Spot>>>,
    /// Another number each time what stands in the world is not as it was.
    turn: u64,
    own: Vec<(String, Stood)>,
    squares: HashMap<Square, Seen>,
    models: HashMap<String, Arc<Model>>,
    /// Models not on the card yet.
    fresh: VecDeque<(String, Arc<Model>)>,
    pictures: Vec<(String, model::Image)>,
    cleared: bool,
    gone: Vec<(bool, String)>,
    groups: HashMap<String, Vec<Stood>>,
    stale: bool,
    /// The bodies of the author's NPCs asked for, and what is wrong with them.
    bodies: HashMap<String, Option<String>>,
    /// The bases whose models were asked for.
    asked: std::collections::HashSet<String>,
    renderer: Option<Renderer>,
    picture: Option<(glow::Texture, egui::TextureId)>,
}

impl Default for Viewport {
    fn default() -> Self {
        Viewport {
            source: None,
            reader: None,
            stage: None,
            failed: None,
            places: Vec::new(),
            left: 0,
            camera: Camera { eye: Vec3::ZERO, yaw: 0.0, pitch: 0.0 },
            cell: String::new(),
            inside: false,
            reach: 2,
            people: true,
            sights: Sights::default(),
            went: None,
            far: BTreeMap::new(),
            stands: HashMap::new(),
            turn: 0,
            own: Vec::new(),
            squares: HashMap::new(),
            models: HashMap::new(),
            fresh: VecDeque::new(),
            pictures: Vec::new(),
            cleared: false,
            gone: Vec::new(),
            groups: HashMap::new(),
            stale: true,
            bodies: HashMap::new(),
            asked: Default::default(),
            renderer: None,
            picture: None,
        }
    }
}

/// What is shown besides what stands there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sights {
    pub grass: bool,
    pub far: bool,
    pub shade: bool,
}

impl Default for Sights {
    fn default() -> Self {
        Sights { grass: true, far: true, shade: true }
    }
}

/// The name of the flag a point is shown by.
const FLAG: &str = "mark:point";

impl Viewport {
    /// Read the world of `source`, unless it is the one read already.
    pub fn read(&mut self, source: Option<Source>, ctx: &egui::Context) {
        if self.source == source && (self.reader.is_some() || self.failed.is_some()) {
            return;
        }
        let was = self.renderer.take();
        let picture = self.picture.take();
        *self = Viewport { camera: self.camera, cell: std::mem::take(&mut self.cell), inside: self.inside, reach: self.reach, people: self.people, sights: self.sights, renderer: was, picture, cleared: true, ..Default::default() };
        self.source.clone_from(&source);
        let Some(source) = source else { return };
        self.stage = Some(("starting", "запускаю"));
        let (ask, asks) = channel();
        let (tells_to, tells) = channel();
        let ctx = ctx.clone();
        let run = move || world::run(&source, &asks, &tells_to, &|| ctx.request_repaint());
        match std::thread::Builder::new().name("world".into()).stack_size(16 << 20).spawn(run) {
            Ok(_) => self.reader = Some(Reader { ask, tells }),
            Err(e) => self.failed = Some(e.to_string()),
        }
    }

    pub fn ready(&self) -> bool {
        self.reader.is_some() && self.stage.is_none()
    }

    fn ask(&self, a: Ask) {
        if let Some(r) = &self.reader {
            let _ = r.ask.send(a);
        }
    }

    /// Take the camera to the place.
    pub fn open(&self, p: &Place) {
        self.ask(Ask::Open(p.clone()));
    }

    /// Take the camera before the spot `at` of `cell`, as if come up to it.
    pub fn look_at(&mut self, cell: &str, at: Vec3) {
        if !self.cell.eq_ignore_ascii_case(cell) {
            self.enter(cell);
            self.camera.pitch = -20.0;
        }
        let away = if self.inside { 220.0 } else { 420.0 };
        self.camera.pitch = self.camera.pitch.clamp(-60.0, -8.0);
        self.camera.eye = at + Vec3::Z * 60.0 - self.camera.ahead() * away;
    }

    fn enter(&mut self, cell: &str) {
        self.cell = cell.to_string();
        self.inside = self.places.iter().any(|p| p.kind == Kind::Interior && p.cell.eq_ignore_ascii_case(cell));
    }

    /// Whether the game has such a cell.
    pub fn knows(&self, cell: &str) -> bool {
        self.places.iter().any(|p| matches!(p.kind, Kind::Interior | Kind::World) && p.cell.eq_ignore_ascii_case(cell))
    }

    /// The name players see it by; its Editor ID when it has none.
    pub fn name_of<'a>(&'a self, cell: &'a str) -> &'a str {
        let place = self.places.iter().find(|p| matches!(p.kind, Kind::Interior | Kind::World) && p.cell.eq_ignore_ascii_case(cell));
        place.map(|p| p.name.as_str()).filter(|n| !n.is_empty()).unwrap_or(cell)
    }

    /// The model of an NPC like `edid` wearing `wear`, asked for once.
    pub fn body(&mut self, edid: &str, wear: &[String]) -> String {
        let name = world::own_body(edid, wear);
        if !self.bodies.contains_key(&name) && self.ready() {
            self.bodies.insert(name.clone(), None);
            self.ask(Ask::Body { edid: edid.to_string(), wear: wear.to_vec() });
        }
        name
    }

    /// The model of the base `edid`, asked for once.
    pub fn thing(&mut self, edid: &str) -> String {
        let name = world::own_thing(edid);
        if self.ready() && self.asked.insert(name.clone()) {
            self.ask(Ask::Thing(edid.to_string()));
        }
        name
    }

    /// The model of the container `edid`, asked for once.
    pub fn chest(&mut self, edid: &str) -> String {
        let name = world::own_chest(edid);
        if !self.bodies.contains_key(&name) && self.ready() {
            self.bodies.insert(name.clone(), None);
            self.ask(Ask::Chest(edid.to_string()));
        }
        name
    }

    /// Why the body, or the container, cannot be shown.
    pub fn body_problem(&self, name: &str) -> Option<&String> {
        self.bodies.get(name)?.as_ref()
    }

    pub fn model(&self, name: &str) -> Option<&Arc<Model>> {
        self.models.get(name)
    }

    /// Take what the reader has said; whether there is more to hear.
    pub fn heard(&mut self) -> bool {
        let mut n = 0;
        while let Some(t) = self.reader.as_ref().and_then(|r| r.tells.try_recv().ok()) {
            self.told(t);
            n += 1;
            if n > 400 {
                return true;
            }
        }
        false
    }

    fn told(&mut self, t: Tell) {
        match t {
            Tell::Stage(en, ru) => self.stage = Some((en, ru)),
            Tell::Failed(e) => (self.failed, self.reader, self.stage) = (Some(e), None, None),
            Tell::Ready(p) => {
                (self.places, self.stage) = (p, None);
                let cell = std::mem::take(&mut self.cell);
                if self.knows(&cell) {
                    self.enter(&cell);
                }
            }
            Tell::Start { cell, at, yaw } => {
                self.enter(&cell);
                self.camera = if self.inside {
                    Camera { eye: Vec3::from(at) + Vec3::Z * 110.0, yaw, pitch: -8.0 }
                } else {
                    let c = Camera { eye: at.into(), yaw, pitch: -28.0 };
                    Camera { eye: c.eye + Vec3::Z * 200.0 - c.ahead() * 1100.0, ..c }
                };
            }
            Tell::Clear => {
                self.squares.clear();
                self.stale = true;
            }
            Tell::Ground(s, at, model) => {
                let name = ground_name(s);
                if let Some(m) = &model {
                    self.models.insert(name.clone(), m.clone());
                    self.fresh.push_back((name, m.clone()));
                }
                self.squares.entry(s).or_default().ground = model.map(|m| (at, m));
                self.stale = true;
            }
            Tell::Things(s, t) => {
                let s = self.squares.entry(s).or_default();
                (s.things, s.full) = (t, true);
                self.stale = true;
            }
            Tell::Grass(s, g) => {
                self.squares.entry(s).or_default().grass = g;
                self.stale = true;
            }
            Tell::DropGrass(s) => {
                if let Some(s) = self.squares.get_mut(&s) {
                    s.grass.clear();
                }
                self.stale = true;
            }
            // Only the card has it: nothing is put so far off.
            Tell::Far(p, m) => {
                if let Some(m) = m {
                    self.far.insert(p, p.name());
                    self.fresh.push_back((p.name(), m));
                }
            }
            Tell::DropFar(p) => {
                if let Some(name) = self.far.remove(&p) {
                    self.fresh.retain(|f| f.0 != name);
                    self.gone.push((true, name));
                }
            }
            Tell::Where(name, at) => {
                self.stands.insert(name, Some(at));
            }
            Tell::DropGround(s) => {
                if let Some(s) = self.squares.get_mut(&s) {
                    s.ground = None;
                }
                self.drop_model(ground_name(s));
            }
            Tell::DropThings(s) => {
                if let Some(s) = self.squares.get_mut(&s) {
                    s.things.clear();
                    s.full = false;
                }
                self.stale = true;
            }
            Tell::Model(name, m) => {
                if let Some(m) = m {
                    self.models.insert(name.clone(), m.clone());
                    self.fresh.push_back((name, m));
                }
            }
            Tell::DropModel(name) => self.drop_model(name),
            Tell::Texture(name, i) => self.pictures.extend(i.map(|i| (name, i))),
            Tell::DropTexture(name) => {
                self.pictures.retain(|p| p.0 != name);
                self.gone.push((false, name));
            }
            Tell::Body(name, why) => {
                self.bodies.insert(name, why);
            }
            Tell::Left(n) => self.left = n,
        }
    }

    fn drop_model(&mut self, name: String) {
        self.models.remove(&name);
        self.fresh.retain(|f| f.0 != name);
        self.gone.push((true, name));
        self.stale = true;
    }

    /// Tell the reader where the camera is, when that is news.
    fn follow(&mut self) {
        if self.cell.is_empty() || !self.ready() {
            return;
        }
        let s = if self.inside { (0, 0) } else { fnv_world::cell_of(self.camera.eye.x, self.camera.eye.y) };
        let now = (self.cell.clone(), s, self.reach, self.sights);
        if self.went.as_ref() != Some(&now) {
            self.ask(Ask::Go { cell: now.0.clone(), at: self.camera.eye.truncate().into(), reach: self.reach, grass: self.sights.grass && !self.inside, far: self.sights.far });
            self.went = Some(now);
        }
    }

    fn regroup(&mut self) {
        self.stale = false;
        self.turn += 1;
        self.groups.clear();
        for (s, seen) in &self.squares {
            if let Some((at, _)) = &seen.ground {
                self.groups.insert(ground_name(*s), vec![Stood { at: Affine3A::from_translation(*at), over: [0.0; 4], near: None }]);
            }
            for t in seen.things.iter().filter(|t| self.people || !t.alive) {
                self.groups.entry(t.model.clone()).or_default().push(Stood { at: t.at, over: [0.0; 4], near: None });
            }
            for (model, stood) in &seen.grass {
                self.groups.entry(model.clone()).or_default().extend(stood);
            }
        }
    }

    /// Where the reference stands, once the reader has looked for it; `Some(None)`: the
    /// game has no such one.
    pub fn stands(&mut self, name: &str) -> Option<Option<&Spot>> {
        if !self.stands.contains_key(name) && self.ready() {
            self.stands.insert(name.to_string(), None);
            self.ask(Ask::Where(name.to_string()));
        }
        self.stands.get(name)?.as_ref().map(Option::as_ref)
    }

    /// Which of the cells around the camera are there themselves.
    fn mask(&self) -> Mask {
        let (x, y) = fnv_world::cell_of(self.camera.eye.x, self.camera.eye.y);
        let from = (x - MASK / 2, y - MASK / 2);
        let mut cells = vec![0; (MASK * MASK) as usize];
        for ((x, y), s) in &self.squares {
            let (x, y) = (x - from.0, y - from.1);
            if (0..MASK).contains(&x) && (0..MASK).contains(&y) {
                cells[(y * MASK + x) as usize] = u8::from(s.ground.is_some()) | u8::from(s.full) << 1;
            }
        }
        Mask { from, cells }
    }

    pub fn show_people(&mut self, on: bool) {
        self.people = on;
        self.stale = true;
    }

    /// The picture of the world, `own` standing in it besides, for a part of the window of
    /// `size` points.
    pub fn draw(&mut self, frame: &mut eframe::Frame, ctx: &egui::Context, size: egui::Vec2, own: &[(String, Stood)]) -> Result<egui::TextureId, String> {
        self.follow();
        if self.stale {
            self.regroup();
        }
        if self.renderer.is_none() {
            let gl = frame.gl().ok_or("no OpenGL")?.clone();
            let mut r = Renderer::new(gl)?;
            r.put_model(FLAG.into(), &flag())?;
            self.renderer = Some(r);
            self.cleared = false;
        }
        let mask = (self.sights.far && !self.inside && !self.far.is_empty()).then(|| self.mask());
        let r = self.renderer.as_mut().expect("made above");
        if std::mem::take(&mut self.cleared) {
            r.clear();
            r.put_model(FLAG.into(), &flag())?;
        }
        for (model, name) in self.gone.drain(..) {
            if model { r.drop_model(&name) } else { r.drop_texture(&name) }
        }
        for (n, i) in self.pictures.drain(..) {
            r.put_texture(n, i);
        }
        let mut sent = 0;
        while let Some((n, m)) = self.fresh.pop_front() {
            sent += m.meshes.iter().map(|m| m.vertices.len()).sum::<usize>();
            r.put_model(n, &m)?;
            self.turn += 1;
            if sent > 200_000 {
                break;
            }
        }
        if self.own != own {
            self.own = own.to_vec();
            self.turn += 1;
        }
        let far = mask.is_some();
        let end = if far { far::LAND } else { (self.reach as f32 + 2.5) * fnv_world::CELL_SIZE };
        let fog = (!self.inside).then_some((end * if far { 0.2 } else { 0.55 }, end));
        let c = self.camera;
        let shot = Shot {
            eye: c.eye,
            // What is far off lies better in its order when nothing is seen quite so near.
            clip: c.clip(size, if far { NEAR * 2.0 } else { NEAR }, fog.map_or(FAR, |f| f.1 * 1.1)),
            right: c.right(),
            ahead: c.ahead(),
            sky: if self.inside { DARK } else { DAY },
            fog,
            // Indoors the roof would keep the sun from everything.
            shade: (self.sights.shade && !self.inside).then_some(self.turn),
            mask,
        };
        let own: Vec<(&str, [Stood; 1])> = own.iter().map(|(n, s)| (n.as_str(), [*s])).collect();
        let all: Vec<(&str, &[Stood])> = self.groups.iter().map(|(n, s)| (n.as_str(), s.as_slice())).chain(own.iter().map(|(n, s)| (*n, s.as_slice()))).collect();
        let beyond: Vec<Beyond> = self.far.iter().filter(|_| far).map(|(p, n)| Beyond { model: n, blocks: if let Piece::Things(x, y) = p { Some((*x, *y)) } else { None } }).collect();
        let dots = size * ctx.pixels_per_point();
        let (picture, more) = r.draw([dots.x.round() as i32, dots.y.round() as i32], &shot, &all, &beyond)?;
        if more || !self.fresh.is_empty() {
            ctx.request_repaint();
        }
        let id = match self.picture {
            Some((p, id)) if p == picture => id,
            _ => frame.register_native_glow_texture(picture),
        };
        self.picture = Some((picture, id));
        Ok(id)
    }

    /// The nearest solid thing on the way `ahead` from `from`, no further than `far`.
    pub fn hit(&self, from: Vec3, ahead: Vec3, far: f32) -> Option<Hit> {
        self.nearest(from, ahead, far).map(|(d, normal, t)| Hit { at: from + ahead * d, normal, what: t.map(|t| t.what.clone()) })
    }

    /// The game's reference there, if the ground is not before it.
    pub fn thing_at(&self, from: Vec3, ahead: Vec3, far: f32) -> Option<&Thing> {
        self.nearest(from, ahead, far)?.2
    }

    fn nearest(&self, from: Vec3, ahead: Vec3, far: f32) -> Option<(f32, Vec3, Option<&Thing>)> {
        let mut best = None;
        let mut near = far;
        for seen in self.squares.values() {
            if let Some((at, m)) = &seen.ground {
                if let Some((d, n)) = meet(m, &Affine3A::from_translation(*at), from, ahead, near) {
                    near = d;
                    best = Some((d, n, None));
                }
            }
            for t in seen.things.iter().filter(|t| !t.alive) {
                let Some(m) = self.models.get(&t.model) else { continue };
                if let Some((d, n)) = meet(m, &t.at, from, ahead, near) {
                    near = d;
                    best = Some((d, n, Some(t)));
                }
            }
        }
        best
    }

    /// Whom of the game's own people the way meets before `far`.
    pub fn whom(&self, from: Vec3, ahead: Vec3, far: f32) -> Option<&Thing> {
        let all = self.squares.values().flat_map(|s| &s.things).filter(|t| t.alive && self.people);
        let met = all.filter_map(|t| Some((meet(self.models.get(&t.model)?, &t.at, from, ahead, far)?.0, t)));
        met.min_by(|a, b| a.0.total_cmp(&b.0)).map(|m| m.1)
    }

    /// The floor under `at`, looked for from a little above it.
    pub fn floor(&self, at: Vec3, above: f32) -> Option<f32> {
        self.hit(at + Vec3::Z * above, -Vec3::Z, 20_000.0).map(|h| h.at.z)
    }

    /// Where someone stands for a pointer on `hit`: at it, or on the floor before a wall.
    pub fn stand(&self, hit: &Hit) -> Vec3 {
        if hit.normal.z > WALL {
            return hit.at;
        }
        let out = Vec2::new(hit.normal.x, hit.normal.y).normalize_or_zero() * 24.0;
        let at = hit.at + out.extend(0.0);
        self.floor(at, 8.0).map_or(at, |z| at.with_z(z))
    }
}

fn ground_name(s: Square) -> String {
    format!("ground:{},{}", s.0, s.1)
}

/// Where the way from `from` meets `m` standing at `at`, and the side it meets.
fn meet(m: &Model, at: &Affine3A, from: Vec3, ahead: Vec3, far: f32) -> Option<(f32, Vec3)> {
    let (middle, r) = m.ball();
    let r = r * Vec3::from(at.matrix3.x_axis).length() + 1.0;
    let to = at.transform_point3(middle) - from;
    let along = to.dot(ahead);
    if along < -r || along - r > far || to.length_squared() - along * along > r * r {
        return None;
    }
    let back = at.inverse();
    let (o, d) = (back.transform_point3(from), back.transform_vector3(ahead));
    let mut best: Option<(f32, Vec3)> = None;
    let mut near = far;
    for mesh in m.meshes.iter().filter(|m| m.look.solid()) {
        for t in &mesh.triangles {
            let [a, b, c] = t.map(|i| Vec3::from(mesh.vertices[i as usize].at));
            if let Some(k) = cross(o, d, a, b, c).filter(|k| *k < near) {
                near = k;
                best = Some((k, (b - a).cross(c - a)));
            }
        }
    }
    best.map(|(k, n)| {
        let n = at.transform_vector3(n).normalize_or(Vec3::Z);
        (k, if n.dot(ahead) > 0.0 { -n } else { n })
    })
}

/// How far along `d` from `o` the triangle is, from either side.
fn cross(o: Vec3, d: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Option<f32> {
    let (e, f) = (b - a, c - a);
    let p = d.cross(f);
    let det = e.dot(p);
    if det.abs() < 1e-9 {
        return None;
    }
    let s = o - a;
    let u = s.dot(p) / det;
    let q = s.cross(e);
    let v = d.dot(q) / det;
    let t = f.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

/// A point's flag: a pole, and an arrow on the ground the way it faces.
fn flag() -> Model {
    let mut m = Mesh { look: Look { unlit: true, two_sided: true, ..Default::default() }, ..Default::default() };
    let mut add = |corners: &[[f32; 3]], triangles: &[[u32; 3]], shade: u8| {
        let first = m.vertices.len() as u32;
        m.vertices.extend(corners.iter().map(|at| Vertex { at: *at, normal: [0.0, 0.0, 1.0], uv: [0.0; 2], color: [shade, shade, shade, 255] }));
        m.triangles.extend(triangles.iter().map(|t| t.map(|i| i + first)));
    };
    let r = 2.0;
    for (x, y, shade) in [(1.0, 0.0, 255), (0.0, 1.0, 200)] {
        add(&[[-r * x, -r * y, 0.0], [r * x, r * y, 0.0], [r * x, r * y, 128.0], [-r * x, -r * y, 128.0]], &[[0, 1, 2], [0, 2, 3]], shade);
    }
    add(&[[-26.0, -22.0, 2.0], [0.0, -8.0, 2.0], [26.0, -22.0, 2.0], [0.0, 44.0, 2.0]], &[[0, 1, 3], [1, 2, 3]], 255);
    for (x, y, shade) in [(1.0, 0.0, 230), (0.0, 1.0, 180)] {
        add(&[[0.0, 0.0, 104.0], [12.0 * x, 12.0 * y, 116.0], [0.0, 0.0, 128.0], [-12.0 * x, -12.0 * y, 116.0]], &[[0, 1, 2], [0, 2, 3]], shade);
    }
    Model::new(vec![m]).expect("it has corners")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn quad(z: f32) -> Model {
        let v = |x: f32, y: f32| Vertex { at: [x, y, z], ..Default::default() };
        Model::new(vec![Mesh { vertices: vec![v(-10.0, -10.0), v(10.0, -10.0), v(10.0, 10.0), v(-10.0, 10.0)], triangles: vec![[0, 1, 2], [0, 2, 3]], ..Default::default() }]).unwrap()
    }

    #[test]
    fn the_pointer_and_the_picture_agree() {
        let c = Camera { eye: Vec3::new(1000.0, -500.0, 300.0), yaw: 35.0, pitch: -20.0 };
        let rect = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(900.0, 600.0));
        for p in [rect.center(), egui::pos2(130.0, 80.0), egui::pos2(900.0, 600.0)] {
            let seen = c.seen(rect, c.eye + c.through(rect, p) * 700.0).unwrap();
            assert!(seen.distance(p) < 0.1, "{seen:?} {p:?}");
        }
        assert!(c.seen(rect, c.eye - c.ahead() * 100.0).is_none());
        // North is ahead at 0, east at 90; right of it is clockwise.
        let north = Camera { eye: Vec3::ZERO, yaw: 0.0, pitch: 0.0 };
        assert!(north.ahead().distance(Vec3::Y) < 1e-5 && north.right().distance(Vec3::X) < 1e-5);
    }

    #[test]
    fn a_way_meets_what_stands_turned_and_grown() {
        let at = Affine3A::from_scale_rotation_translation(Vec3::splat(2.0), glam::Quat::from_rotation_z(0.7), Vec3::new(100.0, 0.0, 50.0));
        let (d, n) = meet(&quad(5.0), &at, Vec3::new(100.0, 0.0, 200.0), -Vec3::Z, 1000.0).unwrap();
        assert!((d - 140.0).abs() < 1e-3 && n.z > 0.99);
        // From below it is the other side; past its edge there is nothing.
        assert!(meet(&quad(5.0), &at, Vec3::new(100.0, 0.0, 0.0), Vec3::Z, 1000.0).unwrap().1.z < -0.99);
        assert!(meet(&quad(5.0), &at, Vec3::new(130.0, 0.0, 200.0), -Vec3::Z, 1000.0).is_none());
        assert!(meet(&quad(5.0), &at, Vec3::new(100.0, 0.0, 200.0), -Vec3::Z, 100.0).is_none());
    }

    #[test]
    fn one_stands_on_the_floor_before_a_wall() {
        let mut v = Viewport::default();
        v.squares.entry((0, 0)).or_default().ground = Some((Vec3::ZERO, Arc::new(quad(0.0))));
        let floor = v.hit(Vec3::new(1.0, 1.0, 50.0), -Vec3::Z, 100.0).unwrap();
        assert_eq!(v.stand(&floor), Vec3::new(1.0, 1.0, 0.0));
        let wall = Hit { at: Vec3::new(-20.0, 0.0, 40.0), normal: Vec3::X, what: None };
        assert_eq!(v.stand(&wall), Vec3::new(4.0, 0.0, 0.0));
    }

    /// What the reader says on the fake game, until it has no more to say.
    fn hear(asks: Vec<Ask>) -> Vec<Tell> {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("nvf-editor-world-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        fake::write(&dir);
        let source = Source { data: dir.clone(), mods: None, plugins: vec![dir.join("FalloutNV.esm")], stamp: Vec::new() };
        let (ask, heard) = channel();
        let (tell, told) = channel();
        let reader = std::thread::spawn(move || world::run(&source, &heard, &tell, &|| {}));
        // Each is asked once the one before is done with.
        let mut out = Vec::new();
        let mut quiet = |first: Duration| {
            let mut wait = first;
            while let Ok(t) = told.recv_timeout(wait) {
                wait = if matches!(t, Tell::Stage(..)) { first } else { Duration::from_millis(400) };
                out.push(t);
            }
        };
        quiet(Duration::from_secs(20));
        for a in asks {
            ask.send(a).unwrap();
            quiet(Duration::from_secs(2));
        }
        drop(ask);
        reader.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        out
    }

    fn views(tells: Vec<Tell>) -> Viewport {
        let mut v = Viewport::default();
        for t in tells {
            assert!(!matches!(&t, Tell::Failed(e) if { eprintln!("{e}"); true }));
            v.told(t);
        }
        v.regroup();
        v
    }

    #[test]
    fn a_place_is_brought_with_its_ground_things_and_people() {
        let v = views(hear(vec![Ask::Go { cell: "FakeWasteland".into(), at: [2048.0, 1500.0], reach: 1, grass: false, far: false }]));
        let named = |k: Kind| v.places.iter().filter(|p| p.kind == k).map(|p| (p.name.as_str(), p.edid.as_str(), p.cell.as_str())).collect::<Vec<_>>();
        assert_eq!(named(Kind::Marker), [("Fake Town", "", "FakeWasteland")]);
        assert_eq!(named(Kind::Outdoors), [("", "FakeTown01", "FakeWasteland")]);
        assert_eq!(named(Kind::Interior), [("Old House", "", "FakeHouseInterior")]);
        // The ground lies further than what stands on it, and what a quest would bring is not there.
        assert_eq!(v.squares.values().filter(|s| s.ground.is_some()).count(), 49);
        assert_eq!(v.squares.values().filter(|s| !s.things.is_empty()).count(), 9);
        let town = &v.squares[&(0, 0)].things;
        let count = |w: &str| town.iter().filter(|t| t.what == w).count();
        assert_eq!((count("FakeHouse"), count("FakeFence"), count("FakeDoor"), count(fake::GUARD), count("FakeMarker")), (2, 6, 1, 1, 0));
        // The ground is where the hills are, and the pointer finds a wall before it.
        assert!(v.floor(Vec3::new(1300.0, 1600.0, 0.0), 500.0).unwrap().abs() < 1.0);
        let far = v.floor(Vec3::new(7000.0, 5000.0, 0.0), 2000.0).unwrap();
        assert!(far.abs() > 20.0, "{far}");
        let wall = v.hit(Vec3::new(1900.0, 1000.0, 100.0), Vec3::Y, 5000.0).unwrap();
        assert_eq!((wall.what.as_deref(), wall.at.y.round(), wall.normal.y.round()), (Some("FakeHouse"), 1748.0, -1.0));
        let at = v.stand(&wall);
        assert_eq!((at.y.round(), at.z.round()), (1724.0, 0.0));
        // The guard wears a coat, and its head is on the bone that lies on its side.
        let guard = town.iter().find(|t| t.alive).unwrap();
        let m = v.model(&guard.model).unwrap();
        assert!(m.textures().any(|t| t.ends_with("coat.dds")) && !m.textures().any(|t| t.ends_with("skin.dds")));
        assert!((m.high.z - fake::head_top()).abs() < 0.1 && (m.high.y - 13.0).abs() < 0.1 && m.low.z.abs() < 0.1, "{:?} {:?}", m.low, m.high);
        assert!(v.whom(Vec3::new(2300.0, 1000.0, 60.0), Vec3::Y, 1000.0).is_some_and(|t| t.what == fake::GUARD));
    }

    #[test]
    fn trees_grass_and_the_land_far_off_come_too() {
        let go = |far| Ask::Go { cell: "FakeWasteland".into(), at: [2048.0, 1500.0], reach: 1, grass: true, far };
        let v = views(hear(vec![go(true)]));
        let bush = v.model("tree:00000816").unwrap();
        // Wood, and leaves that turn to the eye; as big as its record says.
        assert!(bush.meshes.len() == 2 && bush.meshes[1].look.card && bush.meshes[1].vertices.len() > 40, "{bush:?}");
        assert!((bush.high.z - 420.0).abs() < 90.0, "{:?}", bush.high);
        let grass = &v.squares[&(0, 0)].grass;
        assert_eq!(grass.iter().map(|g| g.0.as_str()).collect::<Vec<_>>(), ["grass:meshes\\fake\\weed.nif"]);
        assert!(grass[0].1.len() > 100 && v.model(&grass[0].0).is_some() && v.groups[&grass[0].0].len() > grass[0].1.len());
        assert_eq!(v.squares.values().filter(|s| !s.grass.is_empty()).count(), 9);
        // All of so small a world is near.
        let far: Vec<&Piece> = v.far.keys().collect();
        assert!(far.contains(&&Piece::Land(4, 0, 0)) && far.contains(&&Piece::Things(0, 0)), "{far:?}");
        let m = v.fresh.iter().find(|f| f.0 == Piece::Things(4, 0).name()).unwrap();
        assert_eq!(m.1.meshes[0].cells, vec![12; 16]);
        // Switched off it goes.
        assert!(views(hear(vec![go(true), go(false)])).far.is_empty());
    }

    #[test]
    fn what_is_left_behind_is_dropped() {
        let go = |cell: &str, x: f32| Ask::Go { cell: cell.into(), at: [x, 0.0], reach: 1, grass: true, far: true };
        let v = views(hear(vec![go("FakeWasteland", 100.0), go("FakeHouseInterior", 0.0)]));
        assert_eq!(v.squares.keys().collect::<Vec<_>>(), [&(0, 0)]);
        let mut all: Vec<&str> = v.models.keys().map(String::as_str).collect();
        all.sort_unstable();
        assert_eq!(all, ["alive:00000831:00000A91", "meshes\\fake\\barrel.nif", "meshes\\fake\\door.nif", "meshes\\fake\\room.nif"]);
        // The room is seen from within: its floor, and its wall towards us.
        assert!(v.floor(Vec3::new(10.0, 10.0, 0.0), 100.0).unwrap().abs() < 0.1);
    }

    #[test]
    fn one_comes_in_by_the_door() {
        let place = |kind, cell: &str, at| Place { kind, cell: cell.into(), name: String::new(), edid: String::new(), at };
        let v = views(hear(vec![Ask::Open(place(Kind::Interior, "FakeHouseInterior", None))]));
        assert_eq!((v.inside, v.cell.as_str(), v.camera.eye.round()), (true, "FakeHouseInterior", Vec3::new(0.0, -200.0, 110.0)));
        let v = views(hear(vec![Ask::Open(place(Kind::Outdoors, "FakeWasteland", Some([2048.0, 1000.0, f32::NAN])))]));
        assert!(!v.inside && v.camera.eye.z > 100.0 && v.camera.eye.y < 1000.0);
    }

    #[test]
    fn an_authors_npc_has_its_own_clothes() {
        let body = |wear: &[&str]| Ask::Body { edid: fake::GUARD.into(), wear: wear.iter().map(|w| w.to_string()).collect() };
        let v = views(hear(vec![body(&[]), body(&["FakePistol"]), Ask::Body { edid: "Nobody".into(), wear: vec![] }]));
        let has = |name: &str, t: &str| v.model(name).unwrap().textures().any(|x| x.ends_with(t));
        assert!(has("own:fakeguard:", "coat.dds"));
        // It has only what it was given, and that is no clothes.
        assert!(has("own:fakeguard:fakepistol", "skin.dds") && !has("own:fakeguard:fakepistol", "coat.dds"));
        assert!(v.body_problem("own:nobody:").is_some());
    }

    /// §26.294: what the server puts at a point is seen there, and a thing of the game's is
    /// known by its reference.
    #[test]
    fn a_base_is_shown_by_its_editor_id() {
        let go = Ask::Go { cell: "FakeHouseInterior".into(), at: [0.0; 2], reach: 1, grass: false, far: false };
        let v = views(hear(vec![Ask::Thing("FAKEBARREL".into()), Ask::Thing("Nothing".into()), go]));
        assert_eq!(v.model(&world::own_thing("FakeBarrel")).unwrap().high.z, 80.0);
        assert!(v.model("thing:nothing").is_none());
        // From within the room: its ceiling is at 240.
        let t = v.thing_at(Vec3::new(-180.0, 160.0, 200.0), -Vec3::Z, 1000.0).unwrap();
        assert_eq!((t.what.as_str(), &t.sig, t.reference, t.name.as_ref()), ("FakeBarrel", b"STAT", 0xA92, None));
    }

    #[test]
    fn an_authors_container_is_shown_as_the_game_has_it() {
        let go = Ask::Go { cell: "FakeHouseInterior".into(), at: [0.0; 2], reach: 1, grass: false, far: false };
        let v = views(hear(vec![Ask::Chest("FakeCrate".into()), go, Ask::Chest("Nothing".into())]));
        let m = v.model("chest:fakecrate").expect("it stays while the camera goes elsewhere");
        assert!((m.high.z - 80.0).abs() < 0.1 && m.textures().any(|t| t.ends_with("barrel.dds")));
        assert!(v.body_problem("chest:fakecrate").is_none() && v.body_problem("chest:nothing").is_some());
    }

    /// Not a check: the fake game in the folder `NVF_EDITOR_FAKE`, to look at the window with.
    #[test]
    #[ignore = "writes the fake game for a person to look at"]
    fn write_the_fake_game() {
        fake::write(std::path::Path::new(&std::env::var("NVF_EDITOR_FAKE").unwrap()));
    }
}
