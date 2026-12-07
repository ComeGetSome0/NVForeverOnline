"""Write OnlineEventSample.esp: a sample world event for an online server.

docs/design/online-server.md section 6.1 and 8, phase P3. The plugin has one quest,
start-game-enabled, whose script runs from its source (NVForever compiles a unit whose
source names its own functions, fnv_game::source_compile). On an online server, every
ROUND seconds of real time, it makes each player a participant and gives each 10 XP and
5 caps (RewardParticipants), then clears the round. In solo or online play it does nothing
(IsOnlineServer).

Game data is never written: pass a folder of your own, an NVForever home's `mods`
folder, never the game's Data folder (install-layout.md).

    python tools/online/make_event_sample.py <folder> [--round SECONDS]

Then run the server and the clients with `--plugins` naming the masters and
OnlineEventSample.esp (every game needs the same load order).
"""

import argparse
import struct
from pathlib import Path

PLUGIN = "OnlineEventSample.esp"
# The plugin's own forms are at load-order index 01 inside the file (one master).
QUEST = 0x01000800
SCRIPT = 0x01000801


def sub(sig: bytes, data: bytes) -> bytes:
    return sig + struct.pack("<H", len(data)) + data


def z(s: str) -> bytes:
    return s.encode("ascii") + b"\0"


def record(sig: bytes, flags: int, fid: int, subs: list) -> bytes:
    payload = b"".join(subs)
    return sig + struct.pack("<IIIIHH", len(payload), flags, fid, 0, 15, 0) + payload


def group(label: bytes, body: bytes) -> bytes:
    return b"GRUP" + struct.pack("<I", 24 + len(body)) + label + struct.pack("<i", 0) + b"\0" * 8 + body


def source(round_seconds: int) -> str:
    adds = "\n".join(
        f"    set rP to GetNthPlayer {i}\n    if rP\n      AddQuestParticipant OnlineEventSample rP\n    endif"
        for i in range(8)
    )
    return f"""scn OnlineEventSampleScript

float fNext
short iRound
ref rP

Begin GameMode
  if IsOnlineServer == 0
    return
  endif
  if fNext == 0
    set fNext to GetRealTimeSeconds + {round_seconds}
  endif
  if GetRealTimeSeconds >= fNext
    set iRound to iRound + 1
{adds}
    RewardParticipants OnlineEventSample 10 5
    ClearQuestParticipants OnlineEventSample
    set fNext to GetRealTimeSeconds + {round_seconds}
  endif
End
""".replace("\n", "\r\n")


def script_record(round_seconds: int) -> bytes:
    # A placeholder for the compiled bytes: `scn` alone. NVForever runs the unit from
    # its source, which names functions no editor compiles.
    scda = struct.pack("<HH", 0x1D, 0)
    variables = [(1, "fNext", 0), (2, "iRound", 1), (3, "rP", 0)]
    schr = b"\0" * 4 + struct.pack("<IIIHH", 0, len(scda), len(variables), 1, 1)
    subs = [sub(b"EDID", z("OnlineEventSampleScript")), sub(b"SCHR", schr), sub(b"SCDA", scda), sub(b"SCTX", source(round_seconds).encode("ascii"))]
    for index, name, integer in variables:
        subs.append(sub(b"SLSD", struct.pack("<I", index) + b"\0" * 12 + bytes([integer]) + b"\0" * 7))
        subs.append(sub(b"SCVR", z(name)))
    return record(b"SCPT", 0, SCRIPT, subs)


def quest_record() -> bytes:
    # DATA: flags (Start Game Enabled), priority, two unused bytes, the script's
    # processing delay (seconds).
    data = struct.pack("<BBxxf", 0x01, 50, 1.0)
    return record(b"QUST", 0, QUEST, [sub(b"EDID", z("OnlineEventSample")), sub(b"SCRI", struct.pack("<I", SCRIPT)), sub(b"DATA", data)])


def plugin(round_seconds: int) -> bytes:
    hedr = struct.pack("<fiI", 1.34, 2, 0x802)
    header = record(b"TES4", 0, 0, [sub(b"HEDR", hedr), sub(b"MAST", z("FalloutNV.esm")), sub(b"DATA", b"\0" * 8)])
    return header + group(b"SCPT", script_record(round_seconds)) + group(b"QUST", quest_record())


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("folder", type=Path)
    ap.add_argument("--round", type=int, default=300, help="seconds between rounds (default 300)")
    a = ap.parse_args()
    a.folder.mkdir(parents=True, exist_ok=True)
    out = a.folder / PLUGIN
    out.write_bytes(plugin(a.round))
    print(f"wrote {out} (a round every {a.round} s)")


if __name__ == "__main__":
    main()
