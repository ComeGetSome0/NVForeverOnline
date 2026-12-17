"""Write OnlineDailySample.esp: a sample daily (personal quest) for an online server.

docs/design/online-server.md section 6.2, phase P5b. Chet in Goodsprings' store gets two
lines of the plugin's own (a quest that is not a master's, so a server's clients talk
to him on the server, fnv_game::remote_talk):

- "Got any work for me?", while the player's OnlineDaily is at stage 0: it starts
  (stage 10).
- "The job's done.", at stage 10: stage 20, 25 XP and 10 caps for that player.

OnlineDaily is personal (pass this plugin's quest list to the server with
--personal-quests): each player has a copy. Its script, run for each player whose copy
runs, starts it over COOLDOWN seconds of real time after stage 20.

Its scripts and result scripts are source (SCTX): they name NVForever's
GetRealTimeSeconds, so NVForever compiles them (fnv_game::source_compile). Only names
and FormIDs of the master are written (Chet's base GSChet 0x00104C78), no game content.

    python tools/online/make_daily_sample.py <folder> [--cooldown SECONDS]

The folder gets OnlineDailySample.esp and personal-quests.toml (server.toml's personal-quests). Put the plugin in each
game's NVForever home `mods` folder (never the game's Data folder) and name it last in
--plugins on the server and the clients.
"""

import argparse
import struct
from pathlib import Path

PLUGIN = "OnlineDailySample.esp"
CHET = 0x00104C78  # FalloutNV.esm NPC_ GSChet
CAPS = "Caps001"
# This plugin's own forms: load-order index 01 inside the file (one master).
QUEST = 0x01000800
TALK_QUEST = 0x01000801
SCRIPT = 0x01000802
ASK = 0x01000810
ASK_INFO = 0x01000811
DONE = 0x01000812
DONE_INFO = 0x01000813
GREETING_INFO = 0x01000814
GREETING = 0x000000C8  # FalloutNV.esm DIAL GREETING
GET_STAGE = 58  # condition function index [observed: schemas/script/functions.json]


def sub(sig: bytes, data: bytes) -> bytes:
    return sig + struct.pack("<H", len(data)) + data


def z(s: str) -> bytes:
    return s.encode("ascii") + b"\0"


def record(sig: bytes, fid: int, subs: list, flags: int = 0) -> bytes:
    payload = b"".join(subs)
    return sig + struct.pack("<IIIIHH", len(payload), flags, fid, 0, 15, 0) + payload


def group(label: bytes, gtype: int, body: bytes) -> bytes:
    return b"GRUP" + struct.pack("<I", 24 + len(body)) + label + struct.pack("<i", gtype) + b"\0" * 8 + body


def script_unit(kind: int, source: str, variables: list) -> list:
    """SCHR, a placeholder SCDA (`scn` alone: NVForever runs the source), SCTX, the
    variables (index, name, integer)."""
    scda = struct.pack("<HH", 0x1D, 0)
    schr = b"\0" * 4 + struct.pack("<IIIHH", 0, len(scda), len(variables), kind, 1)
    out = [sub(b"SCHR", schr), sub(b"SCDA", scda), sub(b"SCTX", source.replace("\n", "\r\n").encode("ascii"))]
    for index, name, integer in variables:
        out.append(sub(b"SLSD", struct.pack("<I", index) + b"\0" * 12 + bytes([integer]) + b"\0" * 7))
        out.append(sub(b"SCVR", z(name)))
    return out


def get_stage_is(stage: int) -> bytes:
    # CTDA: comparison == (0), value, function, 2 unused, quest, param 2, run on subject, reference.
    return sub(b"CTDA", struct.pack("<B3xfH2xIIII", 0, float(stage), GET_STAGE, QUEST, 0, 0, 0))


def info(fid: int, text: str, conditions: list, result: str, choices: tuple = ()) -> bytes:
    trdt = struct.pack("<II4sB3xI4s", 0, 50, b"\0" * 4, 1, 0, b"\0" * 4)
    subs = [sub(b"DATA", bytes([0, 0, 0, 0])), sub(b"QSTI", struct.pack("<I", TALK_QUEST)),
            sub(b"TRDT", trdt), sub(b"NAM1", z(text)), sub(b"NAM2", z("")), sub(b"NAM3", z(""))]
    subs += conditions
    subs += [sub(b"TCLT", struct.pack("<I", t)) for t in choices]
    # The begin script: empty; the end script: the result.
    subs += [sub(b"SCHR", b"\0" * 4 + struct.pack("<IIIHH", 0, 0, 0, 0, 1))]
    subs += [sub(b"NEXT", b"")]
    subs += script_unit(0, result, [])
    subs += [sub(b"ANAM", struct.pack("<I", CHET))]
    return record(b"INFO", fid, subs)


def topic(fid: int, edid: str, prompt: str, line: bytes) -> bytes:
    # DATA: type 0 (Topic), flags 0; top level as the speaker's topic list shows it.
    subs = [sub(b"EDID", z(edid)), sub(b"FULL", z(prompt)), sub(b"PNAM", struct.pack("<f", 50.0)), sub(b"DATA", bytes([0, 0]))]
    return record(b"DIAL", fid, subs) + group(struct.pack("<I", fid), 7, line)


def stage(index: int) -> list:
    return [sub(b"INDX", struct.pack("<h", index)), sub(b"QSDT", b"\0")]


def plugin(cooldown: int) -> bytes:
    def header(count: int) -> bytes:
        hedr = struct.pack("<fiI", 1.34, count, 0x803)
        return record(b"TES4", 0, [sub(b"HEDR", hedr), sub(b"MAST", z("FalloutNV.esm")), sub(b"DATA", b"\0" * 8)])
    daily_source = f"""scn OnlineDailyScript

float fTaken
float fAgain

Begin GameMode
  if GetStageDone OnlineDaily 20 == 0
    return
  endif
  if fAgain == 0
    set fAgain to GetRealTimeSeconds + {cooldown}
  elseif GetRealTimeSeconds >= fAgain
    ResetQuest OnlineDaily
  endif
End
"""
    script = record(b"SCPT", SCRIPT, [sub(b"EDID", z("OnlineDailyScript"))] + script_unit(1, daily_source, [(1, "fTaken", 0), (2, "fAgain", 0)]))
    # DATA: flags, priority, two unused bytes, the script's delay (seconds).
    daily = record(b"QUST", QUEST, [sub(b"EDID", z("OnlineDaily")), sub(b"SCRI", struct.pack("<I", SCRIPT)), sub(b"FULL", z("Chet's Errand")),
                                    sub(b"DATA", struct.pack("<BBxxf", 0, 50, 1.0))] + stage(10) + stage(20))
    # Priority 100: its greeting comes before the masters' (their quests are at 50 and below).
    talk = record(b"QUST", TALK_QUEST, [sub(b"EDID", z("OnlineDailyTalk")), sub(b"DATA", struct.pack("<BBxxf", 0x01, 100, 5.0))])
    ask = info(ASK_INFO, "Sure. Come back and tell me when it's done.", [get_stage_is(0)],
               "scn OnlineDailyAskResult\nset OnlineDaily.fTaken to GetRealTimeSeconds\nSetStage OnlineDaily 10\n")
    done = info(DONE_INFO, "Here's your pay. Come by tomorrow.", [get_stage_is(10)],
                f"scn OnlineDailyDoneResult\nset OnlineDaily.fTaken to GetRealTimeSeconds\nSetStage OnlineDaily 20\nRewardXP 25\nplayer.AddItem {CAPS} 10\n")
    # Chet's greeting of this plugin's: it opens the conversation on the daily's two
    # lines (the masters' greetings may be barks that end it, under quests = own). Added
    # to the master's GREETING topic by its group alone, the topic's record not copied.
    hello = info(GREETING_INFO, "Looking for something to do?", [],
                 "scn OnlineDailyHello\nset OnlineDaily.fTaken to OnlineDaily.fTaken + 0 * GetRealTimeSeconds\n", (ASK, DONE))
    dial = group(struct.pack("<I", GREETING), 7, hello) + topic(ASK, "OnlineDailyAsk", "Got any work for me?", ask) + topic(DONE, "OnlineDailyDone", "The job's done.", done)
    body = group(b"SCPT", 0, script) + group(b"QUST", 0, daily + talk) + group(b"DIAL", 0, dial)
    # HEDR's count: records plus groups after the header [observed: `fnvtool esm stats`].
    return header(8 + 6) + body


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("folder", type=Path)
    ap.add_argument("--cooldown", type=int, default=86400, help="seconds before the daily can be taken again (default a day)")
    a = ap.parse_args()
    a.folder.mkdir(parents=True, exist_ok=True)
    (a.folder / PLUGIN).write_bytes(plugin(a.cooldown))
    (a.folder / "personal-quests.toml").write_text("# OnlineDailySample.esp's personal quest\nquests = [\"OnlineDaily\"]\n", encoding="ascii")
    print(f"wrote {a.folder / PLUGIN} and personal-quests.toml (cooldown {a.cooldown} s)")


if __name__ == "__main__":
    main()
