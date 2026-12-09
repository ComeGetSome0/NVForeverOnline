"""The old online terminology check (online stage 9, docs/design/online-server.md §26.58).

Online play was once named "co-op": `coop` in code, `NVF_COOP_*`, `coop-token.txt`,
`coop-assets/`, the save key `coop`, the packet magic `NVCO`. Stage 9 renamed all of it to
"online" and converts old installs once (`fnv_save::rename_migration`, the store's schema
11, the server's TOML configs). This check keeps the old words from coming back: it reads
every file git tracks (its name and, for a text file, its lines) and reports each one that
uses them, except where the allowlist below says why they stay.

An allowed place is a path glob and, where only some lines of a file may hold the old
words, a pattern those lines must match. Each entry gives its reason. The words are
matched as written in the file: a name split, escaped or encoded to get past the check is
no way round it (CLAUDE.md, the owner's brief for stage 9); a place that must keep the old
word is listed here.

    python tools/terms/terms.py            # lists what it finds, exit 1 when anything
"""

from __future__ import annotations

import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# `coop`, `co-op`, `co_op` in any case, as a word or the start of a word or of a part of a
# CamelCase name (`CoopError`, `NVFCoop`, `nvf_coop`), and not the start of `cooper`,
# `cooperate`, `cooperative` (English; `CoopError` is still found) or the end of a word (`scoop`).
OLD = re.compile(r"(?:(?<![A-Za-z])[Cc][Oo][-_]?[Oo][Pp]|(?<=[a-z0-9])Co[-_]?op|(?<=[A-Z])C[Oo][-_]?[Oo][Pp])(?!er)")
# The old packet magic.
MAGIC = re.compile(r"\bNVCO\b")


@dataclass(frozen=True)
class Allow:
    glob: str
    reason: str
    lines: str | None = None  # a pattern the line must match; None: the whole file


ALLOW: list[Allow] = [
    # Not ours.
    Allow("engine/vendor/**", "third-party sources, kept as published"),
    Allow("**/LICENSE*", "licence texts, kept as published"),
    # History: what was written then stays as written (git history and published builds
    # are not rewritten, the owner's brief).
    Allow("docs/handoff/**", "handoffs and playtest lists: dated history"),
    Allow("docs/design/online-server.md", "the online work's dated notes (§20-26) name what each step was called then"),
    Allow("docs/design/online-replication.md", "dated notes of the replication work", lines=r"\b(was|were|before|renamed|old)\b"),
    Allow("docs/status.md", "the history line of the rename", lines=r"(renamed|stage 9|before)"),
    Allow("tools/release/notes/**", "published release notes"),
    Allow("CHANGELOG*", "published release notes"),
    Allow("**", "the parity runs' recorded names (slots-coop-2p-exit, ship13-17), cited as [observed]", lines=r"slots-coop"),
    # The one-shot migration and what it must still recognise.
    Allow("crates/fnv-save/src/rename_migration.rs", "converts saves, the token, the INI key and the save key from the old names"),
    Allow("crates/fnv-save/src/lib.rs", "refuses a save of the old container and names the conversion", lines=r"(Unmigrated|rename_migration|container 1|old)"),
    Allow("engine/nvf-store/src/lib.rs", "schema 11 converts the old world snapshots", lines=r"(OLD_|rename|nvf\.save\.header/1)"),
    Allow("engine/nvf-net/src/net/mod.rs", "the old magic, to count and log another build's packets", lines=r"(OLD_MAGIC|NVCO|another build|before)"),
    Allow("engine/nvf-net/src/net/tests.rs", "a packet of an old build", lines=r"(OLD_MAGIC|NVCO|old)"),
    Allow("engine/nvforever/src/setup.rs", "moves the old assets folder and runs the home's migration", lines=r"(coop-assets|old|rename_migration)"),
    Allow("engine/nvforever/src/config_migration.rs", "converts the server's old settings files"),
    Allow("crates/nvf-launcher/src/launch.rs", "removes the old online exe and home folder names", lines=r"(OLD_|old|tidy_old_online|Co-op|coop)"),
    Allow("crates/nvf-launcher/src/firewall.rs", "removes the old firewall rule", lines=r"(OLD_RULE|old|Co-Op)"),
    Allow("crates/fnvtool/src/online_cmd.rs", "`fnvtool online migrate` describes what it converts", lines=r"(migrat|old|before)"),
    # This check itself.
    Allow("tools/terms/**", "the check names the words it looks for"),
]


def glob_regex(glob: str) -> re.Pattern[str]:
    out, i = [], 0
    while i < len(glob):
        if glob.startswith("**/", i):
            out.append("(?:.*/)?")
            i += 3
        elif glob.startswith("**", i):
            out.append(".*")
            i += 2
        elif glob[i] == "*":
            out.append("[^/]*")
            i += 1
        elif glob[i] == "?":
            out.append("[^/]")
            i += 1
        else:
            out.append(re.escape(glob[i]))
            i += 1
    return re.compile("".join(out) + r"\Z")


def old_words(text: str) -> list[str]:
    return [m.group(0) for m in OLD.finditer(text)] + [m.group(0) for m in MAGIC.finditer(text)]


def allowed(path: str, line: str | None, allow: list[Allow] = ALLOW) -> bool:
    for a in allow:
        if glob_regex(a.glob).match(path) and (a.lines is None or (line is not None and re.search(a.lines, line, re.I))):
            return True
    return False


def scan_file(path: str, data: bytes, allow: list[Allow] = ALLOW) -> list[str]:
    """The findings in one file: `path: name` for its name, `path:N: line` for a line."""
    found = []
    if old_words(path) and not allowed(path, None, allow) and not allowed(path, path, allow):
        found.append(f"{path}: the file's name")
    if b"\0" in data[:8192]:
        return found
    text = data.decode("utf-8", errors="replace")
    for n, line in enumerate(text.splitlines(), 1):
        if old_words(line) and not allowed(path, line, allow):
            found.append(f"{path}:{n}: {line.strip()[:160]}")
    return found


def tracked(root: Path = ROOT) -> list[str]:
    r = subprocess.run(["git", "-C", str(root), "ls-files", "-z"], capture_output=True, check=True)
    return [p for p in r.stdout.decode("utf-8").split("\0") if p]


def scan(root: Path = ROOT, allow: list[Allow] = ALLOW) -> list[str]:
    found = []
    for path in tracked(root):
        f = root / path
        if not f.is_file():
            continue
        found += scan_file(path, f.read_bytes(), allow)
    return found


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    found = scan()
    for line in found:
        print(line)
    if found:
        print(f"{len(found)} uses of the old online terminology (co-op): rename them to online, "
              "or add the place to tools/terms/terms.py's ALLOW with its reason", file=sys.stderr)
        return 1
    print("no old online terminology")
    return 0


if __name__ == "__main__":
    sys.exit(main())
