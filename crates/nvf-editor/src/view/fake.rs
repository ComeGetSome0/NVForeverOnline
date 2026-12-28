//! A small game of its own for the tests and for looking at the window without the real one:
//! a plugin, models and textures written here, nothing of the game's data. A town of boxes
//! on hills, a house one can go into, two people.

use fnv_esm::raw::{write_subrecords, Subrecord};
use glam::{Affine3A, Mat3, Quat, Vec3};
use std::path::Path;

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn z(s: &str) -> Vec<u8> {
    cat(&[s.as_bytes(), &[0]])
}

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord { sig: *sig, data, extended: false }
}

fn flagged(sig: &[u8; 4], id: u32, flags: u32, subs: &[Subrecord]) -> Vec<u8> {
    let p = write_subrecords(subs);
    cat(&[sig, &(p.len() as u32).to_le_bytes(), &flags.to_le_bytes(), &id.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &p])
}

fn record(sig: &[u8; 4], id: u32, subs: &[Subrecord]) -> Vec<u8> {
    flagged(sig, id, 0, subs)
}

fn group(label: [u8; 4], kind: i32, body: &[u8]) -> Vec<u8> {
    cat(&[b"GRUP", &((24 + body.len()) as u32).to_le_bytes(), &label, &kind.to_le_bytes(), &[0; 8], body])
}

fn form(x: u32) -> Vec<u8> {
    x.to_le_bytes().to_vec()
}

fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A reference: its number, what it is, where it stands and how it is turned.
struct Ref {
    id: u32,
    base: u32,
    at: [f32; 3],
    yaw: f32,
    sig: &'static [u8; 4],
    flags: u32,
    more: Vec<Subrecord>,
}

fn one(id: u32, base: u32, at: [f32; 3], yaw: f32) -> Ref {
    Ref { id, base, at, yaw, sig: b"REFR", flags: 0, more: Vec::new() }
}

impl Ref {
    fn bytes(self) -> Vec<u8> {
        let mut subs = vec![sub(b"NAME", form(self.base))];
        subs.extend(self.more);
        subs.push(sub(b"DATA", floats(&[self.at[0], self.at[1], self.at[2], 0.0, 0.0, self.yaw.to_radians()])));
        flagged(self.sig, self.id, self.flags, &subs)
    }
}

const HOUSE: u32 = 0x800;
const BARREL: u32 = 0x801;
const CRATE: u32 = 0x840;
const FENCE: u32 = 0x802;
const PANE: u32 = 0x803;
const ROOM: u32 = 0x804;
const DOOR: u32 = 0x805;
const HIDDEN: u32 = 0x806;
const SAND: u32 = 0x810;
const GRASS: u32 = 0x811;
const BUSH: u32 = 0x816;
const WEED: u32 = 0x817;
const RACE: u32 = 0x820;
const COAT: u32 = 0x821;
const WORLD: u32 = 0x900;
const INSIDE: u32 = 0x901;
pub const GUARD: &str = "FakeGuard";

/// The hills of the fake land.
fn hill(x: f32, y: f32) -> f32 {
    let flat = ((x - 2048.0).hypot(y - 2048.0) / 3000.0 - 0.6).clamp(0.0, 1.0);
    ((x * 0.0011).sin() * 300.0 + (y * 0.0009).cos() * 260.0) * flat
}

fn land(id: u32, cx: i32, cy: i32) -> Vec<u8> {
    let step = 4096.0 / 32.0;
    let at = |r: usize, c: usize| (hill(cx as f32 * 4096.0 + c as f32 * step, cy as f32 * 4096.0 + r as f32 * step) / 8.0).round() as i32;
    let mut vhgt = floats(&[at(0, 0) as f32]);
    let mut normals = Vec::new();
    for r in 0..33 {
        for c in 0..33 {
            let before = match (r, c) {
                (0, 0) => at(0, 0),
                (_, 0) => at(r - 1, 0),
                _ => at(r, c - 1),
            };
            vhgt.push((at(r, c) - before).clamp(-127, 127) as i8 as u8);
            let (x, y) = (cx as f32 * 4096.0 + c as f32 * step, cy as f32 * 4096.0 + r as f32 * step);
            let n = Vec3::new(hill(x - 8.0, y) - hill(x + 8.0, y), hill(x, y - 8.0) - hill(x, y + 8.0), 16.0).normalize() * 127.0;
            normals.extend([n.x as i8 as u8, n.y as i8 as u8, n.z as i8 as u8]);
        }
    }
    vhgt.extend([0; 3]);
    let layer = |t: u32, q: u8, n: i16| cat(&[&t.to_le_bytes(), &[q, 0], &n.to_le_bytes()]);
    let mut subs = vec![sub(b"DATA", form(7)), sub(b"VNML", normals), sub(b"VHGT", vhgt)];
    for q in 0..4u8 {
        subs.push(sub(b"BTXT", layer(SAND, q, -1)));
        subs.push(sub(b"ATXT", layer(GRASS, q, 0)));
        let mut alpha = Vec::new();
        for i in 0..289u16 {
            let (r, c) = (f32::from(i / 17) + f32::from(q / 2) * 16.0, f32::from(i % 17) + f32::from(q % 2) * 16.0);
            let a = ((r * 0.5).sin() * (c * 0.45).cos()).clamp(0.0, 1.0);
            if a > 0.0 {
                alpha.extend(cat(&[&i.to_le_bytes(), &[0; 2], &a.to_le_bytes()]));
            }
        }
        subs.push(sub(b"VTXT", alpha));
    }
    record(b"LAND", id, &subs)
}

fn race_part(index: u32, model: &str, icon: &str) -> [Subrecord; 3] {
    [sub(b"INDX", form(index)), sub(b"MODL", z(model)), sub(b"ICON", z(icon))]
}

fn plugin() -> Vec<u8> {
    let hedr = cat(&[&1.34f32.to_le_bytes(), &0i32.to_le_bytes(), &0x1000u32.to_le_bytes()]);
    let mut out = flagged(b"TES4", 0, 1, &[sub(b"HEDR", hedr)]);
    let top = |sig: &[u8; 4], body: &[Vec<u8>]| group(*sig, 0, &body.concat());
    let textured = |id: u32, name: &str, path: &str| record(b"TXST", id, &[sub(b"EDID", z(name)), sub(b"TX00", z(path))]);
    out.extend(top(b"TXST", &[textured(SAND + 2, "FakeSandT", "landscape\\sand.dds"), textured(GRASS + 2, "FakeGrassT", "landscape\\grass.dds")]));
    let ltex = |id: u32, name: &str| {
        let mut subs = vec![sub(b"EDID", z(name)), sub(b"TNAM", form(id + 2))];
        if id == GRASS {
            subs.push(sub(b"GNAM", form(WEED)));
        }
        record(b"LTEX", id, &subs)
    };
    // Density, slopes, water, how far apart and how high.
    let weed = cat(&[&[70, 0, 60, 0], &0u16.to_le_bytes(), &[0; 2], &form(0), &floats(&[40.0, 0.4, 0.3, 10.0]), &[6, 0, 0, 0]]);
    out.extend(top(b"GRAS", &[record(b"GRAS", WEED, &[sub(b"EDID", z("FakeWeed")), sub(b"MODL", z("fake\\weed.nif")), sub(b"DATA", weed)])]));
    let bush = [sub(b"EDID", z("FakeBush")), sub(b"MODL", z("fakebush.spt")), sub(b"ICON", z("fakeleaf.dds")), sub(b"CNAM", floats(&[0.0, 0.0, 0.0, 0.6, 0.5, 0.0, 1.0, 1.0])), sub(b"BNAM", floats(&[420.0, 420.0]))];
    out.extend(top(b"TREE", &[record(b"TREE", BUSH, &bush)]));
    out.extend(top(b"LTEX", &[ltex(SAND, "FakeSand"), ltex(GRASS, "FakeGrass")]));
    let stat = |id: u32, name: &str, model: &str| record(b"STAT", id, &[sub(b"EDID", z(name)), sub(b"MODL", z(model))]);
    out.extend(top(b"STAT", &[stat(HOUSE, "FakeHouse", "fake\\house.nif"), stat(BARREL, "FakeBarrel", "fake\\barrel.nif"), stat(FENCE, "FakeFence", "fake\\fence.nif"), stat(PANE, "FakePane", "fake\\pane.nif"), stat(ROOM, "FakeRoom", "fake\\room.nif"), stat(HIDDEN, "FakeMarker", "markers\\marker_x.nif")]));
    out.extend(top(b"CONT", &[record(b"CONT", CRATE, &[sub(b"EDID", z("FakeCrate")), sub(b"FULL", z("Crate")), sub(b"MODL", z("fake\\barrel.nif")), sub(b"DATA", vec![0; 5])])]));
    out.extend(top(b"DOOR", &[record(b"DOOR", DOOR, &[sub(b"EDID", z("FakeDoor")), sub(b"MODL", z("fake\\door.nif"))])]));
    // The people: a race of a body and a head, and a coat for one of them.
    let mut race = vec![sub(b"EDID", z("FakeRace")), sub(b"DATA", cat(&[&[0; 16], &floats(&[1.0, 1.0, 1.0, 1.0]), &form(0)])), sub(b"NAM0", vec![]), sub(b"MNAM", vec![])];
    race.extend(race_part(0, "fake\\head.nif", "fake\\face.dds"));
    race.push(sub(b"FNAM", vec![]));
    race.extend(race_part(0, "fake\\head.nif", "fake\\face.dds"));
    race.extend([sub(b"NAM1", vec![]), sub(b"MNAM", vec![])]);
    race.extend(race_part(0, "fake\\body.nif", "fake\\skin.dds"));
    race.push(sub(b"FNAM", vec![]));
    race.extend(race_part(0, "fake\\body.nif", "fake\\skin.dds"));
    out.extend(top(b"RACE", &[record(b"RACE", RACE, &race)]));
    let coat = [sub(b"EDID", z("FakeCoat")), sub(b"FULL", z("Coat")), sub(b"BMDT", cat(&[&(1u32 << 2).to_le_bytes(), &[0; 4]])), sub(b"MODL", z("fake\\coat.nif")), sub(b"DATA", vec![0; 12]), sub(b"DNAM", vec![0; 12])];
    out.extend(top(b"ARMO", &[record(b"ARMO", COAT, &coat)]));
    let acbs = || sub(b"ACBS", cat(&[&form(0), &[0; 4], &1u16.to_le_bytes(), &[0; 4], &100u16.to_le_bytes(), &[0; 8]]));
    let npc = |id: u32, edid: &str, name: &str, coat: bool| {
        let mut subs = vec![sub(b"EDID", z(edid)), sub(b"FULL", z(name)), sub(b"MODL", z("fake\\skeleton.nif")), acbs()];
        if coat {
            subs.push(sub(b"CNTO", cat(&[&form(COAT), &form(1)])));
        }
        subs.push(sub(b"RNAM", form(RACE)));
        record(b"NPC_", id, &subs)
    };
    out.extend(top(b"NPC_", &[npc(0x830, GUARD, "Guard", true), npc(0x831, "FakeSettler", "Settler", false)]));
    // The house from the inside.
    let gate = |to: u32, at: [f32; 3], yaw: f32| sub(b"XTEL", cat(&[&form(to), &floats(&[at[0], at[1], at[2], 0.0, 0.0, yaw]), &form(0)]));
    let way_in = Ref { more: vec![gate(0xA81, [0.0, -200.0, 0.0], 0.0)], ..one(0xA80, DOOR, [2048.0, 1744.0, 0.0], 0.0) };
    let way_out = Ref { more: vec![gate(0xA80, [2048.0, 1600.0, 0.0], std::f32::consts::PI)], ..one(0xA81, DOOR, [0.0, -250.0, 0.0], 0.0) };
    let settler = Ref { sig: b"ACHR", ..one(0xA91, 0x831, [120.0, 60.0, 0.0], 200.0) };
    let room = [one(0xA90, ROOM, [0.0; 3], 0.0), way_out, one(0xA92, BARREL, [-180.0, 160.0, 0.0], 0.0), settler].map(Ref::bytes).concat();
    let inside = cat(&[&record(b"CELL", INSIDE, &[sub(b"EDID", z("FakeHouseInterior")), sub(b"FULL", z("Old House")), sub(b"DATA", vec![1])]), &group(INSIDE.to_le_bytes(), 6, &group(INSIDE.to_le_bytes(), 9, &room))]);
    out.extend(group(*b"CELL", 0, &group([0; 4], 2, &group([0; 4], 3, &inside))));
    // The town and the hills around it.
    let mut persistent = vec![Ref { more: vec![sub(b"XMRK", vec![]), sub(b"FNAM", vec![1]), sub(b"FULL", z("Fake Town")), sub(b"TNAM", vec![2, 0])], ..one(0xA00, 0x10, [2048.0, 1200.0, 0.0], 0.0) }, way_in];
    persistent.push(Ref { sig: b"ACHR", ..one(0xA01, 0x830, [2300.0, 1500.0, 0.0], 190.0) });
    let home = 0x910u32;
    let mut body = cat(&[&record(b"CELL", home, &[sub(b"DATA", vec![0]), sub(b"XCLC", vec![0; 12])]), &group(home.to_le_bytes(), 6, &group(home.to_le_bytes(), 8, &persistent.into_iter().map(Ref::bytes).collect::<Vec<_>>().concat()))]);
    let mut squares = Vec::new();
    let mut id = 0xB00;
    for (cx, cy) in (-3..4).flat_map(|x| (-3..4).map(move |y| (x, y))) {
        let cell = 0x920 + ((cx + 3) * 8 + cy + 3) as u32;
        let mut subs = vec![sub(b"DATA", vec![2]), sub(b"XCLC", cat(&[&i32::to_le_bytes(cx), &i32::to_le_bytes(cy), &form(0)]))];
        if (cx, cy) == (0, 0) {
            subs.insert(0, sub(b"EDID", z("FakeTown01")));
        }
        let mut refs = Vec::new();
        let mut put = |base: u32, x: f32, y: f32, yaw: f32| {
            id += 1;
            refs.push(one(id, base, [x, y, hill(x, y)], yaw));
        };
        if (cx, cy) == (0, 0) {
            put(HOUSE, 2048.0, 2048.0, 0.0);
            put(HOUSE, 3000.0, 2500.0, 40.0);
            put(PANE, 1500.0, 1500.0, 20.0);
            for i in 0..6 {
                put(FENCE, 1100.0 + i as f32 * 128.0, 1100.0, 0.0);
            }
            put(HIDDEN, 2048.0, 1500.0, 0.0);
            put(BUSH, 1500.0, 2500.0, 0.0);
            put(BUSH, 2700.0, 1300.0, 70.0);
        }
        for i in 0..5 {
            let a = (cx * 7 + cy * 13 + i * 5) as f32;
            put(BARREL, cx as f32 * 4096.0 + 2048.0 + (a * 1.7).sin() * 1700.0, cy as f32 * 4096.0 + 2048.0 + (a * 2.3).cos() * 1700.0, a * 30.0);
        }
        // One that a quest would bring.
        refs.push(Ref { flags: 0x800, ..one(0xF00 + cell, HOUSE, [cx as f32 * 4096.0 + 1000.0, cy as f32 * 4096.0 + 3000.0, 0.0], 0.0) });
        let refs: Vec<u8> = refs.into_iter().flat_map(Ref::bytes).collect();
        squares.extend(cat(&[&record(b"CELL", cell, &subs), &group(cell.to_le_bytes(), 6, &group(cell.to_le_bytes(), 9, &cat(&[&land(0xC00 + cell, cx, cy), &refs])))]));
    }
    body.extend(group([0; 4], 4, &group([0; 4], 5, &squares)));
    let world = record(b"WRLD", WORLD, &[sub(b"EDID", z("FakeWasteland")), sub(b"FULL", z("Fake Wasteland")), sub(b"DNAM", floats(&[0.0, -220.0])), sub(b"DATA", vec![0])]);
    out.extend(group(*b"WRLD", 0, &cat(&[&world, &group(WORLD.to_le_bytes(), 1, &body)])));
    out
}

#[derive(Default)]
struct Nif {
    blocks: Vec<(&'static str, Vec<u8>)>,
    strings: Vec<String>,
}

const NONE: u32 = u32::MAX;

type Quad = [[f32; 3]; 4];

impl Nif {
    fn add(&mut self, kind: &'static str, b: Vec<u8>) -> u32 {
        self.blocks.push((kind, b));
        self.blocks.len() as u32 - 1
    }

    fn string(&mut self, s: &str) -> u32 {
        self.strings.push(s.into());
        self.strings.len() as u32 - 1
    }

    fn av(&mut self, name: &str, at: [f32; 3], turn: Mat3, properties: &[u32]) -> Vec<u8> {
        let name = self.string(name);
        let mut b = [name, 0, NONE, 14].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        b.extend(floats(&at));
        b.extend(floats(&turn.transpose().to_cols_array()));
        b.extend(floats(&[1.0]));
        b.extend(form(properties.len() as u32));
        properties.iter().for_each(|p| b.extend(form(*p)));
        b.extend(form(NONE));
        b
    }

    fn node(&mut self, name: &str, at: [f32; 3], turn: Mat3, children: &[u32]) -> Vec<u8> {
        let mut b = self.av(name, at, turn, &[]);
        b.extend(form(children.len() as u32));
        children.iter().for_each(|c| b.extend(form(*c)));
        b.extend(form(0));
        b
    }

    fn look(&mut self, texture: &str, kind: u32, alpha: Option<(u16, u8)>) -> Vec<u32> {
        let mut set = form(6);
        for i in 0..6 {
            let t = if i == 0 { texture } else { "" };
            set.extend(form(t.len() as u32));
            set.extend(t.as_bytes());
        }
        let set = self.add("BSShaderTextureSet", set);
        let head = [NONE, 0, NONE].iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
        let mut p = cat(&[&head, &1u16.to_le_bytes(), &form(kind), &form(0x8000_0000), &form(1), &floats(&[1.0]), &form(3), &form(set)]);
        p.extend(cat(&[&floats(&[0.0]), &form(0), &floats(&[4.0, 1.0])]));
        let mut out = vec![self.add("BSShaderPPLightingProperty", p)];
        if let Some((flags, cut)) = alpha {
            out.push(self.add("NiAlphaProperty", cat(&[&head, &flags.to_le_bytes(), &[cut]])));
        }
        out
    }

    fn shape(&mut self, name: &str, at: [f32; 3], look: &[u32], quads: &[Quad], skin: u32) -> u32 {
        let n = quads.len() * 4;
        let mut d = cat(&[&form(0), &(n as u16).to_le_bytes(), &[0, 0, 1]]);
        quads.iter().flatten().for_each(|v| d.extend(floats(v)));
        d.extend(cat(&[&1u16.to_le_bytes(), &[1]]));
        for q in quads {
            let [a, b, c, _] = q.map(Vec3::from);
            let n = (b - a).cross(c - a).normalize();
            (0..4).for_each(|_| d.extend(floats(&n.to_array())));
        }
        d.extend(floats(&[0.0, 0.0, 0.0, 100.0]));
        d.push(0);
        for q in quads {
            let [a, b, c, _] = q.map(Vec3::from);
            let (w, h) = ((b - a).length() / 128.0, (c - b).length() / 128.0);
            d.extend(floats(&[0.0, h, w, h, w, 0.0, 0.0, 0.0]));
        }
        d.extend(cat(&[&0u16.to_le_bytes(), &form(NONE), &(quads.len() as u16 * 2).to_le_bytes(), &form(quads.len() as u32 * 6), &[1]]));
        for i in 0..quads.len() as u16 {
            [0, 1, 2, 0, 2, 3].iter().for_each(|k| d.extend((i * 4 + k).to_le_bytes()));
        }
        d.extend(0u16.to_le_bytes());
        let data = self.add("NiTriShapeData", d);
        let mut b = self.av(name, at, Mat3::IDENTITY, look);
        b.extend(cat(&[&form(data), &form(skin), &form(0), &form(0), &[0]]));
        self.add("NiTriShape", b)
    }

    fn bytes(&self) -> Vec<u8> {
        let mut out = b"Gamebryo File Format, Version 20.2.0.7\n".to_vec();
        out.extend(cat(&[&form(0x1402_0007), &[1], &form(11), &form(self.blocks.len() as u32), &form(34), &[1, 0, 1, 0, 1, 0]]));
        let mut kinds: Vec<&str> = Vec::new();
        for (k, _) in &self.blocks {
            if !kinds.contains(k) {
                kinds.push(k);
            }
        }
        let text = |s: &str| cat(&[&form(s.len() as u32), s.as_bytes()]);
        out.extend((kinds.len() as u16).to_le_bytes());
        kinds.iter().for_each(|k| out.extend(text(k)));
        self.blocks.iter().for_each(|(k, _)| out.extend((kinds.iter().position(|t| t == k).unwrap() as u16).to_le_bytes()));
        self.blocks.iter().for_each(|(_, b)| out.extend(form(b.len() as u32)));
        out.extend(cat(&[&form(self.strings.len() as u32), &form(self.strings.iter().map(String::len).max().unwrap_or(0) as u32)]));
        self.strings.iter().for_each(|s| out.extend(text(s)));
        out.extend(form(0));
        self.blocks.iter().for_each(|(_, b)| out.extend(b));
        out.extend(cat(&[&form(1), &form(0)]));
        out
    }
}

/// A box's sides, seen from outside or, `inward`, from within.
fn crate_of(low: [f32; 3], high: [f32; 3], inward: bool) -> Vec<Quad> {
    let [a, b, c] = low;
    let [x, y, z] = high;
    let mut out: Vec<Quad> = vec![
        [[a, b, c], [x, b, c], [x, b, z], [a, b, z]],
        [[x, b, c], [x, y, c], [x, y, z], [x, b, z]],
        [[x, y, c], [a, y, c], [a, y, z], [x, y, z]],
        [[a, y, c], [a, b, c], [a, b, z], [a, y, z]],
        [[a, b, z], [x, b, z], [x, y, z], [a, y, z]],
        [[a, y, c], [x, y, c], [x, b, c], [a, b, c]],
    ];
    if inward {
        out.iter_mut().for_each(|q| q.reverse());
    }
    out
}

/// A name, a texture, its alpha, its quads.
type Part<'a> = (&'a str, &'a str, Option<(u16, u8)>, Vec<Quad>);

fn thing(parts: &[Part]) -> Vec<u8> {
    let mut n = Nif::default();
    n.add("NiNode", Vec::new());
    let mut children = Vec::new();
    for (name, texture, alpha, quads) in parts {
        let look = n.look(texture, 1, *alpha);
        children.push(n.shape(name, [0.0; 3], &look, quads, NONE));
    }
    n.blocks[0].1 = n.node("Scene Root", [0.0; 3], Mat3::IDENTITY, &children);
    n.bytes()
}

/// The head's bone lies on its side, as people's do: its x is up.
fn head_turn() -> Mat3 {
    Mat3::from_cols(Vec3::Z, Vec3::Y, -Vec3::X)
}

fn skeleton() -> Vec<u8> {
    let mut n = Nif::default();
    n.add("NiNode", Vec::new());
    let head = n.node("Bip01 Head", [0.0, 0.0, 50.0], head_turn(), &[]);
    let head = n.add("NiNode", head);
    let spine = n.node("Bip01 Spine", [0.0, 0.0, 60.0], Mat3::IDENTITY, &[head]);
    let spine = n.add("NiNode", spine);
    n.blocks[0].1 = n.node("Scene Root", [0.0; 3], Mat3::IDENTITY, &[spine]);
    n.bytes()
}

/// A body hung on the spine.
fn body(texture: &str, wide: f32) -> Vec<u8> {
    let mut n = Nif::default();
    n.add("NiNode", Vec::new());
    let spine = n.node("Bip01 Spine", [0.0, 0.0, 60.0], Mat3::IDENTITY, &[]);
    let spine = n.add("NiNode", spine);
    let quads = crate_of([-wide, -9.0, 0.0], [wide, 9.0, 108.0], false);
    let unit = cat(&[&floats(&Mat3::IDENTITY.to_cols_array()), &floats(&[0.0, 0.0, 0.0, 1.0])]);
    let mut d = cat(&[&unit, &form(1), &[1], &floats(&Mat3::IDENTITY.to_cols_array()), &floats(&[0.0, 0.0, -60.0, 1.0]), &floats(&[0.0, 0.0, 0.0, 100.0]), &(quads.len() as u16 * 4).to_le_bytes()]);
    for i in 0..quads.len() as u16 * 4 {
        d.extend(cat(&[&i.to_le_bytes(), &floats(&[1.0])]));
    }
    let data = n.add("NiSkinData", d);
    let skin = n.add("NiSkinInstance", [data, NONE, 0, 1, spine].iter().flat_map(|v| v.to_le_bytes()).collect());
    let look = n.look(texture, 14, None);
    let shape = n.shape("Body:0", [0.0; 3], &look, &quads, skin);
    n.blocks[0].1 = n.node("Scene Root", [0.0; 3], Mat3::IDENTITY, &[spine, shape]);
    n.bytes()
}

/// A head in the skeleton's own axes, above its bone, with a nose to see the way it faces.
fn a_head() -> Vec<u8> {
    let mut quads = crate_of([-8.0, -8.0, 0.0], [8.0, 8.0, 20.0], false);
    quads.extend(crate_of([-2.0, 8.0, 8.0], [2.0, 13.0, 12.0], false));
    thing(&[("Head:0", "fake\\face.dds", None, quads)])
}

/// The file of a small tree: a trunk, branches on it, leaves on them (the layout:
/// docs/spec-notes/speedtree.md §2-§4).
fn bush() -> Vec<u8> {
    let mut f = Vec::new();
    let mut put = |tag: u32, data: &[u8]| {
        f.extend(tag.to_le_bytes());
        f.extend(data);
    };
    let text = |s: &str| cat(&[&form(s.len() as u32), s.as_bytes()]);
    put(1000, &text("__IdvSpt_02_"));
    put(1002, &[]);
    put(2000, &text("C:\\fake\\FakeBark.tga"));
    put(2005, &form(7));
    put(1014, &form(3));
    for (length, radius, angle, often) in [([0.5, 0.5], 0.03, [-90.0, -90.0], 24.0), ([0.2, 0.35], 0.01, [20.0, 50.0], 40.0), ([0.0, 0.0], 0.001, [90.0, 90.0], 0.0)] {
        put(1016, &[]);
        for t in 6000..=6007u32 {
            let [low, high] = match t {
                6004 => length,
                6005 => [radius; 2],
                6007 => angle,
                _ => [0.0, 1.0],
            };
            let way = if t == 6006 { "0 1 0.707 -0.707 0.1\n\t1 0 0.707 -0.707 0.1" } else { "0 0 0.707 0.707 0.1\n\t1 1 0.707 0.707 0.1" };
            put(t, &text(&format!("BezierSpline {low}\t{high}\t0\n{{\n\n\t2\n\t{way}\n\n}}\n")));
        }
        put(6008, &form(3));
        put(6009, &form(6));
        for (t, v) in [(6010, 0.2f32), (6011, 1.0), (6012, often), (6013, 2.0), (6014, 5.0)] {
            put(t, &v.to_le_bytes());
        }
        put(6015, &[1]);
        put(6016, &[0]);
        put(6017, &text("BezierSpline 0\t1\t0\n{\n\n\t2\n\t0 0 1 0 0.1\n\t1 1 1 0 0.1\n\n}\n"));
        put(1017, &[]);
    }
    put(1006, &form(1));
    put(1007, &[]);
    put(4003, &text("C:\\fake\\Leaf.dds"));
    put(4004, &floats(&[0.5, 0.25, 0.0]));
    put(4005, &floats(&[0.16, 0.16, 0.0]));
    put(1008, &[]);
    put(10002, &cat(&[&form(1), &floats(&[1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0])]));
    f
}

/// A piece of the land far off, `side` cells from (`x`, `y`) on: its ground, and the water's
/// shape without a picture.
fn far_land(side: i32, x: i32, y: i32) -> Vec<u8> {
    let (x0, y0, step) = (x as f32 * 4096.0, y as f32 * 4096.0, side as f32 * 4096.0 / 8.0);
    let at = |i: i32, j: i32| {
        let (u, v) = (i as f32 * step, j as f32 * step);
        [u, v, hill(x0 + u, y0 + v)]
    };
    let quads = (0..8).flat_map(|i| (0..8).map(move |j| (i, j))).map(|(i, j)| [at(i, j), at(i + 1, j), at(i + 1, j + 1), at(i, j + 1)]).collect::<Vec<Quad>>();
    let s = side as f32 * 4096.0;
    let mut n = Nif::default();
    n.add("NiNode", Vec::new());
    let look = n.look("landscape\\far.dds", 1, None);
    let ground = n.shape("land", [0.0; 3], &look, &quads, NONE);
    let water = n.shape("water", [0.0; 3], &[], &[[[0.0, 0.0, -220.0], [s, 0.0, -220.0], [s, s, -220.0], [0.0, s, -220.0]]], NONE);
    n.blocks[0].1 = n.node("chunk", [x0, y0, 0.0], Mat3::IDENTITY, &[ground, water]);
    n.bytes()
}

/// The big things of four cells a side: a tower in the middle of each.
fn far_things(x: i32, y: i32) -> Vec<u8> {
    let mut n = Nif::default();
    n.add("NiNode", Vec::new());
    let look = n.look("fake\\bricks.dds", 1, None);
    let mut quads = Vec::new();
    let mut cells = form(16);
    for i in 0..16 {
        let (u, v) = ((i / 4) as f32 * 4096.0 + 2048.0, (i % 4) as f32 * 4096.0 + 2048.0);
        let z = hill(x as f32 * 4096.0 + u, y as f32 * 4096.0 + v);
        let tower = crate_of([u - 200.0, v - 200.0, z - 100.0], [u + 200.0, v + 200.0, z + 900.0], false);
        cells.extend(cat(&[&[0], &form(quads.len() as u32 * 6), &form(tower.len() as u32 * 2)]));
        quads.extend(tower);
    }
    let shape = n.shape("things", [0.0; 3], &look, &quads, NONE) as usize;
    n.blocks[shape].0 = "BSSegmentedTriShape";
    n.blocks[shape].1.extend(cells);
    n.blocks[0].1 = n.node("block", [x as f32 * 4096.0, y as f32 * 4096.0, 0.0], Mat3::IDENTITY, &[shape as u32]);
    n.bytes()
}

/// A picture of 64 dots a side, four bytes each, as `of` paints it.
fn dds(of: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut out = vec![0; 128];
    out[..4].copy_from_slice(b"DDS ");
    for (at, v) in [(4, 124u32), (8, 0x100F), (12, 64), (16, 64), (20, 256), (28, 1), (76, 32), (80, 0x41), (88, 32), (92, 0xFF_0000), (96, 0xFF00), (100, 0xFF), (104, 0xFF00_0000), (108, 0x1000)] {
        out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    for (y, x) in (0..64).flat_map(|y| (0..64).map(move |x| (y, x))) {
        let [r, g, b, a] = of(x, y);
        out.extend([b, g, r, a]);
    }
    out
}

/// A picture of one block, squeezed (DXT1): orange.
fn dxt1() -> Vec<u8> {
    let mut out = vec![0; 128];
    out[..4].copy_from_slice(b"DDS ");
    for (at, v) in [(4, 124u32), (8, 0x81007), (12, 4), (16, 4), (20, 8), (28, 1), (76, 32), (80, 4), (108, 0x1000)] {
        out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    out[84..88].copy_from_slice(b"DXT1");
    out.extend([0x00, 0xD3, 0x00, 0x8A, 0x11, 0x44, 0x11, 0x44]);
    out
}

/// Write the fake game into `dir` (a `Data` folder).
pub fn write(dir: &Path) {
    let put = |path: &str, data: Vec<u8>| {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    };
    put("FalloutNV.esm", plugin());
    let roof: Vec<Quad> = vec![
        [[-280.0, -280.0, 260.0], [280.0, -280.0, 260.0], [280.0, 0.0, 400.0], [-280.0, 0.0, 400.0]],
        [[280.0, 280.0, 260.0], [-280.0, 280.0, 260.0], [-280.0, 0.0, 400.0], [280.0, 0.0, 400.0]],
        [[280.0, -280.0, 260.0], [280.0, 280.0, 260.0], [280.0, 0.0, 400.0], [280.0, 0.0, 400.0]],
        [[-280.0, 280.0, 260.0], [-280.0, -280.0, 260.0], [-280.0, 0.0, 400.0], [-280.0, 0.0, 400.0]],
    ];
    put("meshes/fake/house.nif", thing(&[("Walls:0", "fake\\bricks.dds", None, crate_of([-256.0, -300.0, -20.0], [256.0, 256.0, 260.0], false)), ("Roof:0", "fake\\roof.dds", None, roof)]));
    put("meshes/fake/barrel.nif", thing(&[("Barrel:0", "fake\\barrel.dds", None, crate_of([-26.0, -26.0, 0.0], [26.0, 26.0, 80.0], false))]));
    put("meshes/fake/fence.nif", thing(&[("Fence:0", "fake\\fence.dds", Some((0x12EC, 128)), vec![[[-64.0, 0.0, 0.0], [64.0, 0.0, 0.0], [64.0, 0.0, 128.0], [-64.0, 0.0, 128.0]], [[64.0, 1.0, 0.0], [-64.0, 1.0, 0.0], [-64.0, 1.0, 128.0], [64.0, 1.0, 128.0]]])]));
    put("meshes/fake/pane.nif", thing(&[("Pane:0", "fake\\glass.dds", Some((0xED, 0)), crate_of([-128.0, -2.0, 0.0], [128.0, 2.0, 192.0], false))]));
    put("meshes/fake/door.nif", thing(&[("Door:0", "fake\\door.dds", None, crate_of([-48.0, -6.0, 0.0], [48.0, 6.0, 150.0], false))]));
    put("meshes/fake/room.nif", thing(&[("Room:0", "fake\\bricks.dds", None, crate_of([-256.0, -256.0, 0.0], [256.0, 256.0, 240.0], true))]));
    put("meshes/fake/skeleton.nif", skeleton());
    put("meshes/fake/body.nif", body("fake\\skin.dds", 16.0));
    put("meshes/fake/coat.nif", body("fake\\coat.dds", 19.0));
    put("meshes/fake/head.nif", a_head());
    let blades = vec![[[-22.0, 0.0, 0.0], [22.0, 0.0, 0.0], [22.0, 0.0, 34.0], [-22.0, 0.0, 34.0]], [[0.0, -22.0, 0.0], [0.0, 22.0, 0.0], [0.0, 22.0, 34.0], [0.0, -22.0, 34.0]]];
    put("meshes/fake/weed.nif", thing(&[("Weed:0", "fake\\weed.dds", Some((0x12EC, 100)), blades)]));
    put("trees/fakebush.spt", bush());
    for side in [4, 8, 16] {
        for (x, y) in (-16..16).step_by(side as usize).flat_map(|x| (-16..16).step_by(side as usize).map(move |y| (x, y))) {
            put(&format!("meshes/landscape/lod/fakewasteland/fakewasteland.level{side}.x{x}.y{y}.nif"), far_land(side, x, y));
            if side == 4 {
                put(&format!("meshes/landscape/lod/fakewasteland/blocks/fakewasteland.level4.x{x}.y{y}.nif"), far_things(x, y));
            }
        }
    }
    let spot = |x: u32, y: u32| ((x * 7919 + y * 104_729) ^ (x * y * 31)) % 23;
    let plain = |r: u32, g: u32, b: u32| dds(move |x, y| [r + spot(x, y), g + spot(x, y), b + spot(x, y), 255].map(|c| c.min(255) as u8));
    put("textures/landscape/sand.dds", plain(176, 150, 108));
    put("textures/landscape/grass.dds", plain(96, 110, 60));
    put("textures/landscape/far.dds", plain(150, 136, 92));
    put("textures/trees/branches/fakebark.dds", plain(86, 66, 46));
    put("textures/trees/leaves/fakeleaf.dds", dds(|x, y| if (x as f32 - 32.0).hypot(y as f32 - 32.0) < 20.0 + (x * y % 9) as f32 { [70, 120, 40, 255] } else { [70, 120, 40, 0] }));
    put("textures/fake/weed.dds", dds(|x, y| if (x * 13 % 64) * 2 > (63 - y) * 3 / 2 + 20 { [150, 150, 70, 255] } else { [0; 4] }));
    put("textures/fake/roof.dds", plain(98, 60, 50));
    put("textures/fake/door.dds", plain(96, 66, 40));
    put("textures/fake/face.dds", plain(200, 160, 130));
    put("textures/fake/skin.dds", plain(190, 150, 120));
    put("textures/fake/coat.dds", plain(60, 80, 100));
    put("textures/fake/barrel.dds", dxt1());
    put("textures/fake/glass.dds", dds(|_, _| [120, 200, 220, 90]));
    put("textures/fake/bricks.dds", dds(|x, y| if y % 16 == 0 || (x + (y / 16 % 2) * 16) % 32 == 0 { [120, 112, 100, 255] } else { [150 + spot(x, y) as u8, 96, 74, 255] }));
    put("textures/fake/fence.dds", dds(|x, y| if x % 16 < 10 || (20..26).contains(&(y % 64)) { [140, 116, 84, 255] } else { [0; 4] }));
}

/// Where the head of the fake people is, for the checks.
pub fn head_top() -> f32 {
    let up = Affine3A::from_rotation_translation(Quat::IDENTITY, Vec3::new(0.0, 0.0, 110.0));
    up.transform_point3(Vec3::Z * 20.0).z
}
