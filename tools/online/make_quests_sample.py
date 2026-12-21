"""Write OnlineQuestsSample.esp: dialogue topics for the repeatable quests of the `quests` script package.

docs/design/online-server.md section 26.207. The server's `quests` package
(tools/online/server/scripts/quests) keeps a quest as a character's variable; a quest's
`offer` and `done` are dialogue topics of a plugin, which the package's gates hide and
show (26.203). This plugin has those topics, and nothing else, for six quests that can be
taken again and again, given by two people of Goodsprings:

- Sunny Smiles: ten gecko hides; two gecko eggs; five pieces of coyote meat.
- Easy Pete: five pieces of scrap metal; six pieces of gecko meat; six mantis forelegs.

All six are paid for what the player brings, never for kills (the owner, 2026-12-20; the
ids `gecko_hunt`, `coyote_hunt` and `mantis_hunt` are kept from when they counted kills,
so that a character's taken quests go on). Each giver has one more topic, which tells the
player how its quests stand: without it a giver whose quests are all taken has nothing to
say and the conversation closes itself after the greeting.

Each giver gets a greeting of this plugin's that opens the conversation on its topics
(as tools/online/make_daily_sample.py does for Chet; the masters' greetings may be barks
that end it under `quests = own`), and each topic's line offers them again. A topic has
one line with no condition and no result:
whether it is listed, and what choosing it does, is the package's (the gates and
listeners `quest.define` sets from a row's `offer` and `done`).

Only names and FormIDs of the master are written (the two NPC_ records: GSSunnySmiles
0x00104E84, GSEasyPete 0x00104C7F [observed: `fnvtool esm inventory FalloutNV.esm`]), no
game content; the lines are NVForever's own words.

    python tools/online/make_quests_sample.py <folder> [--lang en|ru]

The folder gets OnlineQuestsSample.esp and quests-rows.toml: the `[[config.quests]]` rows
for the package's package.toml (the shipped package.toml has the English ones). Put the
plugin in the server's NVForever home `mods` folder (never the game's Data folder) and
name it in server.toml's `plugins`; the players' games fetch it from the server. `--lang
ru` writes the lines and the quests' names in Russian (the plugin's text in Windows-1251).
"""

import argparse
import struct
from pathlib import Path

PLUGIN = "OnlineQuestsSample.esp"
SUNNY = 0x00104E84  # FalloutNV.esm NPC_ GSSunnySmiles
PETE = 0x00104C7F  # FalloutNV.esm NPC_ GSEasyPete
GREETING = 0x000000C8  # FalloutNV.esm DIAL GREETING
# This plugin's own forms: load-order index 01 inside the file (one master).
TALK_QUEST = 0x01000800
FIRST = 0x01000810

# A giver: its NPC_ record and its greeting, in each language.
GIVERS = {
    "sunny": (SUNNY, {"en": "Looking for work? There's always something the town is short of.", "ru": "Ищешь работу? Городу всегда чего-нибудь не хватает."}),
    "pete": (PETE, {"en": "Well, howdy. Could use a hand, if you've got one to spare.", "ru": "Ну здравствуй. Помощь мне бы не помешала, если есть время."}),
}

# A giver's topic on how its quests stand (the package's `[config.givers.<key>]`).
STATUS = {
    "sunny": ("MPQSunnyStatus", {"en": ("What did you need again?", "Let me go over it. Bring the lot and you get paid."), "ru": ("Что тебе было нужно?", "Давай напомню. Принесёшь всё, тогда и заплачу.")}),
    "pete": ("MPQPeteStatus", {"en": ("What was I bringing you?", "Memory's going, eh? Here's how we stand."), "ru": ("Что я должен был принести?", "Память подводит? Вот как обстоят дела.")}),
}

# The quests: the package's row (id, kind, item or match, count, the reward, the wait) and
# the four lines of its two topics: what the player says, what the giver answers.
# The rewards and the waits are defaults nobody confirmed [design].
QUESTS = [
    {
        "id": "gecko_hides", "giver": "sunny", "edid": "MPQGeckoHides", "kind": "fetch", "item": "GeckoHide", "count": 10,
        "caps": 150, "xp": 120, "cooldown": 3600,
        "name": {"en": "Ten gecko hides", "ru": "Десять шкур гекко"},
        "offer": {"en": ("Need any hides?", "Ten gecko hides, whole ones. I pay for a full bundle, come back when you have it."),
                  "ru": ("Шкуры нужны?", "Десять шкур гекко, целых. Плачу за полную связку, приходи, когда соберёшь.")},
        "done": {"en": ("Here are your ten gecko hides.", "Good hides. Here's your pay. I'll want more before long."),
                 "ru": ("Вот десять шкур гекко.", "Хорошие шкуры. Держи плату. Скоро понадобятся ещё.")},
    },
    {
        "id": "gecko_hunt", "giver": "sunny", "edid": "MPQGeckoHunt", "kind": "fetch", "item": "GeckoEgg", "count": 2,
        "caps": 80, "xp": 150, "cooldown": 1800,
        "name": {"en": "Gecko eggs", "ru": "Яйца гекко"},
        "offer": {"en": ("Geckos giving you trouble?", "They're nesting by the wells again. Bring me two gecko eggs and I'll make it worth your while."),
                  "ru": ("Гекко досаждают?", "Опять гнездятся у колодцев. Принеси два яйца гекко, и я в долгу не останусь.")},
        "done": {"en": ("Two gecko eggs, as asked.", "Fewer of them to chase off the wells. Here, you earned it."),
                 "ru": ("Вот два яйца гекко.", "Меньше придётся гонять от колодцев. Держи, заслужил.")},
    },
    {
        "id": "coyote_hunt", "giver": "sunny", "edid": "MPQCoyoteHunt", "kind": "fetch", "item": "CoyoteMeat", "count": 5, "level": 2,
        "caps": 70, "xp": 120, "cooldown": 1800,
        "name": {"en": "Coyote meat", "ru": "Мясо койотов"},
        "offer": {"en": ("What about the coyotes?", "A pack keeps circling the bighorners, and the dogs need feeding. Bring me five pieces of coyote meat."),
                  "ru": ("А что с койотами?", "Стая кружит возле толсторогов, а собак надо кормить. Принеси пять кусков мяса койота.")},
        "done": {"en": ("Five pieces of coyote meat.", "Cheyenne will be glad of it. Take this."),
                 "ru": ("Вот пять кусков мяса койота.", "Шайенн будет рада. Возьми.")},
    },
    {
        "id": "scrap_metal", "giver": "pete", "edid": "MPQScrapMetal", "kind": "fetch", "item": "SpareParts", "count": 5,
        "caps": 60, "xp": 60, "cooldown": 3600,
        "name": {"en": "Scrap for Pete", "ru": "Металлолом для Пита"},
        "offer": {"en": ("Need anything fixed up?", "The pump's falling apart. Bring me five pieces of scrap metal and I'll pay you for them."),
                  "ru": ("Надо что-нибудь починить?", "Насос разваливается. Принеси пять кусков металлолома, я заплачу.")},
        "done": {"en": ("Five pieces of scrap metal, as asked.", "That'll hold her together a while. Much obliged."),
                 "ru": ("Пять кусков металлолома, как просил.", "Этого хватит на какое-то время. Премного благодарен.")},
    },
    {
        "id": "gecko_meat", "giver": "pete", "edid": "MPQGeckoMeat", "kind": "fetch", "item": "NVGeckoMeat", "count": 6,
        "caps": 50, "xp": 50, "cooldown": 3600,
        "name": {"en": "Meat for the saloon", "ru": "Мясо для салуна"},
        "offer": {"en": ("Is the saloon short of anything?", "Meat. Six pieces of gecko meat would feed the place for a day."),
                  "ru": ("В салуне чего-нибудь не хватает?", "Мяса. Шесть кусков мяса гекко кормят заведение целый день.")},
        "done": {"en": ("Six pieces of gecko meat.", "Fresh enough. Here's what it's worth."),
                 "ru": ("Шесть кусков мяса гекко.", "Достаточно свежее. Вот, сколько оно стоит.")},
    },
    {
        "id": "mantis_hunt", "giver": "pete", "edid": "MPQMantisHunt", "kind": "fetch", "item": "MantisLeg", "count": 6,
        "caps": 70, "xp": 120, "cooldown": 1800,
        "name": {"en": "Mantis forelegs", "ru": "Лапы богомолов"},
        "offer": {"en": ("Any pests around?", "Mantises, up by the old schoolhouse. Bring me six of their forelegs, if you would."),
                  "ru": ("Вредители завелись?", "Богомолы, у старой школы. Принеси шесть их лап, будь добр.")},
        "done": {"en": ("Six mantis forelegs.", "Folks can walk by the schoolhouse again. Here."),
                 "ru": ("Вот шесть лап богомолов.", "Мимо школы снова можно ходить. Держи.")},
    },
]


def sub(sig: bytes, data: bytes) -> bytes:
    return sig + struct.pack("<H", len(data)) + data


def record(sig: bytes, fid: int, subs: list, flags: int = 0) -> bytes:
    payload = b"".join(subs)
    return sig + struct.pack("<IIIIHH", len(payload), flags, fid, 0, 15, 0) + payload


def group(label: bytes, gtype: int, body: bytes) -> bytes:
    return b"GRUP" + struct.pack("<I", 24 + len(body)) + label + struct.pack("<i", gtype) + b"\0" * 8 + body


class Writer:
    """The plugin's text in one code page: ASCII for English, Windows-1251 for Russian."""

    def __init__(self, lang: str):
        self.lang = lang
        self.page = "cp1251" if lang == "ru" else "ascii"

    def z(self, s: str) -> bytes:
        return s.encode(self.page) + b"\0"

    def info(self, fid: int, speaker: int, text: str, choices: tuple = ()) -> bytes:
        """A line of `speaker` with no condition and empty begin and end scripts."""
        trdt = struct.pack("<II4sB3xI4s", 0, 50, b"\0" * 4, 1, 0, b"\0" * 4)
        empty = sub(b"SCHR", b"\0" * 4 + struct.pack("<IIIHH", 0, 0, 0, 0, 1))
        subs = [sub(b"DATA", bytes([0, 0, 0, 0])), sub(b"QSTI", struct.pack("<I", TALK_QUEST)),
                sub(b"TRDT", trdt), sub(b"NAM1", self.z(text)), sub(b"NAM2", b"\0"), sub(b"NAM3", b"\0")]
        subs += [sub(b"TCLT", struct.pack("<I", t)) for t in choices]
        subs += [empty, sub(b"NEXT", b""), empty, sub(b"ANAM", struct.pack("<I", speaker))]
        return record(b"INFO", fid, subs)

    def topic(self, fid: int, edid: str, prompt: str, line: bytes) -> bytes:
        # DATA: type 0 (Topic), flags 0; listed by the greeting's choices.
        subs = [sub(b"EDID", edid.encode("ascii") + b"\0"), sub(b"FULL", self.z(prompt)), sub(b"PNAM", struct.pack("<f", 50.0)), sub(b"DATA", bytes([0, 0]))]
        return record(b"DIAL", fid, subs) + group(struct.pack("<I", fid), 7, line)

    def plugin(self) -> bytes:
        # Each quest's two topics and their lines take four FormIDs in a row.
        fid = FIRST
        dials = {}
        of_giver = {g: [] for g in GIVERS}
        for q in QUESTS:
            for part in ("offer", "done"):
                dials[q["id"], part] = fid
                of_giver[q["giver"]].append(fid)
                fid += 2
        greetings = fid
        fid += len(GIVERS)
        status = {}
        for g in GIVERS:
            status[g] = fid
            of_giver[g].append(fid)
            fid += 2
        topics = b""
        for q in QUESTS:
            speaker = GIVERS[q["giver"]][0]
            for part in ("offer", "done"):
                prompt, answer = q[part][self.lang]
                dial = dials[q["id"], part]
                # After the line the giver's topics are on offer again (those the package
                # lets through), so a player hands in one quest and takes the next in
                # one conversation.
                line = self.info(dial + 1, speaker, answer, tuple(of_giver[q["giver"]]))
                topics += self.topic(dial, q["edid"] + part.capitalize(), prompt, line)
        for g, (edid, words) in STATUS.items():
            prompt, answer = words[self.lang]
            topics += self.topic(status[g], edid, prompt, self.info(status[g] + 1, GIVERS[g][0], answer, tuple(of_giver[g])))
        hellos = b""
        for i, (g, (speaker, words)) in enumerate(GIVERS.items()):
            hellos += self.info(greetings + i, speaker, words[self.lang], tuple(of_giver[g]))
        # Priority 100: its greetings come before the masters' (their quests are at 50 and below).
        talk = record(b"QUST", TALK_QUEST, [sub(b"EDID", b"OnlineQuestsSampleTalk\0"), sub(b"DATA", struct.pack("<BBxxf", 0x01, 100, 5.0))])
        body = group(b"QUST", 0, talk) + group(b"DIAL", 0, group(struct.pack("<I", GREETING), 7, hellos) + topics)
        # HEDR's count: records plus groups after the header [observed: `fnvtool esm stats`]:
        # the quest, each quest's two topics and two lines, each giver's greeting, its status
        # topic and that topic's line; the two
        # top groups, the greeting's group, each topic's group.
        records = 1 + 4 * len(QUESTS) + 3 * len(GIVERS)
        groups = 2 + 1 + 2 * len(QUESTS) + len(GIVERS)
        hedr = struct.pack("<fiI", 1.34, records + groups, 0x800 + (fid & 0xFFF))
        header = record(b"TES4", 0, [sub(b"HEDR", hedr), sub(b"MAST", b"FalloutNV.esm\0"), sub(b"DATA", b"\0" * 8)])
        return header + body


def rows(lang: str) -> str:
    """The package's `[[config.quests]]` rows for these quests."""
    out = ["# The quests of OnlineQuestsSample.esp (tools/online/make_quests_sample.py writes the plugin\n# and these rows)."]
    for q in QUESTS:
        out += ["", "[[config.quests]]", f'id = "{q["id"]}"', f'name = "{q["name"][lang]}"', f'giver = "{q["giver"]}"', f'kind = "{q["kind"]}"']
        if q["kind"] == "fetch":
            out.append(f'item = "{q["item"]}"')
        else:
            out.append("match = [" + ", ".join(f'"{m}"' for m in q["match"]) + "]")
        out.append(f'count = {q["count"]}')
        if q.get("party"):
            out.append("party = true")
        if q.get("level"):
            out.append(f'level = {q["level"]}')
        out += [f'offer = "{q["edid"]}Offer"', f'done = "{q["edid"]}Done"', f'caps = {q["caps"]}', f'xp = {q["xp"]}', f'cooldown = {q["cooldown"]}']
    return "\n".join(out) + "\n"


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("folder", type=Path)
    ap.add_argument("--lang", choices=("en", "ru"), default="en", help="the language of the lines and of the quests' names (default en)")
    a = ap.parse_args()
    a.folder.mkdir(parents=True, exist_ok=True)
    (a.folder / PLUGIN).write_bytes(Writer(a.lang).plugin())
    (a.folder / "quests-rows.toml").write_text(rows(a.lang), encoding="utf-8", newline="\n")
    print(f"wrote {a.folder / PLUGIN} and quests-rows.toml ({len(QUESTS)} quests, {a.lang})")


if __name__ == "__main__":
    main()
