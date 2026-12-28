"""Write OnlineCaptures.esp: the terminals, zones and chests of the points factions capture.

docs/design/online-server.md section 26.293. The server's captures file
(tools/online/server/world/captures.toml) names three references for each point; this
plugin puts them inside three places of the base game:

- `MPCapture<point>Terminal`: a terminal on a table, facing the door the players come in by;
- `MPCapture<point>Zone`: a trigger box around it, where the capturers have to stay;
- `MPCapture<point>Chest`: an empty trunk beside the table, which never refills by itself.

A spot is where the cell's navmesh has room for all of it [design: SPOTS below]. To move
one, open the plugin in the editor: the server looks for the Editor IDs, not for the places.

Only new references are added: the game's cells keep everything they have. The cell records
the references need are the master's own, so the plugin is made from the game's data and is
never committed or handed out with NVForever: a server's owner runs this on their install.

    python tools/online/make_captures.py <Data> <folder> [--lang en|ru]

Put the plugin in the server's NVForever home `mods` folder, never in the game's Data; the
players' launchers fetch it from the server like its other mods.

Record layouts: docs/spec-notes/esm.md, world.md and cells-refs.md.
"""

import argparse
import math
import struct
from collections import defaultdict
from pathlib import Path

from make_warehouse import COMPRESSED, DELETED, FIRST, LOOK_SUBS, MASTER, PERSISTENT, Floor, Master, group, record, top

PLUGIN = "OnlineCaptures.esp"
# Each point: its name in the Editor IDs, the cell, about where the terminal stands, and the
# zone's half sizes across, along and up [design: near an entrance from outside, on the widest
# floor there, the zone no larger than the hall].
SPOTS = [
    ("HooverDam", "HooverDamIntODeck", (4759.0, 4006.0, 7662.0), (900.0, 900.0, 260.0)),
    ("Nellis", "NellisHangar1", (-958.0, -1687.0, 2.0), (1000.0, 1000.0, 300.0)),
    ("HeliosOne", "HELIOSOnePlant", (-296.0, 5661.0, 6401.0), (800.0, 800.0, 260.0)),
]
# The master's things the plugin's own bases look like, and the table under the terminal.
TERMINAL_MODEL = "terminals\\terminaldesk01.nif"
CHEST_MODEL = "clutter\\chest\\steamertrunk01.nif"
TABLE = "militarytable01"
# A desk terminal's height on that table [observed: the master's own on it, 55-56 units].
TABLE_TOP = 55.5
# How far from the table's middle the chest is: half of each and a gap.
BESIDE = 118.0
# The chest is the player's own (the base game's Player): it would take its cell's owner after
# (the hangar is the Boomers'), and its loot would be theft, with karma lost for each stack.
PLAYER = 0x00000007
TERMINAL_NAME = {"en": "Capture terminal", "ru": "Терминал захвата"}
CHEST_NAME = {"en": "Faction chest", "ru": "Ящик фракции"}


def bearing(a, b) -> float:
    """The way from `a` to `b`, clockwise from +y, as a reference's turn is written."""
    return math.atan2(b[0] - a[0], b[1] - a[1])


def base(sig: bytes, fid: int, edid: str, name: bytes, look, data: list) -> bytes:
    """A base of this plugin's own with the look of the master's `look`."""
    subs = [(s, d) for s, d in look.subs if s in LOOK_SUBS]
    first = [x for x in subs if x[0] == b"OBND"]
    return record(sig, fid, [(b"EDID", edid.encode() + b"\0")] + first + [(b"FULL", name + b"\0")] + [x for x in subs if x[0] in (b"MODL", b"MODT", b"MODS")] + data)


def plugin(m: Master, lang: str):
    page = {"en": "cp1252", "ru": "cp1251"}[lang]

    def looks(sig, model):
        # One with a size and no script.
        for r in m.bases.values():
            if r.sig == sig and r.text(b"MODL").lower() == model and any(r.get(b"OBND") or b"") and r.get(b"SCRI") is None:
                return r
        raise SystemExit(f"no {model} in {MASTER}")

    table = next((r.fid for r in m.bases.values() if r.sig == b"STAT" and r.text(b"EDID").lower() == TABLE), None)
    if table is None:
        raise SystemExit(f"no {TABLE} in {MASTER}")
    last = FIRST

    def mint():
        nonlocal last
        fid, last = last, last + 1
        return fid

    terminal, chest, zone = mint(), mint(), mint()
    tops = [
        # A trigger's base: nothing but a name.
        top(b"ACTI", record(b"ACTI", zone, [(b"EDID", b"MPCaptureZone\0"), (b"OBND", b"\0" * 12)])),
        # Weight and flags 0: the chest does not refill (docs/spec-notes/esm.md).
        top(b"CONT", base(b"CONT", chest, "MPCaptureChest", CHEST_NAME[lang].encode(page), looks(b"CONT", CHEST_MODEL), [(b"DATA", b"\0" * 5)])),
        # No lines of its own; DNAM: very easy, flag Unlocked (docs/spec-notes/hacking.md).
        top(b"TERM", base(b"TERM", terminal, "MPCaptureTerminal", TERMINAL_NAME[lang].encode(page), looks(b"TERM", TERMINAL_MODEL), [(b"DESC", b"\0"), (b"DNAM", bytes([0, 2, 0, 0]))])),
    ]
    blocks, total, reports = defaultdict(lambda: defaultdict(bytes)), 2 * len(tops), []
    for name, edid, about, half in SPOTS:
        cell = m.cell_named(edid)
        refs = m.children[cell.fid]
        floor = Floor([r for r in refs if r.sig == b"NAVM" and not r.flags & DELETED])
        near = floor.nearest(about)
        x, y, z = floor.tris[near][1]
        if math.dist((x, y, z), about) > 200:
            raise SystemExit(f"{edid}: no floor at {about}")
        # Where the cell's load doors let a player in: the nearest.
        doors = {r.fid for r in refs if r.fid in m.teleports}
        inside = [t[1:4] for t, _ in m.teleports.values() if t[0] in doors]
        door = min(inside, key=lambda p: math.dist(p, (x, y, z)))
        # A desk terminal's screen looks along its +x, a quarter clockwise of its turn
        # [observed: the chairs at the master's own]; the table lies across that.
        screen = bearing((x, y), door)
        turn = (screen - math.pi / 2) % math.tau
        along = turn - math.pi / 2
        # The table's long side is its x: the chest stands at the end of it with more floor.
        ends = [(x + s * BESIDE * math.cos(along), y - s * BESIDE * math.sin(along), z) for s in (1, -1)]
        spot = max(ends, key=lambda p: floor.room(floor.nearest(p)) - math.dist(p, floor.tris[floor.nearest(p)][1]))

        def put(what, form, pos, yaw, more=()):
            subs = ([(b"EDID", f"MPCapture{name}{what}\0".encode())] if what else []) + [(b"NAME", struct.pack("<I", form)), *more, (b"DATA", struct.pack("<6f", *pos, 0.0, 0.0, yaw))]
            return record(b"REFR", mint(), subs, PERSISTENT)

        # Half sizes, a colour, and the box's kind (docs/spec-notes/cells-refs.md section 6).
        box = (b"XPRM", struct.pack("<3f4fI", *half, 1.0, 1.0, 0.0, 0.15, 1))
        placed = [
            put("", table, (x, y, z), along % math.tau),
            put("Terminal", terminal, (x, y, z + TABLE_TOP), turn),
            put("Chest", chest, spot, along % math.tau, [(b"XOWN", struct.pack("<I", PLAYER))]),
            put("Zone", zone, (x, y, z + half[2] - 40.0), 0.0, [box]),
        ]
        head = record(b"CELL", cell.fid, cell.subs, cell.flags & ~COMPRESSED, cell.tail)
        n = cell.fid & 0xFFFFFF
        blocks[n % 10][n // 10 % 10] += head + group(cell.fid, 6, group(cell.fid, 8, b"".join(placed)))
        total += 1 + 2 + len(placed)
        far = floor.ways(near)
        within = sum(all(abs(a - b) <= h for a, b, h in zip(floor.tris[i][1], (x, y, z + half[2] - 40.0), half)) for i in far)
        reports.append(f"{name}: {edid}, terminal at {x:.0f} {y:.0f} {z:.0f}, {floor.room(near):.0f} units to the nearest edge of the floor, chest {math.dist(spot, floor.tris[floor.nearest(spot)][1]):.0f} from its floor, {math.dist(door, (x, y, z)):.0f} from a door; the zone holds {within} of {len(far)} triangles of the floor")
    cells = b""
    for b in sorted(blocks):
        cells += group(b, 2, b"".join(group(s, 3, blocks[b][s]) for s in sorted(blocks[b])))
        total += 1 + len(blocks[b])
    header = record(b"TES4", 0, [(b"HEDR", struct.pack("<fiI", 1.34, total + 1, last & 0xFFFFFF)), (b"MAST", MASTER.encode() + b"\0"), (b"DATA", b"\0" * 8)])
    return header + b"".join(tops) + top(b"CELL", cells), reports


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("data", type=Path, help=f"the game's Data folder (its {MASTER} is read, nothing is written there)")
    ap.add_argument("folder", type=Path, help="where to write the plugin")
    ap.add_argument("--lang", choices=("en", "ru"), default="en", help="the language and code page of the names (default en)")
    a = ap.parse_args()
    if a.folder.resolve() == a.data.resolve():
        ap.error("the plugin does not go into the game's Data folder")
    data, reports = plugin(Master(a.data / MASTER), a.lang)
    a.folder.mkdir(parents=True, exist_ok=True)
    (a.folder / PLUGIN).write_bytes(data)
    print(f"wrote {a.folder / PLUGIN} ({len(data)} bytes)")
    print("\n".join(reports))


if __name__ == "__main__":
    main()
