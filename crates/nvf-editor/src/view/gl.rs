//! Drawing the world into a picture the window shows: the models and textures the view was
//! told, on the graphics card, with one light from above. Plain on purpose: it is for
//! seeing where things are, not how the game lights them.

use super::model::{Image, Look, Model, Vertex};
use eframe::glow::{self, HasContext};
use fnv_dds::Format;
use fnv_pbr::shape::NifAlpha;
use glam::{Affine3A, Mat4, Vec3};
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

/// One of a model, where it stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stood {
    pub at: Affine3A,
    /// A colour laid over it, and how much of it.
    pub over: [f32; 4],
}

/// From where, and how.
#[derive(Debug, Clone, Copy)]
pub struct Shot {
    pub eye: Vec3,
    /// Of the world with the eye in its middle.
    pub clip: Mat4,
    pub sky: [f32; 3],
    /// Everything is lost in the sky at this distance; none is not.
    pub fog: Option<f32>,
}

const VERTEX: &str = r"
layout(location = 0) in vec3 at;
layout(location = 1) in vec3 normal;
layout(location = 2) in vec2 uv;
layout(location = 3) in vec4 color;
layout(location = 4) in vec4 row0;
layout(location = 5) in vec4 row1;
layout(location = 6) in vec4 row2;
layout(location = 7) in vec4 over;
uniform mat4 clip;
invariant gl_Position;
out vec3 v_at;
out vec3 v_normal;
out vec2 v_uv;
out vec4 v_color;
out vec4 v_over;
void main() {
    vec4 p = vec4(at, 1.0);
    v_at = vec3(dot(row0, p), dot(row1, p), dot(row2, p));
    v_normal = vec3(dot(row0.xyz, normal), dot(row1.xyz, normal), dot(row2.xyz, normal));
    v_uv = uv;
    v_color = color;
    v_over = over;
    gl_Position = clip * vec4(v_at, 1.0);
}
";

const FRAGMENT: &str = r"
in vec3 v_at;
in vec3 v_normal;
in vec2 v_uv;
in vec4 v_color;
in vec4 v_over;
uniform sampler2D picture;
uniform vec4 tint;
uniform vec3 sky;
uniform float fog;
uniform float cut;
uniform float unlit;
uniform float solid;
out vec4 color;
void main() {
    vec4 t = texture(picture, v_uv) * v_color * vec4(tint.rgb, 1.0);
    if (t.a < cut) discard;
    vec3 n = normalize(v_normal + vec3(0.0, 0.0, 1e-5));
    if (!gl_FrontFacing) n = -n;
    float light = 0.62 + 0.16 * n.z + 0.42 * max(dot(n, vec3(0.36, -0.48, 0.80)), 0.0);
    vec3 c = t.rgb * mix(light, 1.0, unlit);
    c = mix(c, v_over.rgb * mix(light, 1.0, 0.5), v_over.a);
    float far = fog > 0.0 ? smoothstep(0.55, 1.0, length(v_at.xy) / fog) : 0.0;
    color = vec4(mix(c, sky, far), solid > 0.5 ? 1.0 : t.a * tint.a * (1.0 - far));
}
";

struct Drawn {
    look: Look,
    first: i32,
    count: i32,
}

struct Held {
    array: glow::VertexArray,
    buffers: [glow::Buffer; 2],
    meshes: Vec<Drawn>,
    ball: (Vec3, f32),
}

/// The picture drawn into, and what it is drawn through.
struct Screen {
    size: [i32; 2],
    picture: glow::Texture,
    whole: glow::Framebuffer,
    many: glow::Framebuffer,
    layers: [glow::Renderbuffer; 2],
}

pub struct Renderer {
    gl: Arc<glow::Context>,
    program: glow::Program,
    at: HashMap<&'static str, Option<glow::UniformLocation>>,
    stands: glow::Buffer,
    plain: glow::Texture,
    models: HashMap<String, Held>,
    textures: HashMap<String, glow::Texture>,
    coming: VecDeque<(String, Image)>,
    screen: Option<Screen>,
    samples: i32,
    blocks: bool,
    sharp: f32,
}

/// Bytes of textures handed to the card between two pictures: it stays quick to look around
/// while a town comes in.
const A_FRAME: usize = 12 << 20;

/// How a mesh is drawn, for the order: the solid, what lies on it, the glass over all.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Turn {
    Solid,
    Paint,
    Decal,
}

fn bytes<T: Copy>(v: &[T]) -> &[u8] {
    // SAFETY: `T` is `Vertex`, a `u32` or an array of `f32`: plain numbers without gaps.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast(), std::mem::size_of_val(v)) }
}

type Row = [[f32; 4]; 4];

/// The six sides of what the camera sees, as planes the eye is within.
fn sides(clip: &Mat4) -> [glam::Vec4; 6] {
    let r = |i| clip.row(i);
    [r(3) + r(0), r(3) - r(0), r(3) + r(1), r(3) - r(1), r(3) + r(2), r(3) - r(2)].map(|p| p / p.truncate().length().max(1e-12))
}

impl Renderer {
    pub fn new(gl: Arc<glow::Context>) -> Result<Renderer, String> {
        let v = gl.version();
        let head = match (v.is_embedded, v.major, v.minor) {
            (true, 3.., _) => "#version 300 es\nprecision highp float;\n",
            (false, 4.., _) | (false, 3, 3..) => "#version 330 core\n",
            _ => return Err(format!("OpenGL {}.{}", v.major, v.minor)),
        };
        // SAFETY: the calls of this module are made on the window's own context, which
        // eframe has made current for the time of a frame.
        unsafe {
            let program = gl.create_program()?;
            for (kind, text) in [(glow::VERTEX_SHADER, VERTEX), (glow::FRAGMENT_SHADER, FRAGMENT)] {
                let s = gl.create_shader(kind)?;
                gl.shader_source(s, &format!("{head}{text}"));
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    return Err(gl.get_shader_info_log(s));
                }
                gl.attach_shader(program, s);
                gl.delete_shader(s);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(gl.get_program_info_log(program));
            }
            let at = ["clip", "tint", "sky", "fog", "cut", "unlit", "solid"].map(|n| (n, gl.get_uniform_location(program, n))).into();
            let has = |n: &str| gl.supported_extensions().contains(n);
            let sharp = if has("GL_EXT_texture_filter_anisotropic") || has("GL_ARB_texture_filter_anisotropic") { gl.get_parameter_f32(glow::MAX_TEXTURE_MAX_ANISOTROPY_EXT).min(8.0) } else { 1.0 };
            let r = Renderer {
                program,
                at,
                stands: gl.create_buffer()?,
                plain: gl.create_texture()?,
                models: HashMap::new(),
                textures: HashMap::new(),
                coming: VecDeque::new(),
                screen: None,
                samples: gl.get_parameter_i32(glow::MAX_SAMPLES).clamp(0, 4),
                blocks: has("GL_EXT_texture_compression_s3tc"),
                sharp,
                gl,
            };
            r.fill(r.plain, &Image { blocks: None, levels: vec![(1, 1, vec![178, 174, 166, 255])] });
            Ok(r)
        }
    }

    pub fn clear(&mut self) {
        let (models, textures): (Vec<String>, Vec<String>) = (self.models.keys().cloned().collect(), self.textures.keys().cloned().collect());
        models.iter().for_each(|m| self.drop_model(m));
        textures.iter().for_each(|t| self.drop_texture(t));
        self.coming.clear();
    }

    pub fn put_texture(&mut self, name: String, i: Image) {
        self.coming.push_back((name, i));
    }

    pub fn drop_texture(&mut self, name: &str) {
        self.coming.retain(|c| c.0 != name);
        if let Some(t) = self.textures.remove(name) {
            unsafe { self.gl.delete_texture(t) };
        }
    }

    pub fn drop_model(&mut self, name: &str) {
        if let Some(m) = self.models.remove(name) {
            unsafe {
                self.gl.delete_vertex_array(m.array);
                m.buffers.iter().for_each(|b| self.gl.delete_buffer(*b));
            }
        }
    }

    pub fn put_model(&mut self, name: String, m: &Model) -> Result<(), String> {
        self.drop_model(&name);
        let gl = &self.gl;
        let mut vertices: Vec<Vertex> = Vec::new();
        let mut corners: Vec<u32> = Vec::new();
        let mut meshes = Vec::new();
        for mesh in &m.meshes {
            let base = vertices.len() as u32;
            let first = corners.len() as i32 * 4;
            vertices.extend(&mesh.vertices);
            corners.extend(mesh.triangles.iter().flatten().map(|i| i + base));
            meshes.push(Drawn { look: mesh.look.clone(), first, count: mesh.triangles.len() as i32 * 3 });
        }
        unsafe {
            let array = gl.create_vertex_array()?;
            let buffers = [gl.create_buffer()?, gl.create_buffer()?];
            gl.bind_vertex_array(Some(array));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffers[0]));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&vertices), glow::STATIC_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(buffers[1]));
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes(&corners), glow::STATIC_DRAW);
            let one = size_of::<Vertex>() as i32;
            for (i, n, kind, whole, from) in [(0, 3, glow::FLOAT, false, 0), (1, 3, glow::FLOAT, false, 12), (2, 2, glow::FLOAT, false, 24), (3, 4, glow::UNSIGNED_BYTE, true, 32)] {
                gl.enable_vertex_attrib_array(i);
                gl.vertex_attrib_pointer_f32(i, n, kind, whole, one, from);
            }
            for i in 4..8 {
                gl.enable_vertex_attrib_array(i);
                gl.vertex_attrib_divisor(i, 1);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            self.models.insert(name, Held { array, buffers, meshes, ball: m.ball() });
        }
        Ok(())
    }

    fn fill(&self, t: glow::Texture, i: &Image) {
        let gl = &self.gl;
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            let kind = match i.blocks {
                Some(Format::Dxt1) => glow::COMPRESSED_RGBA_S3TC_DXT1_EXT,
                Some(Format::Dxt3) => glow::COMPRESSED_RGBA_S3TC_DXT3_EXT,
                _ => glow::COMPRESSED_RGBA_S3TC_DXT5_EXT,
            } as i32;
            for (n, (w, h, b)) in i.levels.iter().enumerate() {
                let (n, w, h) = (n as i32, *w as i32, *h as i32);
                if i.blocks.is_some() {
                    gl.compressed_tex_image_2d(glow::TEXTURE_2D, n, kind, w, h, 0, b.len() as i32, b);
                } else {
                    gl.tex_image_2d(glow::TEXTURE_2D, n, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(Some(b)));
                }
            }
            let mut last = i.levels.len() as i32 - 1;
            let (w, h, _) = i.levels[0];
            if last == 0 && i.blocks.is_none() && w.max(h) > 1 {
                gl.generate_mipmap(glow::TEXTURE_2D);
                last = w.max(h).ilog2() as i32;
            }
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, last);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, if last > 0 { glow::LINEAR_MIPMAP_LINEAR } else { glow::LINEAR } as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::REPEAT as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::REPEAT as i32);
            if self.sharp > 1.0 {
                gl.tex_parameter_f32(glow::TEXTURE_2D, glow::TEXTURE_MAX_ANISOTROPY_EXT, self.sharp);
            }
        }
    }

    /// Hand the card some of the textures waiting; whether more wait.
    fn take_in(&mut self) -> bool {
        let mut sent = 0;
        while sent < A_FRAME {
            let Some((name, i)) = self.coming.pop_front() else { break };
            let whole = if self.blocks { Some(i) } else { i.plain() };
            let Some(i) = whole else { continue };
            sent += i.bytes();
            let Ok(t) = (unsafe { self.gl.create_texture() }) else { break };
            self.fill(t, &i);
            if let Some(old) = self.textures.insert(name, t) {
                unsafe { self.gl.delete_texture(old) };
            }
        }
        !self.coming.is_empty()
    }

    fn screen(&mut self, size: [i32; 2]) -> Result<(), String> {
        if self.screen.as_ref().is_some_and(|s| s.size == size) {
            return Ok(());
        }
        let gl = &self.gl;
        unsafe {
            let s = match self.screen.take() {
                Some(s) => Screen { size, ..s },
                None => Screen {
                    size,
                    picture: gl.create_texture()?,
                    whole: gl.create_framebuffer()?,
                    many: gl.create_framebuffer()?,
                    layers: [gl.create_renderbuffer()?, gl.create_renderbuffer()?],
                },
            };
            let [w, h] = size;
            gl.bind_texture(glow::TEXTURE_2D, Some(s.picture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, w, h, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            for (k, v) in [(glow::TEXTURE_MIN_FILTER, glow::LINEAR), (glow::TEXTURE_MAG_FILTER, glow::LINEAR), (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE), (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE)] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, k, v as i32);
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(s.whole));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(s.picture), 0);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(s.many));
            for (layer, format, to) in [(s.layers[0], glow::RGBA8, glow::COLOR_ATTACHMENT0), (s.layers[1], glow::DEPTH_COMPONENT24, glow::DEPTH_ATTACHMENT)] {
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(layer));
                gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, self.samples, format, w, h);
                gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, to, glow::RENDERBUFFER, Some(layer));
            }
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            let whole = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            self.screen = Some(s);
            if !whole {
                return Err(format!("no picture of {w}x{h}"));
            }
        }
        Ok(())
    }

    /// Draw all that stands into the picture of `size`; it, and whether there is more to
    /// come of what is on the card's way.
    pub fn draw<'a>(&mut self, size: [i32; 2], shot: &Shot, stood: impl Iterator<Item = (&'a str, &'a [Stood])>) -> Result<(glow::Texture, bool), String> {
        let gl = self.gl.clone();
        let size = size.map(|s| s.clamp(1, 8192));
        // SAFETY: as in `new`. What egui's own painter does not set again is put back.
        unsafe {
            let before = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
            let drawn = self.all(&gl, size, shot, stood);
            gl.bind_framebuffer(glow::FRAMEBUFFER, before);
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::POLYGON_OFFSET_FILL);
            gl.depth_mask(true);
            drawn
        }
    }

    unsafe fn all<'a>(&mut self, gl: &glow::Context, size: [i32; 2], shot: &Shot, stood: impl Iterator<Item = (&'a str, &'a [Stood])>) -> Result<(glow::Texture, bool), String> {
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            let more = self.take_in();
            self.screen(size)?;
            let s = self.screen.as_ref().expect("made above");
            // Who is in sight, each model's own one after another.
            let sides = sides(&shot.clip);
            let mut rows: Vec<Row> = Vec::new();
            let mut seen: Vec<(&Held, usize, usize)> = Vec::new();
            let mut glass: Vec<(f32, &Drawn, &Held, usize)> = Vec::new();
            for (name, stood) in stood {
                let Some(m) = self.models.get(name) else { continue };
                let first = rows.len();
                for t in stood {
                    let at = Vec3::from(t.at.translation) - shot.eye;
                    let grown = Vec3::from(t.at.matrix3.x_axis).length();
                    let middle = Vec3::from(t.at.matrix3 * glam::Vec3A::from(m.ball.0)) + at;
                    let r = m.ball.1 * grown;
                    let away = middle.length();
                    let small = r < away * 0.0015;
                    if small || shot.fog.is_some_and(|f| away - r > f) || sides.iter().any(|p| p.truncate().dot(middle) + p.w < -r) {
                        continue;
                    }
                    for d in m.meshes.iter().filter(|d| d.look.over() && !d.look.paint) {
                        glass.push((away, d, m, rows.len()));
                    }
                    let [x, y, z] = [t.at.matrix3.row(0), t.at.matrix3.row(1), t.at.matrix3.row(2)];
                    rows.push([[x.x, x.y, x.z, at.x], [y.x, y.y, y.z, at.y], [z.x, z.y, z.z, at.z], t.over]);
                }
                if rows.len() > first {
                    seen.push((m, first, rows.len() - first));
                }
            }
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(s.many));
            gl.viewport(0, 0, size[0], size[1]);
            gl.disable(glow::SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            let [r, g, b] = shot.sky;
            gl.clear_color(r, g, b, 1.0);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.front_face(glow::CCW);
            gl.cull_face(glow::BACK);
            gl.disable(glow::BLEND);
            gl.disable(glow::STENCIL_TEST);
            if !self.gl.version().is_embedded {
                gl.disable(glow::FRAMEBUFFER_SRGB);
            }
            gl.use_program(Some(self.program));
            let at = |n: &str| self.at[n].as_ref();
            gl.uniform_matrix_4_f32_slice(at("clip"), false, &shot.clip.to_cols_array());
            gl.uniform_3_f32(at("sky"), r, g, b);
            gl.uniform_1_f32(at("fog"), shot.fog.unwrap_or(0.0));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.stands));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&rows), glow::STREAM_DRAW);
            for turn in [Turn::Solid, Turn::Paint, Turn::Decal] {
                let paint = turn == Turn::Paint;
                gl.depth_mask(!paint);
                if turn == Turn::Decal {
                    gl.enable(glow::POLYGON_OFFSET_FILL);
                    gl.polygon_offset(-1.0, -4.0);
                }
                for (m, first, n) in &seen {
                    let mine = |d: &&Drawn| match turn {
                        Turn::Paint => d.look.paint,
                        Turn::Solid => !d.look.over() && !d.look.decal,
                        Turn::Decal => !d.look.over() && d.look.decal,
                    };
                    self.meshes(gl, m, m.meshes.iter().filter(mine), *first, *n as i32);
                }
            }
            gl.disable(glow::POLYGON_OFFSET_FILL);
            gl.depth_mask(false);
            glass.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (_, d, m, i) in glass {
                self.meshes(gl, m, std::iter::once(d), i, 1);
            }
            gl.disable(glow::BLEND);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(s.many));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(s.whole));
            let [w, h] = size;
            gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, glow::COLOR_BUFFER_BIT, glow::NEAREST);
            Ok((s.picture, more))
        }
    }

    unsafe fn meshes<'a>(&self, gl: &glow::Context, m: &Held, meshes: impl Iterator<Item = &'a Drawn>, first: usize, n: i32) {
        let mut bound = false;
        for d in meshes {
            unsafe {
                if !bound {
                    bound = true;
                    gl.bind_vertex_array(Some(m.array));
                    let one = size_of::<Row>() as i32;
                    for i in 0..4 {
                        gl.vertex_attrib_pointer_f32(4 + i, 4, glow::FLOAT, false, one, first as i32 * one + i as i32 * 16);
                    }
                }
                let l = &d.look;
                let at = |n: &str| self.at[n].as_ref();
                let texture = l.texture.as_ref().and_then(|t| self.textures.get(t)).copied().unwrap_or(self.plain);
                gl.bind_texture(glow::TEXTURE_2D, Some(texture));
                gl.uniform_4_f32(at("tint"), l.tint[0], l.tint[1], l.tint[2], l.opacity);
                gl.uniform_1_f32(at("unlit"), f32::from(u8::from(l.unlit)));
                gl.uniform_1_f32(at("cut"), if let NifAlpha::Mask(c) = l.alpha { c.max(0.004) } else { 0.0 });
                let over = l.over() || l.paint;
                gl.uniform_1_f32(at("solid"), f32::from(u8::from(!over)));
                if over {
                    gl.enable(glow::BLEND);
                    gl.blend_equation(glow::FUNC_ADD);
                    match l.alpha {
                        NifAlpha::Add => gl.blend_func(glow::SRC_ALPHA, glow::ONE),
                        NifAlpha::Multiply => gl.blend_func(glow::DST_COLOR, glow::ZERO),
                        _ => gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA),
                    }
                } else {
                    gl.disable(glow::BLEND);
                }
                if l.two_sided { gl.disable(glow::CULL_FACE) } else { gl.enable(glow::CULL_FACE) }
                gl.draw_elements_instanced(glow::TRIANGLES, d.count, glow::UNSIGNED_INT, d.first, n);
            }
        }
    }
}
