"""P8's load test (docs/design/online-server.md §25): a headless online server and N
headless bots spread over the map.

Usage: python tools/stress/bots.py <bots> <seconds> <out dir> [hz]
with NVF_EXE (nvforever.exe) and NVF_DATA (the game's Data folder) set, as the smoke runner
reads them. Each bot (`nvforever --play --headless --join`) goes to its own spot (test aid
moveto) and walks about (test aid move keys); the server's own log lines `co-op areas: ...
host frame avg X ms ...; private memory M MB` are gathered and summed up. hz: the server's
frames a second (NVF_SERVER_HZ; 0 = unpaced, what a frame costs). The bots run on the same
machine: their share of the CPU is in the server's numbers. With NVF_BOTS_PROFILE=<seconds>
the server alone writes the in-engine span profile (NVF_PLAY_TEST_PROFILE; a build with
`--features profile`), its `profile:` lines printed at the end.
"""
import os
import re
import subprocess
import sys
import time

EXE = os.environ.get("NVF_EXE", "")
DATA = os.environ.get("NVF_DATA", "")
# (name, reference to stand by, offset): a fight outdoors far from the server's ghost, a
# fight in an interior, Freeside (another worldspace), near Primm, the Goodsprings saloon.
SPOTS = [
    ("scorpions", "0x000F19D8", "450:0:0"),
    ("rats", "0x001350C3", "300:0:0"),
    ("freeside", "0x00161D96", "300:0:0"),
    ("primm", "0x000F2D7C", "450:0:0"),
    ("saloon", "0x00107CA8", "60:0:0"),
]
# Walk about: forward, right, back, left, four seconds each, again and again.
MOVES = ",".join(f"{t}:{f}:{r}" for i, t in enumerate(range(20, 600, 4)) for f, r in [[(1, 0), (0, 1), (-1, 0), (0, -1)][i % 4]])
STRIP = re.compile(rb"\x1b\[[0-9;]*m")


def lines_of(path):
    return [STRIP.sub(b"", line).decode("utf-8", "replace") for line in open(path, "rb")]


def main():
    if not EXE or not DATA:
        sys.exit("set NVF_EXE and NVF_DATA")
    n, secs, out = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
    hz = sys.argv[4] if len(sys.argv) > 4 else "60"
    os.makedirs(out, exist_ok=True)
    port = "28060"
    # The bots at 20 frames a second (NVF_BOTS_HZ): each is a whole game on the same
    # machine, and faster they would take the server's processor time (P8's profile).
    env = dict(os.environ, NVF_REPORTS="0", NVF_SERVER_HZ=os.environ.get("NVF_BOTS_HZ", "20"))
    sh = os.path.join(out, "server")
    os.makedirs(sh, exist_ok=True)
    senv = dict(env, NVFOREVER_HOME=sh, NVF_SERVER_HZ=hz)
    if os.environ.get("NVF_BOTS_PROFILE"):
        senv["NVF_PLAY_TEST_PROFILE"] = os.environ["NVF_BOTS_PROFILE"]
    server = subprocess.Popen(
        [EXE, "--data", DATA, "--play", "--server", "--host", port, "--cell", "Goodsprings", "--hour", "12", "--run-seconds", str(secs + 40)],
        cwd=sh, env=senv, stdout=open(os.path.join(sh, "out.txt"), "wb"), stderr=subprocess.STDOUT)
    time.sleep(14)
    bots = []
    for i in range(n):
        name, ref, off = SPOTS[i % len(SPOTS)]
        bh = os.path.join(out, f"bot{i + 1}-{name}")
        os.makedirs(bh, exist_ok=True)
        benv = dict(env, NVFOREVER_HOME=bh, NVF_PLAY_TEST_GOD="1", NVF_PLAY_TEST_SCRIPT=f"10:moveto:player:{ref}:{off}", NVF_PLAY_TEST_MOVE=MOVES)
        bots.append(subprocess.Popen(
            [EXE, "--data", DATA, "--play", "--headless", "--join", f"localhost:{port}", "--cell", "Goodsprings", "--coop-name", f"Bot{i + 1}", "--no-music", "--no-voice", "--run-seconds", str(secs)],
            cwd=bh, env=benv, stdout=open(os.path.join(bh, "out.txt"), "wb"), stderr=subprocess.STDOUT))
        time.sleep(3)
    for b in bots:
        b.wait()
    server.wait()
    lines = lines_of(os.path.join(sh, "out.txt"))
    rows = []
    for line in lines:
        m = re.search(r"co-op areas: (\d+) away from the host; host frame avg ([\d.]+) ms over (\d+) frames; private memory (\d+) MB", line)
        if m:
            rows.append((int(m.group(1)), float(m.group(2)), int(m.group(3)), int(m.group(4))))
    for r in rows:
        print(f"away {r[0]}  frame {r[1]:.2f} ms  ({r[2]} frames)  memory {r[3]} MB")
    most = max((r[0] for r in rows), default=0)
    full = [r for r in rows if r[0] == most]
    if full:
        print(f"with {most} away: frame {sum(r[1] for r in full) / len(full):.2f} ms avg, worst {max(r[1] for r in full):.2f}; memory up to {max(r[3] for r in full)} MB")
    for line in lines:
        if "panicked" in line or "headless:" in line:
            print("server:", line.strip()[:200])
    cpu = [float(m.group(1)) for line in lines for m in [re.search(r"profile: [\d.]+ s, \d+ frames, frame mean [\d.]+ ms, cpu ([\d.]+) ms a frame", line)] if m]
    if cpu:
        print(f"server cpu per frame (profile windows): {', '.join(f'{c:.1f}' for c in cpu)} ms")
    for line in lines:
        if "profile:" in line and os.environ.get("NVF_BOTS_PROFILE_LINES"):
            print("server", line.strip()[line.find("profile:"):][:1500])
    for i in range(n):
        name = SPOTS[i % len(SPOTS)][0]
        bl = lines_of(os.path.join(out, f"bot{i + 1}-{name}", "out.txt"))
        hits = sum("hit this player" in line for line in bl)
        joined = any("the host at" in line for line in bl)
        bad = [line.strip()[:160] for line in bl if "panicked" in line]
        print(f"bot{i + 1} {name}: joined {joined}, hits taken {hits}{'; ' + bad[0] if bad else ''}")


if __name__ == "__main__":
    main()
