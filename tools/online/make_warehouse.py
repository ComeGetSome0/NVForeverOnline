"""Write OnlineWarehouse.esp: closed copies of interior cells for the notice board's warehouses.

docs/design/online-server.md section 26.231. The notice board of the server's `quests`
package (tools/online/server/scripts/quests/board.luau) moves a player into a closed place
full of enemies and loot. This tool makes such places out of interior cells the player's
own FalloutNV.esm has: for each `--place` it copies the cell's walls, furniture, lights and
navmesh under this plugin's own FormIDs and adds what the board looks for by name:

- `<cell>Enter`: where the takers are put, the spot the original's load door leads to;
- `<cell>Spawn01`...: where the enemies appear, spread over the floor that can be walked to
  from there, away from the entrance;
- `<cell>Exit01`...: its load doors, now terminals with the door's model, whose use the
  server hears (`nvf.world.terminal`) and takes the player out;
- `<cell>Loot01`...: its containers, which the server fills with the chosen kind's preset.

Left out: every actor, everything initially disabled, loose items, triggers, traps, locks,
owners and encounter zones. Furniture that did something (a workbench, a terminal, a
container past `--containers`) stays as plain scenery with the same model, so nothing that
stood on it hangs in the air. Load doors lead nowhere by themselves, so there
is no way in or out but the board's. The original cell is not touched: another player may be
in it on its own quests.

The plugin also has the courier's parcel, `MPParcel`: an item of its own, so that nothing a
player finds elsewhere passes for one, with the look of the master's box of Abraxo cleaner.

The plugin is made from the game's data, so it is never committed or handed out with
NVForever: a server's owner runs this on their own install.

    python tools/online/make_warehouse.py <Data> --list [words]
    python tools/online/make_warehouse.py <Data> <folder> --place MPWare01=<cell's Editor ID> [--place ...]
           [--name "Old warehouse"] [--spawns 10] [--containers 14] [--lang en|ru]

`--list` prints the interior cells that could serve (Editor ID, name, walkable triangles,
containers, load doors, actors), only those whose Editor ID or name has one of the words.
Put the plugin in the server's NVForever home `mods` folder, never in the game's Data.

Record layouts: docs/spec-notes/esm.md, world.md, cells-refs.md and navmesh.md section 1.1.
"""

import argparse
import heapq
import math
import struct
import zlib
from collections import defaultdict
from pathlib import Path

MASTER = "FalloutNV.esm"
PLUGIN = "OnlineWarehouse.esp"
# This plugin's own forms: load-order index 01 inside the file (one master).
FIRST = 0x01000800
# Record header flags.
COMPRESSED = 0x00040000
DELETED = 0x20
DISABLED = 0x800
PERSISTENT = 0x400
# FormIDs below this are the engine's own markers (portals, rooms, travel); of them only the
# invisible collision box is part of a cell's shape (docs/spec-notes/physics.md section 4.1).
ENGINE_FORMS = 0x800
COLLISION_MARKER = 0x21
# What a cell is made of; a loose item, a terminal, a note or an actor is not.
KEEP = {b"STAT", b"SCOL", b"MSTT", b"FURN", b"LIGH", b"CONT", b"DOOR", b"ACTI", b"SOUN", b"TXST", b"PWAT", b"TREE", b"GRAS"}
# The reference's own look and place; everything that ties it to another reference, an
# owner, a lock or a quest stays behind.
REFR_SUBS = {b"NAME", b"XRGD", b"XRGB", b"XPRM", b"XTRI", b"XRDS", b"XEMI", b"XIBS", b"XALP", b"XSCL", b"DATA"}
CELL_DROP = {b"EDID", b"FULL", b"XOWN", b"XRNK", b"XGLB", b"XEZN"}
# The parcel: what it takes from the item it looks like, and its value (caps) and weight [design].
PARCEL, PARCEL_LOOK = "MPParcel", "AbraxoCleaner"
# What did something in the original and is only looked at in the copy.
SCENERY = {b"ACTI", b"TERM", b"CONT", b"FURN", b"MSTT"}
MODEL_SUBS = {b"OBND", b"MODL", b"MODT", b"MODS"}
LOOK_SUBS = {b"OBND", b"MODL", b"MODT", b"MODS", b"ICON", b"MICO", b"YNAM", b"ZNAM"}
PARCEL_DATA = struct.pack("<if", 0, 3.0)
PARCEL_NAME = {"en": "Parcel", "ru": "Посылка"}
EXIT_NAME = {"en": "Exit", "ru": "Выход"}
EXIT_PROMPT = {"en": "Leave", "ru": "Выйти"}
# Units a spawn marker keeps from the edge of the floor, and the smallest way from the entrance.
EDGE = 48.0
AWAY = 700.0


def subs_of(data: bytes):
    """The subrecords of a record's payload; XXXX gives the next one's true size."""
    out, i, big = [], 0, None
    while i + 6 <= len(data):
        sig, n = data[i:i + 4], struct.unpack_from("<H", data, i + 4)[0]
        i += 6
        if sig == b"XXXX":
            big = struct.unpack_from("<I", data, i)[0]
            i += n
            continue
        if big is not None:
            n, big = big, None
        out.append((sig, data[i:i + n]))
        i += n
    return out


def sub(sig: bytes, data: bytes) -> bytes:
    if len(data) > 0xFFFF:
        return b"XXXX" + struct.pack("<HI", 4, len(data)) + sig + b"\0\0" + data
    return sig + struct.pack("<H", len(data)) + data


def record(sig: bytes, fid: int, subs: list, flags: int = 0, tail: bytes = struct.pack("<IHH", 0, 15, 0)) -> bytes:
    payload = b"".join(sub(s, d) for s, d in subs)
    return sig + struct.pack("<III", len(payload), flags, fid) + tail + payload


def group(label: int, gtype: int, body: bytes) -> bytes:
    return b"GRUP" + struct.pack("<IIi", 24 + len(body), label, gtype) + b"\0" * 8 + body


def top(sig: bytes, body: bytes) -> bytes:
    return group(struct.unpack("<I", sig)[0], 0, body)


class Rec:
    __slots__ = ("sig", "fid", "flags", "tail", "raw", "_subs")

    def __init__(self, sig, fid, flags, tail, raw):
        self.sig, self.fid, self.flags, self.tail, self.raw, self._subs = sig, fid, flags, tail, raw, None

    @property
    def subs(self):
        if self._subs is None:
            d = self.raw
            if self.flags & COMPRESSED:
                d = zlib.decompress(d[4:])
            self._subs = subs_of(d)
        return self._subs

    def get(self, sig):
        return next((d for s, d in self.subs if s == sig), None)

    def text(self, sig):
        d = self.get(sig)
        return "" if d is None else bytes(d).split(b"\0")[0].decode("cp1252", "replace")


class Master:
    """The master's base records, interior cells with their children, and load doors."""

    def __init__(self, path: Path):
        self.data = path.read_bytes()
        self.bases = {}
        self.cells = {}
        self.children = defaultdict(list)
        self.teleports = {}
        self.exterior = set()
        n, = struct.unpack_from("<I", self.data, 4)
        self.walk(24 + n, len(self.data), None, None)

    def walk(self, at, end, cell, inside):
        d = self.data
        while at < end:
            sig = d[at:at + 4]
            size, = struct.unpack_from("<I", d, at + 4)
            if sig == b"GRUP":
                label, gtype = d[at + 8:at + 12], struct.unpack_from("<i", d, at + 12)[0]
                if gtype == 0:
                    if label not in (b"DIAL", b"NAVI", b"INFO"):
                        self.walk(at + 24, at + size, None, label)
                else:
                    self.walk(at + 24, at + size, struct.unpack("<I", label)[0] if gtype in (6, 8, 9, 10) else cell, inside)
                at += size
                continue
            flags, fid = struct.unpack_from("<II", d, at + 8)
            r = Rec(sig, fid, flags, d[at + 16:at + 24], d[at + 24:at + 24 + size])
            at += 24 + size
            if sig == b"CELL":
                if inside == b"CELL":
                    self.cells[fid] = r
            elif cell is not None:
                if inside == b"CELL":
                    self.children[cell].append(r)
                if sig == b"REFR" and (flags & COMPRESSED or b"XTEL" in r.raw):
                    x = r.get(b"XTEL")
                    if x is not None:
                        self.teleports[fid] = (struct.unpack_from("<I6f", x), cell)
            else:
                self.bases[fid] = r

    def base(self, ref):
        name = ref.get(b"NAME")
        fid = struct.unpack("<I", name)[0] if name else 0
        return fid, self.bases.get(fid)

    def cell_named(self, edid):
        for r in self.cells.values():
            if r.text(b"EDID").lower() == edid.lower():
                return r
        raise SystemExit(f"no interior cell {edid} in {MASTER}")


class Floor:
    """The cell's navmeshes as one floor: triangles, their neighbours and their room."""

    def __init__(self, navs):
        self.tris = []  # (corners, centre)
        self.next = []
        self.rim = []  # the edges with nothing beyond, as pairs of points
        first, read = {}, []
        for r in navs:
            pts = list(struct.iter_unpack("<3f", r.get(b"NVVX") or b""))
            tri = list(struct.iter_unpack("<3H3hHH", r.get(b"NVTR") or b""))
            links = list(struct.iter_unpack("<IIH", r.get(b"NVEX") or b""))
            first[r.fid] = (len(self.tris), len(tri))
            read.append((r.fid, pts, tri, links))
            for t in tri:
                c = [pts[v] for v in t[:3]]
                self.tris.append((c, tuple(sum(p[k] for p in c) / 3 for k in range(3))))
                self.next.append(set())
        for fid, pts, tri, links in read:
            start = first[fid][0]
            for i, t in enumerate(tri):
                for e in range(3):
                    to = None
                    if t[6] >> e & 1:
                        if 0 <= t[3 + e] < len(links):
                            _, nav, n = links[t[3 + e]]
                            if nav in first and n < first[nav][1]:
                                to = first[nav][0] + n
                    elif t[3 + e] >= 0:
                        to = start + t[3 + e]
                    if to is None:
                        self.rim.append((pts[t[e]], pts[t[(e + 1) % 3]]))
                    else:
                        self.next[start + i].add(to)

    def nearest(self, at):
        return min(range(len(self.tris)), key=lambda i: math.dist(self.tris[i][1], at) + 2 * abs(self.tris[i][1][2] - at[2]))

    def ways(self, start):
        """The way from triangle `start` to each one it reaches."""
        far, heap = {start: 0.0}, [(0.0, start)]
        while heap:
            d, i = heapq.heappop(heap)
            if d > far[i]:
                continue
            for j in self.next[i]:
                w = d + math.dist(self.tris[i][1], self.tris[j][1])
                if w < far.get(j, math.inf):
                    far[j] = w
                    heapq.heappush(heap, (w, j))
        return far

    def room(self, i):
        """How far the triangle's centre is from the nearest edge of the floor at its height."""
        x, y, z = self.tris[i][1]
        best = math.inf
        for (ax, ay, az), (bx, by, bz) in self.rim:
            if min(az, bz) - 100 > z or max(az, bz) + 100 < z:
                continue
            dx, dy = bx - ax, by - ay
            n = dx * dx + dy * dy
            t = 0.0 if n == 0 else max(0.0, min(1.0, ((x - ax) * dx + (y - ay) * dy) / n))
            best = min(best, math.hypot(ax + t * dx - x, ay + t * dy - y))
        return best

    def spread(self, start, count):
        """`count` spots of the floor reached from `start`, each as far as can be from the others."""
        far = self.ways(start)
        longest = max(far.values())
        away = min(AWAY, longest / 3)
        open_ = [i for i, d in far.items() if d >= away and self.room(i) >= EDGE]
        if len(open_) < count:
            open_ = [i for i, d in far.items() if d >= away]
        out, near = [], {i: math.dist(self.tris[i][1], self.tris[start][1]) for i in open_}
        while near and len(out) < count:
            i = max(near, key=lambda k: (near[k], -k))
            out.append(self.tris[i][1])
            del near[i]
            for k in near:
                near[k] = min(near[k], math.dist(self.tris[k][1], self.tris[i][1]))
        return out, len(far), longest


def scripted(base) -> bool:
    return base.get(b"SCRI") is not None


def disabled(ref) -> bool:
    """Not in the world at the start of a game: it, or a parent it follows, comes later."""
    return bool(ref.flags & (DISABLED | DELETED)) or ref.get(b"XESP") is not None


class Doubles:
    """This plugin's own bases: scenery with a master's model, a load door as a terminal."""

    def __init__(self, mint, exit_name: bytes):
        self.mint, self.exit_name, self.ids, self.records = mint, exit_name, {}, defaultdict(list)

    def of(self, base, sig: bytes) -> int:
        key = (base.fid, sig)
        if key not in self.ids:
            self.ids[key] = fid = self.mint()
            name = (b"EDID", f"MPWareCopy{len(self.ids):03}\0".encode())
            look = [x for x in base.subs if x[0] in MODEL_SUBS]
            subs = [name] + look
            if sig == b"TERM":
                # No lines of its own; DNAM: very easy, flag Unlocked (docs/spec-notes/hacking.md).
                bounds = [x for x in look if x[0] == b"OBND"]
                subs = [name] + bounds + [(b"FULL", self.exit_name + b"\0")] + [x for x in look if x[0] != b"OBND"] + [(b"DESC", b"\0"), (b"DNAM", bytes([0, 2, 0, 0]))]
            self.records[sig].append(record(sig, fid, subs, base.flags & ~(COMPRESSED | PERSISTENT), base.tail))
        return self.ids[key]


def scenery(base) -> bool:
    """Whether a thing the copy cannot use is still something to see, and no trap."""
    return base.sig in SCENERY and bool(base.get(b"MODL")) and "trap" not in base.text(b"EDID").lower()


def spaced(refs: list, count: int) -> set:
    """The FormIDs of `count` of `refs`, each as far as can be from those before it."""
    at = {r.fid: struct.unpack_from("<3f", r.get(b"DATA")) for r in refs}
    out, near = set(), {f: math.inf for f in at}
    while near and len(out) < count:
        f = max(near, key=lambda k: (near[k], -k))
        out.add(f)
        del near[f]
        for k in near:
            near[k] = min(near[k], math.dist(at[k], at[f]))
    return out


def place(m: Master, src: Rec, edid: str, name: bytes, mint, spawns: int, most: int, marks, doubles: Doubles, leave: bytes):
    """The copied cell as an interior sub-block's body: its records and groups, and a report."""
    cell = mint()
    persistent, temporary = [], []
    heading, marker = marks
    refs = m.children[src.fid]
    doors = [r.fid for r in refs if r.sig == b"REFR" and r.fid in m.teleports and not r.flags & DELETED]
    if not doors:
        raise SystemExit(f"{src.text(b'EDID')} has no load door to come in by")
    # The spot the door on the other side leads to.
    arrive = next((t for (t, _) in m.teleports.values() if t[0] in doors), None)
    if arrive is None:
        raise SystemExit(f"nothing leads into {src.text(b'EDID')}")
    navs = [r for r in refs if r.sig == b"NAVM" and not r.flags & DELETED]
    if not navs:
        raise SystemExit(f"{src.text(b'EDID')} has no navmesh")
    floor = Floor(navs)
    spots, reached, longest = floor.spread(floor.nearest(arrive[1:4]), spawns)
    if not spots:
        raise SystemExit(f"{src.text(b'EDID')}: no floor to put enemies on")

    def mark(suffix, base, pos, yaw=0.0):
        persistent.append(record(b"REFR", mint(), [(b"EDID", f"{edid}{suffix}\0".encode()), (b"NAME", struct.pack("<I", base)), (b"DATA", struct.pack("<6f", *pos, 0.0, 0.0, yaw))], PERSISTENT))

    mark("Enter", heading, arrive[1:4], arrive[6])
    for i, s in enumerate(spots, 1):
        mark(f"Spawn{i:02}", marker, s)
    left_out = defaultdict(int)
    boxes = as_scenery = exits = 0
    usable = [r for r in refs if r.sig == b"REFR" and (b := m.base(r)[1]) is not None and b.sig == b"CONT" and not scripted(b) and not disabled(r)]
    chosen = spaced(usable, most)
    for r in refs:
        if r.sig != b"REFR":
            if r.sig != b"NAVM":
                left_out[r.sig.decode()] += 1
            continue
        fid, base = m.base(r)
        if disabled(r):
            left_out["disabled"] += 1
            continue
        flags, out, first, last, own = r.flags & ~(COMPRESSED | PERSISTENT), temporary, [], [], fid
        if fid != COLLISION_MARKER:
            if fid < ENGINE_FORMS or base is None or r.get(b"XPRM") is not None:
                left_out[base.sig.decode() if base else "marker"] += 1
                continue
            if r.fid in m.teleports and base.sig == b"DOOR":
                exits += 1
                own = doubles.of(base, b"TERM")
                first, last = [(b"EDID", f"{edid}Exit{exits:02}\0".encode())], [(b"XATO", leave + b"\0")]
                flags, out = flags | PERSISTENT, persistent
            elif r.fid in chosen:
                boxes += 1
                first = [(b"EDID", f"{edid}Loot{boxes:02}\0".encode())]
                flags, out = flags | PERSISTENT, persistent
            elif base.sig not in KEEP or base.sig == b"CONT" or scripted(base):
                if not scenery(base):
                    left_out[base.sig.decode()] += 1
                    continue
                own = doubles.of(base, b"STAT")
                as_scenery += 1
        subs = first + [(s, struct.pack("<I", own) if s == b"NAME" else d) for s, d in r.subs if s in REFR_SUBS and s != b"DATA"] + last + [(b"DATA", r.get(b"DATA"))]
        out.append(record(b"REFR", mint(), subs, flags, r.tail))
    ids = {r.fid: mint() for r in navs}
    for r in navs:
        subs = []
        for s, d in r.subs:
            if s == b"DATA":
                # The cell, four counts, and no door: none of the copy's doors leads anywhere.
                d = struct.pack("<I", cell) + bytes(d[4:20]) + struct.pack("<I", 0)
            elif s == b"NVDP":
                d = b""
            elif s == b"NVEX":
                d = b"".join(struct.pack("<IIH", k, ids.get(n, 0), t) for k, n, t in struct.iter_unpack("<IIH", d))
            subs.append((s, d))
        temporary.append(record(b"NAVM", ids[r.fid], subs, r.flags & ~COMPRESSED, r.tail))
    keep = [(s, d) for s, d in src.subs if s not in CELL_DROP]
    head = record(b"CELL", cell, [(b"EDID", f"{edid}\0".encode()), (b"FULL", name + b"\0")] + keep, src.flags & ~(COMPRESSED | PERSISTENT), src.tail)
    body = head + group(cell, 6, group(cell, 8, b"".join(persistent)) + group(cell, 9, b"".join(temporary)))
    count = 1 + len(persistent) + len(temporary) + 3
    report = {
        "cell": edid, "from": src.text(b"EDID"), "refs": len(persistent) + len(temporary) - len(navs), "exits": exits, "loot": boxes, "as scenery": as_scenery, "spawns": len(spots),
        "floor": f"{reached} of {len(floor.tris)} triangles, {longest:.0f} units to the farthest", "left out": dict(sorted(left_out.items())),
    }
    return cell, body, count, report


def plugin(m: Master, places: list, name: str, spawns: int, most: int, lang: str):
    page = {"en": "cp1252", "ru": "cp1251"}[lang]

    def named(sig, edid):
        for r in m.bases.values():
            if r.sig == sig and r.text(b"EDID").lower() == edid.lower():
                return r
        raise SystemExit(f"no {edid} in {MASTER}")

    marks = (named(b"STAT", "XMarkerHeading").fid, named(b"STAT", "XMarker").fid)
    last = FIRST

    def mint():
        nonlocal last
        fid, last = last, last + 1
        return fid

    look = [(s, d) for s, d in named(b"MISC", PARCEL_LOOK).subs if s in LOOK_SUBS]
    before = [x for x in look if x[0] == b"OBND"]
    subs = [(b"EDID", PARCEL.encode() + b"\0")] + before + [(b"FULL", PARCEL_NAME[lang].encode(page) + b"\0")] + [x for x in look if x[0] != b"OBND"] + [(b"DATA", PARCEL_DATA)]
    parcel = top(b"MISC", record(b"MISC", mint(), subs))
    doubles = Doubles(mint, EXIT_NAME[lang].encode(page))
    blocks, total, reports = defaultdict(lambda: defaultdict(bytes)), 0, []
    for i, (edid, source) in enumerate(places, 1):
        words = name if len(places) == 1 else f"{name} {i}"
        cell, body, count, report = place(m, m.cell_named(source), edid, words.encode(page), mint, spawns, most, marks, doubles, EXIT_PROMPT[lang].encode(page))
        n = cell & 0xFFFFFF
        blocks[n % 10][n // 10 % 10] += body
        total += count
        reports.append(report)
    cells = b""
    for b in sorted(blocks):
        cells += group(b, 2, b"".join(group(s, 3, blocks[b][s]) for s in sorted(blocks[b])))
        total += 1 + len(blocks[b])
    bases = b"".join(top(sig, b"".join(doubles.records[sig])) for sig in sorted(doubles.records))
    total += len(doubles.records) + sum(len(x) for x in doubles.records.values())
    # HEDR's count: records plus groups after the header [observed: `fnvtool esm stats`].
    header = record(b"TES4", 0, [(b"HEDR", struct.pack("<fiI", 1.34, total + 3, last & 0xFFFFFF)), (b"MAST", MASTER.encode() + b"\0"), (b"DATA", b"\0" * 8)])
    return header + parcel + bases + top(b"CELL", cells), reports


def listing(m: Master, words: list) -> None:
    rows = []
    for fid, cell in m.cells.items():
        edid, full = cell.text(b"EDID"), cell.text(b"FULL")
        if words and not any(w.lower() in f"{edid} {full}".lower() for w in words):
            continue
        refs = m.children[fid]
        tris = sum(len(r.get(b"NVTR") or b"") // 16 for r in refs if r.sig == b"NAVM")
        doors = sum(r.fid in m.teleports for r in refs)
        if tris == 0 or doors == 0:
            continue
        boxes = sum(1 for r in refs if r.sig == b"REFR" and (b := m.base(r)[1]) is not None and b.sig == b"CONT" and not scripted(b) and not disabled(r))
        rows.append((edid, full, tris, boxes, doors, sum(r.sig in (b"ACHR", b"ACRE") for r in refs), len(refs)))
    print("cell | name | triangles | containers | load doors | actors | references")
    for r in sorted(rows):
        print(" | ".join(str(x) for x in r))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("data", type=Path, help=f"the game's Data folder (its {MASTER} is read, nothing is written there)")
    ap.add_argument("folder", type=Path, nargs="?", help="where to write the plugin")
    ap.add_argument("--list", nargs="*", metavar="WORD", help="list the interior cells that could serve")
    ap.add_argument("--place", action="append", default=[], metavar="NEW=SOURCE", help="a cell to copy, under its new Editor ID")
    ap.add_argument("--name", help="the copies' shown name")
    ap.add_argument("--spawns", type=int, default=10, help="enemies' markers a place (default 10)")
    ap.add_argument("--containers", type=int, default=14, help="the most containers a place keeps (default 14)")
    ap.add_argument("--lang", choices=("en", "ru"), default="en", help="the language of the parcel's name and the code page of the places' (default en)")
    a = ap.parse_args()
    if a.list is None:
        if a.folder is None or not a.place:
            ap.error("a folder and at least one --place are needed (or --list)")
        if a.folder.resolve() == a.data.resolve():
            ap.error("the plugin does not go into the game's Data folder")
        if not all("=" in p for p in a.place):
            ap.error("--place is NEW=SOURCE")
    m = Master(a.data / MASTER)
    if a.list is not None:
        listing(m, a.list)
        return
    name = a.name or {"en": "Warehouse", "ru": "Склад"}[a.lang]
    data, reports = plugin(m, [tuple(p.split("=", 1)) for p in a.place], name, a.spawns, a.containers, a.lang)
    a.folder.mkdir(parents=True, exist_ok=True)
    (a.folder / PLUGIN).write_bytes(data)
    print(f"wrote {a.folder / PLUGIN} ({len(data)} bytes)")
    for r in reports:
        print("; ".join(f"{k}: {v}" for k, v in r.items()))


if __name__ == "__main__":
    main()
