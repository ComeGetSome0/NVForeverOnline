"""A crew: real NVForever clients with no window that join an online server, keep by a player
and do what it says in the chat (docs/design/online-server.md, the crew's note).

    python crew.py [crew.toml]

Each member is a game of its own (`nvforever --play --headless --agent-bridge`), played over
the agent bridge (26.81), the way a player's keys play it, so the server checks it as a
player's. The orders are the bosses' chat lines, this console's lines, the lines added to
`orders.txt` beside the settings, and the numpad while the game's window is in front. An AI
agent may play a member beside this program (`play.py`): "<name> сам" leaves the member to it
until the next order. The accounts' passwords are made up here and kept beside the
members' folders; they are printed nowhere.
"""
import ctypes, json, math, os, queue, random, re, secrets, socket, subprocess, sys, threading, time, tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
PLUGINS = "FalloutNV.esm DeadMoney.esm HonestHearts.esm OldWorldBlues.esm LonesomeRoad.esm GunRunnersArsenal.esm ClassicPack.esm MercenaryPack.esm TribalPack.esm CaravanPack.esm".split()
# A member's place by the boss: behind and to the right, game units.
PLACES = [(130, -80), (150, 90), (250, -10), (240, -170), (260, 160), (360, -90), (370, 80)]


class Bridge:
    """One connection to a game's agent bridge."""

    def __init__(self, port):
        self.s = socket.create_connection(("127.0.0.1", port), timeout=5)
        self.s.settimeout(30)
        self.f = self.s.makefile("rw", encoding="utf-8", newline="\n")
        self.lock = threading.Lock()
        self("hello")

    def __call__(self, cmd, /, **args):
        with self.lock:
            self.f.write(json.dumps({"id": 1, "cmd": cmd, "args": args}) + "\n")
            self.f.flush()
            line = self.f.readline()
        if not line:
            raise OSError("the game closed the bridge")
        r = json.loads(line)
        if not r["ok"]:
            raise RuntimeError(r["error"])
        return r["result"]


def say(text):
    print(time.strftime("%H:%M:%S"), text, flush=True)


def bearing(a, b):
    """The compass heading from a to b, degrees."""
    return math.degrees(math.atan2(b[0] - a[0], b[1] - a[1])) % 360


def apart(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def turned(x, y):
    return abs((x - y + 180) % 360 - 180)


class Member:
    def __init__(self, crew, i, who, port):
        self.crew, self.i, self.port = crew, i, port
        self.name, self.calls = who["name"], [who["name"].lower()] + [c.lower() for c in who.get("calls", [])]
        self.female = who.get("female", False)
        self.wear = who.get("gives", [])
        self.place = PLACES[(i + crew.cfg.get("first-place", 0)) % len(PLACES)]
        self.home = crew.homes / self.name
        self.b = self.proc = None
        self.o = {}
        self.mode, self.ready, self.quit = "follow", False, False
        self.jobs = queue.Queue()
        self.later = []  # (when, function): what is done after a person's delay
        self.copied, self.chat = {}, None
        self.follow_on = False
        self.idle_at = time.time() + 8
        self.fire_on = None
        self.geared, self.goto_at, self.lost_since = 0, 0, None
        self.healed = self.calm_until = 0
        self.asked_gear = self.made = self.failed = False

    # The game.
    def start(self):
        c = self.crew.cfg
        self.home.joinpath("mods").mkdir(parents=True, exist_ok=True)
        key = self.home / "account.json"
        self.new = not key.exists()
        if self.new:
            key.write_text(json.dumps({"password": secrets.token_urlsafe(12), "registered": False}))
        self.account = json.loads(key.read_text())
        game = self.crew.game
        env = dict(os.environ, NVF_REPORTS="0", NVFOREVER_HOME=str(self.home), NVF_ACCOUNT_PASSWORD=self.account["password"],
                   NVF_PLAY_SCRIPT_FUNCTIONS=str(game / "schemas/script/functions.json"), NVF_SERVER_HZ=str(c.get("hz", 40)))
        args = [str(game / "nvforever.exe"), "--esm-schema", str(game / "schemas/fnv"), "--nif-schema", str(game / "schemas/nif"),
                "--data", str(Path(c["fnv"]) / "Data"), "--play", "--headless", "--join", c["server"], "--account", self.name,
                "--agent-bridge", str(self.port), "--agent-bridge-qa", "--cell", "Goodsprings"]
        if not self.account["registered"]:
            args.append("--register")
        args += ["--plugins", *PLUGINS]
        log = open(self.home / "crew.log", "w", encoding="utf-8", errors="replace")
        self.proc = subprocess.Popen(args, stdout=log, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL, env=env, creationflags=0x08000000)
        say(f"{self.name}: запускается")

    def join(self):
        """Connects and takes a new account's character through its menus; True once it plays."""
        end, was = time.time() + 420, None
        randomised, logged = 0, False
        while time.time() < end and not self.quit:
            try:
                # The game starts again with the server's plugins: a new connection then.
                if self.b is None:
                    self.b = Bridge(self.port)
                o = self.look(50, 1)
            except (OSError, RuntimeError, ValueError):
                self.b, logged = None, False
                self.still = (None, 0)
                time.sleep(1)
                continue
            recent = (o.get("messages") or {}).get("recent", [])
            # Playing and connected is not enough: the server's plugins may still be coming,
            # and the game starts again after them. The account's own message says it is in.
            logged = logged or f"Logged in as {self.name}" in recent
            refused = [m for m in recent if m.startswith("Not logged in")]
            if refused:
                say(f"{self.name}: {refused[-1]}")
                return False
            menu = o.get("script_menu") or {}
            kind = menu.get("kind") or ""
            if (o["state"], kind) != was:
                was = (o["state"], kind)
                say(f"{self.name}: {o['state']} {kind}")
            if kind == "race and looks":
                # The first row is the sex; Space makes a face at random.
                if self.female and not randomised:
                    self.keys("right")
                if randomised < 2 + self.i % 2:
                    randomised += 1
                    self.keys("space")
                else:
                    self.keys("enter", "enter")
            elif kind == "attributes":
                # Points spread over the attributes, then Done.
                if (menu.get("points_left") or 0) > 0:
                    self.keys("right", *(["down"] if random.random() < 0.6 else []))
                else:
                    self.keys("enter")
            elif kind.startswith("tag"):
                self.keys("enter", "down", "enter", "down", "enter", "a")
            elif kind == "message":
                # A notice (faction armour worn at the last leaving, say): read and closed.
                self.keys("enter")
            elif kind == "traits":
                self.made = True
                self.keys("a")
            elif o["state"] == "Playing" and not menu and (o.get("online") or {}).get("connected"):
                if logged and self.settled(o):
                    self.account["registered"] = True
                    (self.home / "account.json").write_text(json.dumps(self.account))
                    self.ready = True
                    say(f"{self.name}: на сервере")
                    return True
            time.sleep(0.4)
        return False

    def settled(self, o):
        """In play for some seconds with no menu coming up (a new character's menus follow the login)."""
        now = time.time()
        at = o["player"]["pos"]
        if getattr(self, "still", (None, 0))[0] is None:
            self.still = (at, now)
        return now - self.still[1] > (6 if self.account["registered"] or self.made else 25)

    def keys(self, *names):
        self.still = (None, 0)
        for k in names:
            self.b("key", key=k, seconds=0.08)
            time.sleep(0.25)

    def look(self, radius=60, most=1):
        self.o = self.b("observe", radius=radius, max=most)
        return self.o

    # The life in play.
    def run(self):
        while not self.quit:
            try:
                if self.b is None or not self.ready:
                    if not self.join():
                        self.failed = True
                        say(f"{self.name}: не вошёл (журнал {self.home / 'crew.log'})")
                        return
                self.turn()
                time.sleep(0.2)
            except (OSError, ValueError) as e:
                if self.quit:
                    return
                say(f"{self.name}: связь с игрой потеряна ({e})")
                self.b, self.ready, self.follow_on = None, False, False
                self.still = (None, 0)
                if self.proc.poll() is not None and not self.running():
                    self.failed = True
                    say(f"{self.name}: игра закрылась (журнал {self.home / 'crew.log'})")
                    return
                time.sleep(2)
            except (RuntimeError, KeyError, TypeError) as e:
                say(f"{self.name}: {e}")
                time.sleep(0.5)

    def running(self):
        """The game may have started itself again with the server's plugins."""
        for _ in range(20):
            try:
                socket.create_connection(("127.0.0.1", self.port), timeout=1).close()
                return True
            except OSError:
                time.sleep(1)
        return False

    def after(self, secs, f):
        self.later.append((time.time() + secs, f))

    def turn(self):
        now = time.time()
        o = self.look()
        # The chat keeps its last lines, each with the time it was heard; those of before
        # this member came are not for it.
        chat = {(c["at"], c["from"], c["text"]) for c in o.get("chat") or []}
        for _, who, text in sorted(chat - self.chat) if self.chat is not None else []:
            self.crew.heard(who, text)
        self.chat = chat
        while not self.jobs.empty():
            self.jobs.get()()
        due = [f for t, f in self.later if t <= now]
        self.later = [(t, f) for t, f in self.later if t > now]
        for f in due:
            f()
        me = o["player"]
        if me["down"]:
            self.follow_on, self.fire_on = False, None
            return
        if o["state"] != "Playing":
            return
        if now - self.geared > 12:
            self.geared = now
            self.gear()
        boss = self.crew.boss(o)
        if me["health"] and me["health"] < 0.45 * me["max_health"] and now - self.healed > 4:
            self.healed = now
            self.b("use_item", item="Stimpak")
        if self.crew.cfg.get("defend", True) and not self.fire_on and self.mode != "own" and now > self.calm_until:
            foes = [n for n in self.b("observe", radius=1100, max=30)["near"] if n.get("hostile")]
            if foes:
                self.fire_on = dict(foes[0], since=now, own=True)
        if self.fire_on:
            self.fight(boss)
            return
        if self.mode == "follow":
            self.keep(o, boss, now)
        if boss and boss["here"]:
            self.copy(me, boss)
        if self.mode in ("follow", "stay") and now > self.idle_at:
            self.idle_at = now + random.uniform(5, 16)
            self.fidget(o, boss)
        if self.mode == "wander" and now > self.idle_at:
            self.idle_at = now + random.uniform(5, 14)
            c, r = self.centre, random.uniform(120, 650)
            a = random.uniform(0, math.tau)
            self.b("walk_to", doors=True, x=c[0] + r * math.sin(a), y=c[1] + r * math.cos(a), z=c[2], within=60, walk=random.random() < 0.8)

    def keep(self, o, boss, now):
        if boss is None:
            self.follow_on = False
            return
        if not self.follow_on:
            self.b("follow", player=boss["name"], back=self.place[0], side=self.place[1])
            self.follow_on = True
            return
        status = (o.get("task") or {}).get("status", "")
        # Too far to walk (a fast travel): an admin's /goto, when the server lets it.
        far = not boss["here"] and "door" not in status or boss["here"] and boss["distance"] > 5000
        if not far:
            self.lost_since = None
        elif self.lost_since is None:
            self.lost_since = now
        elif now - self.lost_since > 5 + self.i and now - self.goto_at > 30:
            self.goto_at = now
            self.b("qa", cmd="line", line=f"/goto {boss['name']}")
            say(f"{self.name}: далеко, просится к {boss['name']} (/goto)")

    def copy(self, me, boss):
        """Crouches and draws its weapon as the boss does, a moment later."""
        for key, want, does in (("sneaking", boss["sneaking"], "sneak"), ("weapon_out", boss["weapon_out"], "weapon_out")):
            # At the boss's change of it, so an order to the member alone stands until then.
            was, self.copied[key] = self.copied.get(key, False), want
            if self.mode == "follow" and was != want:
                self.after(random.uniform(0.3, 1.6), lambda d=does, w=want: self.b("control", **{d: w}))

    def fidget(self, o, boss):
        """What a player standing about does: looks round, at the others, hops, steps."""
        if self.mode == "follow" and not (o.get("task") or {}).get("status", "").startswith("by "):
            return
        at, r = o["player"]["pos"], random.random()
        others = [p for p in (o.get("online") or {}).get("players", []) if p["here"] and 30 < p["distance"] < 900]
        if r < 0.35 and boss and boss["here"]:
            self.b("look", heading_deg=bearing(at, boss["pos"]) + random.uniform(-8, 8), pitch_deg=random.uniform(-6, 2), smooth=True)
        elif r < 0.6 and others:
            self.b("look", heading_deg=bearing(at, random.choice(others)["pos"]), pitch_deg=random.uniform(-6, 2), smooth=True)
        elif r < 0.9:
            self.b("look", heading_deg=random.uniform(0, 360), pitch_deg=random.uniform(-12, 8), smooth=True)
        elif r < 0.94:
            self.b("key", key="space", seconds=0.1)

    def gear(self):
        """Wears and takes in hand what it was given: the dearest weapon, one thing for each kind."""
        rows = self.b("inventory")["items"]
        if self.crew.cfg.get("ask-gear") and not self.asked_gear and self.wear and not any(r["kind"] in ("Apparel", "Armor") for r in rows):
            self.asked_gear = True
            for n, item in enumerate(self.wear):
                self.after(1 + n, lambda i=item: self.b("qa", cmd="give", item=i, count=1))
            self.geared = time.time() - 6
        guns = [r for r in rows if r["kind"] == "Weapon"]
        known = getattr(self, "known", set())
        fresh = [r for r in rows if r["item"] not in known]
        self.known = known | {r["item"] for r in rows}
        if guns and not any(g["equipped"] for g in guns) or any(r["kind"] == "Weapon" for r in fresh):
            best = max(guns, key=lambda r: r["value"])
            if not best["equipped"]:
                self.b("use_item", item=best["item"])
        for r in fresh:
            if r["kind"] in ("Apparel", "Armor") and not r["equipped"]:
                self.b("use_item", item=r["item"])

    # The orders.
    def free(self, mode):
        self.mode, self.follow_on, self.fire_on = mode, False, None
        self.idle_at = time.time() + random.uniform(4, 10)

    def do(self, what, boss, arg=None):
        """One order, given to the member's own thread after a person's delay."""
        self.jobs.put(lambda: self.after(random.uniform(0.2, 1.3), lambda: self.order(what, boss, arg)))

    def order(self, what, boss, arg):
        b, at = self.b, self.o["player"]["pos"]
        if what == "follow":
            self.free("follow")
        elif what == "own":
            self.free("own")
        elif what == "stay":
            b("stop")
            self.free("stay")
        elif what == "come" and boss:
            self.free("stay")
            a = math.radians(bearing(boss["pos"], at)) + (self.i - 2) * 0.35
            p = boss["pos"]
            b("walk_to", doors=True, x=p[0] + 150 * math.sin(a), y=p[1] + 150 * math.cos(a), z=p[2], within=35)
            self.face_later(p)
        elif what == "there" and boss:
            self.free("stay")
            pitch = min(boss["pitch_deg"], -0.1)
            reach = min(max(112 / math.tan(math.radians(-pitch)), 200), arg or 1600)
            h = math.radians(boss["heading_deg"])
            side = (self.i - 2) * 85
            p = boss["pos"]
            b("walk_to", doors=True, x=p[0] + reach * math.sin(h) + side * math.cos(h), y=p[1] + reach * math.cos(h) - side * math.sin(h), z=p[2], within=45)
        elif what == "line" and boss:
            self.free("stay")
            h, p = math.radians(boss["heading_deg"]), boss["pos"]
            side = (self.i - (len(self.crew.members) - 1) / 2) * 80
            b("walk_to", doors=True, x=p[0] + 280 * math.sin(h) + side * math.cos(h), y=p[1] + 280 * math.cos(h) - side * math.sin(h), z=p[2], within=20)
            self.face_later(p)
        elif what == "spread":
            self.free("stay")
            c = boss["pos"] if boss else at
            a = math.radians(bearing(c, at)) if apart(c, at) > 20 else self.i * 1.25
            a = a * 0.3 + self.i * 1.25
            b("walk_to", doors=True, x=c[0] + 520 * math.sin(a), y=c[1] + 520 * math.cos(a), z=c[2], within=50)
        elif what == "wander":
            self.free("wander")
            self.centre = boss["pos"] if boss and boss["here"] else at
            self.idle_at = time.time() + random.uniform(0, 4)
        elif what == "look" and boss:
            b("look", heading_deg=bearing(at, boss["pos"]), pitch_deg=0, smooth=True)
        elif what == "look_there" and boss:
            b("look", heading_deg=boss["heading_deg"], pitch_deg=boss["pitch_deg"], smooth=True)
        elif what in ("draw", "holster"):
            b("control", weapon_out=what == "draw")
        elif what in ("sneak", "rise"):
            if what == "rise":
                b("emote", emote="cancel")
            b("control", sneak=what == "sneak")
        elif what == "jump":
            b("key", key="space", seconds=0.1)
        elif what == "emote":
            if self.o["player"]["weapon_out"]:
                b("control", weapon_out=False)
                time.sleep(0.8)
            if self.mode == "follow":
                self.idle_at = time.time() + 20
            b("emote", emote=arg)
            self.idle_at = time.time() + (20 if self.mode != "wander" else 60)
        elif what == "fire":
            self.fire_on = dict(arg, since=time.time())
        elif what == "cease":
            self.calm_until = time.time() + 30
            self.end_fight(boss)
        elif what == "say":
            b("say", text=arg, channel="near")

    def face_later(self, p):
        self.idle_at = time.time() + 12
        for t in (3, 6):
            self.after(t, lambda: self.mode == "stay" and (self.o.get("task") or {}).get("status") == "arrived" and self.b("look", heading_deg=bearing(self.o["player"]["pos"], p), pitch_deg=0, smooth=True))

    def fight(self, boss):
        """Shoots the one named until it is dead, then others of its kind near."""
        f = self.fire_on
        near = self.look(2600, 60)["near"]
        live = [n for n in near if "health" in n and not n["dead"]]
        target = next((n for n in live if n["ref"] == f["ref"]), None)
        if target is None or f.get("own") and target["distance"] > 1800:
            target = next((n for n in live if n["hostile"] and n["distance"] < 1300 or n["name"] == f["name"] and not f.get("own")), None)
            f["since"] = time.time()
        if target is None or time.time() - f["since"] > 45:
            self.end_fight(boss)
            return
        f["ref"] = target["ref"]
        if not self.o["player"]["weapon_out"]:
            self.b("control", weapon_out=True)
            time.sleep(0.6)
        if target["distance"] > 1400:
            self.b("walk_to", doors=True, x=target["pos"][0], y=target["pos"][1], z=target["pos"][2], within=900)
            time.sleep(0.5)
            return
        self.b("control", fire_seconds=random.uniform(0.15, 0.5), at=target["ref"])
        time.sleep(random.uniform(0.5, 1.1))
        if target["distance"] < 260:
            self.b("move", forward=-1, right=random.uniform(-0.6, 0.6), seconds=0.7)
        elif random.random() < 0.15:
            self.b("move", right=random.choice((-1, 1)), forward=random.uniform(-0.3, 0.5), seconds=random.uniform(0.4, 0.9))

    def end_fight(self, boss):
        self.fire_on, self.follow_on = None, False
        self.b("stop")
        self.after(random.uniform(1, 3), lambda: self.b("control", weapon_out=bool(boss and boss["weapon_out"])))

    def stop(self):
        self.quit = True


EMOTES = [
    (r"\b(сад|сяд|присяд(ь|ьте) на)", "sit"), (r"\b(ляг|лож|полеж)", "lay"), (r"отжим|отожм", "pushups"), (r"танц|потанц", "dance"), (r"чечётк|чечетк", "tap-dance"),
    (r"тряси|попой|тверк", "booty-shake"), (r"помаш|помах|маши|привет", "wave"), (r"честь|салют", "salute"), (r"руки вверх|сдава", "hands-up"), (r"хлопа|похлоп|аплод", "clap"),
    (r"смей|посмей|ржи", "laugh"), (r"ура\b|радуй|ликуй", "cheer"), (r"на колен", "kneel"), (r"скрест", "arms-crossed"), (r"пожми плеч|плечами", "shrug"), (r"плачь|поплач", "cry"),
    (r"медит", "meditate"), (r"разомн|разминк", "warmup"), (r"покаж|укаж", "point"), (r"бойся|испуг|прячь", "cower"), (r"пресс", "situps"),
]
ORDERS = [
    (r"^сам(а|и)?$", "own"),
    (r"не стреля|прекрат\w* огонь|хватит|отбой", "cease"), (r"\bогонь|стреля|\bбей|\bмочи|атак|вал(и|ите)\b|\bв бой", "fire"), (r"за мной|пошли|погнали|ид[ёе]м|айда|следуй", "follow"),
    (r"ко мне|сюда|подойд|собер", "come"), (r"смотри\w* (сюда|на меня)|на меня", "look"), (r"смотри\w* (туда|там)|гляди\w* туда", "look_there"), (r"туда|впер[её]д", "there"),
    (r"в ряд|в лини|постро|шеренг", "line"), (r"разойд|рассыпьс|по сторонам", "spread"), (r"гуля|погуля|вольно|свободн", "wander"), (r"\bстой|\bстоя|\bждит|\bжди\b|на месте|останов", "stay"),
    (r"(достан|вынь|готовь)\w*( оружие| пушк| стволы?)?|стволы|к бою", "draw"), (r"(убер|спряч)\w* (оруж|пушк|ствол)", "holster"), (r"присяд|пригн|красться|крад", "sneak"),
    (r"встан|встать|подъ[её]м|вставай", "rise"), (r"прыг", "jump"),
]
# The orders that a person answers with a word.
YES = ["ок", "ага", "+", "ща", "да", "понял", "оки"]
GOING = {"follow": ["иду", "погнали", "го"], "come": ["иду", "бегу"], "there": ["погнали", "го"], "fire": ["погнали"]}
NUMPAD = {0x61: "за мной", 0x62: "стой", 0x63: "туда", 0x64: "разойдись", 0x65: "к бою", 0x66: "огонь", 0x67: "садись", 0x68: "танцуй", 0x69: "помаши", 0x60: "отбой", 0x6B: "ко мне", 0x6D: "убери оружие", 0x6A: "в ряд", 0x6F: "гуляйте", 0x6E: "встань"}


class Crew:
    def __init__(self, path):
        self.cfg = tomllib.loads(Path(path).read_text(encoding="utf-8"))
        base = Path(path).resolve().parent
        self.game = Path(self.cfg.get("game") or base)
        self.homes, self.orders = base / "members", base / self.cfg.get("orders", "orders.txt")
        # A second crew beside this one: its members' names, so their orders are not taken for everybody's.
        self.others = [c.lower() for c in self.cfg.get("others", [])]
        self.bosses = [b.lower() for b in self.cfg["bosses"]]
        self.members = [Member(self, i, who, self.cfg.get("first-port", 7810) + i) for i, who in enumerate(self.cfg["member"])]
        self.lines, self.lock = {}, threading.Lock()
        self.talk = self.cfg.get("answers", True)

    def boss(self, o):
        ps = (o.get("online") or {}).get("players", [])
        return next((p for b in self.bosses for p in ps if p["name"].lower() == b), None)

    def heard(self, who, text):
        """A chat line: several members hear it, it is taken once."""
        if who.lower() not in self.bosses:
            return
        now, key = time.time(), (who, text)
        with self.lock:
            again = now - self.lines.get(key, 0) < 1.5
            if not again:
                self.lines[key] = now
        if not again:
            self.take(text, who)

    def take(self, text, who=""):
        t = text.lower()
        members = [m for m in self.members if m.ready]
        named = [m for m in members if any(re.search(rf"(?<!\w){re.escape(c)}(?!\w)", t) for c in m.calls)]
        if not named and any(re.search(rf"(?<!\w){re.escape(c)}(?!\w)", t) for c in self.others):
            return
        to = named or members
        if not to:
            return
        words = re.sub("|".join(rf"(?<!\w){re.escape(c)}(?!\w)" for m in named for c in m.calls) or r"(?!)", " ", t).strip(" ,!.")
        view = next((m.o for m in members if self.boss(m.o)), {})
        boss = self.boss(view) if view else None
        spoken = re.match(r"^\s*(скажи(те)?|напиши(те)?)\s+(.+)$", words)
        if spoken:
            at = text.lower().find(spoken[4])
            m = random.choice(to)
            m.do("say", boss, text[at:at + len(spoken[4])] if at >= 0 else spoken[4])
            return
        what, arg = next(((w, None) for r, w in ORDERS if w in ("cease", "holster") and re.search(r, words)), (None, None))
        if what is None:
            what, arg = next((("emote", e) for r, e in EMOTES if re.search(r, words)), (None, None))
        if what is None:
            what = next((w for r, w in ORDERS if re.search(r, words)), None)
        if re.search(r"уходи|выйди|выходи с|дисконнект", words):
            say(f"{', '.join(m.name for m in to)}: выходят")
            for m in to:
                self.close(m)
            return
        if what is None:
            if not who:
                say("не понял: " + text)
            return
        if what == "fire":
            arg = self.aimed(members[0], boss)
            if arg is None:
                say("огонь: ты ни на кого не смотришь")
                return
        say(f"приказ {what} {arg or ''} -> {', '.join(m.name for m in to)}")
        for m in to:
            m.do(what, boss, arg)
        if self.talk and who and what != "say":
            for m in random.sample(to, min(len(to), random.choice((0, 1, 1, 2)))):
                m.jobs.put(lambda m=m: m.after(random.uniform(1.2, 3.5), lambda: m.b("say", text=random.choice(YES + 2 * GOING.get(what, [])), channel="near")))

    def aimed(self, m, boss):
        """The one the boss looks at: an actor within some degrees of its view."""
        if boss is None or not boss["here"]:
            return None
        near = m.b("observe", radius=5000, max=80)["near"]
        names = {p["name"].lower() for p in (m.o.get("online") or {}).get("players", [])} | {x.name.lower() for x in self.members}
        live = [n for n in near if "health" in n and not n["dead"] and n["name"].lower() not in names]
        # Off the middle of the view, the nearer the more; one that is hostile before one that is not.
        c = []
        for n in live:
            off, far = turned(bearing(boss["pos"], n["pos"]), boss["heading_deg"]), apart(boss["pos"], n["pos"])
            if off < 10 + 6000 / max(far, 150):
                c.append((off + far / 150 - (40 if n["hostile"] else 0), n))
        return min(c, key=lambda x: x[0])[1] if c else None

    def close(self, m):
        m.stop()
        m.ready = False
        pid = m.proc.pid
        # The game may have started itself again: the one on this member's own port.
        for p in {pid, *port_owner(m.port)}:
            subprocess.run(["taskkill", "/PID", str(p), "/F"], capture_output=True)

    def inbox(self, path):
        """Order lines another program adds to the file."""
        path.write_text("", encoding="utf-8")
        with open(path, encoding="utf-8", errors="replace") as f:
            while True:
                line = f.readline()
                if line.strip():
                    self.take(line.strip())
                elif not line:
                    # Emptied under us (another crew started beside it): from its start again.
                    if path.stat().st_size < f.tell():
                        f.seek(0)
                    time.sleep(0.2)

    def numpad(self):
        user, down = ctypes.windll.user32, set()
        while True:
            time.sleep(0.03)
            title = ctypes.create_unicode_buffer(200)
            user.GetWindowTextW(user.GetForegroundWindow(), title, 200)
            if "NVForever" not in title.value:
                continue
            for k, order in NUMPAD.items():
                if user.GetAsyncKeyState(k) & 0x8000:
                    if k not in down:
                        down.add(k)
                        self.take(order)
                else:
                    down.discard(k)

    def run(self):
        for m in self.members:
            m.start()
            threading.Thread(target=m.run, daemon=True).start()
            # One after another: five loading at once would fight for the disk and memory. A
            # new one's menus are waited for.
            end = time.time() + (240 if m.new else 15)
            while not (m.ready or m.quit or m.failed) and time.time() < end:
                time.sleep(0.5)
        threading.Thread(target=self.inbox, args=(self.orders,), daemon=True).start()
        if self.cfg.get("numpad", True):
            threading.Thread(target=self.numpad, daemon=True).start()
        end = time.time() + 120
        while not all(m.ready or m.quit or m.failed for m in self.members) and time.time() < end:
            time.sleep(0.5)
        say(f"готово: {sum(m.ready for m in self.members)} из {len(self.members)}. Приказы пиши сюда, в чат или жми на цифровом блоке; «выход» закрывает всех")
        try:
            for line in sys.stdin:
                if line.strip().lower() in ("выход", "exit", "quit"):
                    break
                if line.strip():
                    self.take(line.strip())
            else:
                while any(not (m.quit or m.failed) for m in self.members):
                    time.sleep(1)
        except KeyboardInterrupt:
            pass
        for m in self.members:
            self.close(m)


def port_owner(port):
    out = subprocess.run(["netstat", "-ano", "-p", "TCP"], capture_output=True, text=True, errors="replace").stdout
    return {int(l.split()[-1]) for l in out.splitlines() if f"127.0.0.1:{port} " in l and l.split()[2].endswith(":0")}


if __name__ == "__main__":
    Crew(sys.argv[1] if len(sys.argv) > 1 else HERE / "crew.toml").run()
