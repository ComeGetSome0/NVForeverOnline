//! A netbot's action script (`--script <file>` or `NVF_NETBOT_SCRIPT`, online-server.md
//! §26.49): steps a bot takes in order, each with the messages a player's game sends for it
//! (nothing else: no test door of the server's). After each step the bot prints one line:
//! the step, what the server answered (or that it refused nothing), and the bot's state
//! after it (where it stands, its health, the counts of the items the step names as the
//! server last said them).
//!
//! The file: one step a line, `#` starts a comment. A line `@2 ...` is bot 2's (bot 1's
//! without). Numbers are decimal or `0x` hex. A value may be a name given by `let`, or one
//! the bot heard: `$made` (the reference the server made of the last drop), `$body` (its
//! body after a death), `$stock` (the last merchant's goods' container), `$view` (the last
//! container shown), `$file:<path>` (a hex reference read from a file once it names one),
//! `@<account>` (that player's slot). A step ending in `x2` (`x3`...) is sent that many
//! times under one number. After each step the bot waits `pace` seconds (2 by default) for
//! the answers before the next.
//!
//! Steps:
//! - `wait <s>`, `pace <s>`, `let <name> <value>`
//! - `say <text>`, `near <text>`, `fsay <text>` (the Everyone, Nearby and Faction channels;
//!   `/god` is a command)
//! - `wield <weapon>`, `unwield`, `wear <item>`, `takeoff <item>` (the equip intents and
//!   the state's weapon and worn list)
//! - `use <item> [n]`, `spend <item> <n>`, `mods <weapon> <flags>` (intents)
//! - `drop <item> <n> [mods] [condition]`, `pickup <reference>`
//! - `open <container>`, `close <container>`, `put <container> <item> <n>`,
//!   `take <container> <item> <n>`, `steal <npc> <item> <n> [put]`, `sneak on|off`
//! - `hit <target> <damage> [weapon] [location] [crit]` (target: a reference, or
//!   `player <name>`), `hurt <amount>`, `fell`, `respawn [choice]`
//! - `barter-open <merchant> [stock]`, `barter <merchant> <stock> [sell=<item>*<n>,...]
//!   [buy=<item>*<n>,...] [paid=<caps>]`, `craft <recipe> <times> uses=... makes=...`
//! - `wager <game> <payer> <place> <item> <change> [with=<name>,...]` (`nvf_play::wager`:
//!   payer 0 casino, 1 house, 2 an NPC, 3 players; game 100 a trade between players)
//! - `goto <x> <y> [z]`, `goto npc <reference>`, `goto player <name>`, `goto home`
//! - `hearvar <name> <text>`: the number after `<text>` in the newest line heard, as
//!   `$name` (a vault an admin placed, its notice).
//! - `goto body` (where it last fell), `waitchat <text>` (until a chat line with it is
//!   heard: a cue between bots, or a notice: a server console's `say`, the bank's)
//! - `sync` (its items' sum, twice: the server answers one that parts with its own),
//!   `ask` (asks for its kept character again, mid-session: §26.189)
//! - `enter interior|world <cell or worldspace> <x> <y> <z>` (through a door: where the
//!   door's other side puts it; walk to the door first)
//! - `talk <npc>`, `choose <n>`, `leave`, `door <reference> open|close`,
//!   `unlock <reference> [terminal]`, `gm <item> <n>` (a game master's spawn)
//! - `bank <terminal> open|close|back|row <n>|amount <n>` (a server's terminal, §26.59:
//!   the screen's messages, the page's number the last the server sent; `$terminal` is the
//!   first of the server's terminals heard)

use nvf_net::net::{self, flag, intent, npc_flag, Event, Place, PlayerId, PlayerState, Progress, Session};
use nvf_net::repl::{self, chat_channel, Chat, Gm, Life, Loose, Stash, Term, Trade, Wager};
use std::collections::{BTreeMap, HashMap};

/// How fast a bot walks to a point (game units a second: a run).
const SPEED: f32 = 350.0;
/// Close enough to a point walked to (game units).
const THERE: f32 = 48.0;
/// The longest a `waitchat` waits for its cue (seconds): another bot's script may be long.
const CUE_WAIT: f32 = 150.0;
/// How long after its log-in a bot waits for the server to put it somewhere before it
/// sends its own place (seconds).
const PUT_WAIT: f32 = 5.0;
/// The longest a walk or a value waited for takes (seconds) before the step gives up.
const GIVE_UP: f32 = 30.0;
/// A hit's target word for another player, its public id after it (protocol 183,
/// nvforever `online::wire::encode_hit_on`).
const PLAYER_TARGET: u32 = u32::MAX;
/// The Mojave's worldspace: the cell a bot's drop and death name.
pub const MOJAVE: u32 = 0x000D_A726;

/// A value in a step: a number, a name, or one the bot hears.
#[derive(Clone, Debug)]
enum Val {
    Num(u32),
    Var(String),
    File(String),
    Player(String),
}

#[derive(Clone, Debug)]
enum Target {
    Point([f32; 3]),
    Npc(Val),
    Player(String),
    Home,
    /// Where it last fell (its body).
    Body,
}

#[derive(Clone, Debug)]
enum Cmd {
    Wait(f32),
    Pace(f32),
    Let(String, Val),
    Say(u8, String),
    Wield(Val),
    Unwield,
    Wear(Val),
    TakeOff(Val),
    Intent(u8, Val, i32),
    Drop { item: Val, n: i32, mods: u8, condition: Option<f32> },
    Pickup(Val),
    Open(Val),
    Close(Val),
    Move { put: bool, container: Val, item: Val, n: i32 },
    Steal { victim: Val, item: Val, n: i32, put: bool },
    Sneak(bool),
    Hit { target: Target, damage: f32, weapon: Option<Val>, location: i32, crit: bool },
    Hurt(f32),
    Fell,
    Respawn(u8),
    BarterOpen(Val, Val),
    Barter { merchant: Val, stock: Val, sell: Vec<(Val, i32)>, buy: Vec<(Val, i32)>, paid: i32 },
    Craft { recipe: Val, times: i32, uses: Vec<(Val, i32)>, makes: Vec<(Val, i32)> },
    Wager { game: u8, payer: u8, place: Val, item: Val, change: i32, with: Vec<String> },
    Goto(Target),
    /// Wait until a chat line with this text is heard (another bot's cue).
    WaitChat(String),
    /// `hearvar <name> <text>`: the number after `<text>` in the newest chat line or notice
    /// heard that holds it, as `$name` (a vault an admin placed, §26.83).
    HearVar(String, String),
    Sync,
    /// `ask`: asks for its kept character again, as a game whose answer was lost does
    /// (§26.189: the server answers with its own copy and reads nothing).
    Ask,
    Talk(Val),
    Choose(u8),
    Leave,
    Door(Val, bool),
    /// Through a door to another place: where its game puts it on the other side (the
    /// server takes it when a door it knows leads there).
    Enter(Place, [f32; 3]),
    Unlock(Val, bool),
    Gm(Val, i32),
    /// A server's terminal: what its screen sends.
    Bank(Val, BankDo),
}

/// What a `bank` step sends.
#[derive(Clone, Copy, Debug)]
enum BankDo {
    Open,
    Close,
    Back,
    Row(u16),
    Amount(u32),
}

/// One line of the script.
#[derive(Clone, Debug)]
pub struct Step {
    text: String,
    cmd: Cmd,
    times: u8,
}

fn num(s: &str) -> Result<u32, String> {
    let s = s.trim();
    let r = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => s.parse::<i64>().ok().map(|v| v as u32),
    };
    r.ok_or(format!("not a number: {s}"))
}

fn int(s: &str) -> Result<i32, String> {
    num(s).map(|v| v as i32)
}

fn float(s: &str) -> Result<f32, String> {
    s.parse::<f32>().map_err(|_| format!("not a number: {s}"))
}

fn val(s: &str) -> Result<Val, String> {
    if let Some(p) = s.strip_prefix("$file:") {
        Ok(Val::File(p.to_string()))
    } else if let Some(v) = s.strip_prefix('$') {
        Ok(Val::Var(v.to_string()))
    } else if let Some(p) = s.strip_prefix('@') {
        Ok(Val::Player(p.to_string()))
    } else if s.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) {
        Ok(Val::Var(s.to_string()))
    } else {
        num(s).map(Val::Num)
    }
}

/// `item*n,item*n`.
fn stacks(s: &str) -> Result<Vec<(Val, i32)>, String> {
    s.split(',').filter(|p| !p.is_empty()).map(|p| {
        let (i, n) = p.split_once('*').unwrap_or((p, "1"));
        Ok((val(i)?, int(n)?))
    }).collect()
}

fn target(a: &[&str]) -> Result<(Target, usize), String> {
    match a.first().copied() {
        Some("player") => Ok((Target::Player(a.get(1).ok_or("player: whose?")?.trim_start_matches('@').to_string()), 2)),
        Some("npc") => Ok((Target::Npc(val(a.get(1).ok_or("npc: which?")?)?), 2)),
        Some("home") => Ok((Target::Home, 1)),
        Some("body") => Ok((Target::Body, 1)),
        Some(x) => Ok((Target::Npc(val(x)?), 1)),
        None => Err("no target".into()),
    }
}

fn parse_cmd(words: &[&str], rest: &str) -> Result<Cmd, String> {
    let a = &words[1..];
    let need = |k: usize| if a.len() < k { Err(format!("`{}` takes {k} values", words[0])) } else { Ok(()) };
    let kv = |k: &str| a.iter().find_map(|w| w.strip_prefix(k).and_then(|v| v.strip_prefix('=')));
    Ok(match words[0] {
        "wait" => { need(1)?; Cmd::Wait(float(a[0])?) }
        "pace" => { need(1)?; Cmd::Pace(float(a[0])?) }
        "let" => { need(2)?; Cmd::Let(a[0].to_string(), val(a[1])?) }
        "say" => Cmd::Say(chat_channel::GLOBAL, rest.to_string()),
        "near" => Cmd::Say(chat_channel::NEAR, rest.to_string()),
        "fsay" => Cmd::Say(chat_channel::FACTION, rest.to_string()),
        "wield" => { need(1)?; Cmd::Wield(val(a[0])?) }
        "unwield" => Cmd::Unwield,
        "wear" => { need(1)?; Cmd::Wear(val(a[0])?) }
        "takeoff" => { need(1)?; Cmd::TakeOff(val(a[0])?) }
        "use" => { need(1)?; Cmd::Intent(intent::USE, val(a[0])?, a.get(1).map_or(Ok(1), |n| int(n))?) }
        "spend" => { need(2)?; Cmd::Intent(intent::SPENT, val(a[0])?, int(a[1])?) }
        "mods" => { need(2)?; Cmd::Intent(intent::MODS, val(a[0])?, int(a[1])?) }
        "drop" => { need(2)?; Cmd::Drop { item: val(a[0])?, n: int(a[1])?, mods: a.get(2).map_or(Ok(0), |m| num(m))? as u8, condition: a.get(3).map(|c| float(c)).transpose()? } }
        "pickup" => { need(1)?; Cmd::Pickup(val(a[0])?) }
        "open" => { need(1)?; Cmd::Open(val(a[0])?) }
        "close" => { need(1)?; Cmd::Close(val(a[0])?) }
        "put" | "take" => { need(3)?; Cmd::Move { put: words[0] == "put", container: val(a[0])?, item: val(a[1])?, n: int(a[2])? } }
        "steal" => { need(3)?; Cmd::Steal { victim: val(a[0])?, item: val(a[1])?, n: int(a[2])?, put: a.get(3) == Some(&"put") } }
        "sneak" => Cmd::Sneak(a.first() != Some(&"off")),
        "hit" => {
            let (t, k) = target(a)?;
            let r = &a[k..];
            Cmd::Hit { target: t, damage: float(r.first().ok_or("hit: how much?")?)?, weapon: r.get(1).map(|w| val(w)).transpose()?, location: r.get(2).map_or(Ok(0), |l| l.parse::<i32>().map_err(|_| format!("not a location: {l}")))?, crit: r.get(3) == Some(&"crit") }
        }
        "hurt" => { need(1)?; Cmd::Hurt(float(a[0])?) }
        "fell" => Cmd::Fell,
        "respawn" => Cmd::Respawn(a.first().map_or(Ok(0), |c| num(c))? as u8),
        "barter-open" => { need(1)?; Cmd::BarterOpen(val(a[0])?, a.get(1).map_or(Ok(Val::Num(0)), |s| val(s))?) }
        "barter" => { need(2)?; Cmd::Barter { merchant: val(a[0])?, stock: val(a[1])?, sell: stacks(kv("sell").unwrap_or(""))?, buy: stacks(kv("buy").unwrap_or(""))?, paid: kv("paid").map_or(Ok(0), int)? } }
        "craft" => { need(2)?; Cmd::Craft { recipe: val(a[0])?, times: int(a[1])?, uses: stacks(kv("uses").unwrap_or(""))?, makes: stacks(kv("makes").unwrap_or(""))? } }
        "wager" => { need(5)?; Cmd::Wager { game: num(a[0])? as u8, payer: num(a[1])? as u8, place: val(a[2])?, item: val(a[3])?, change: int(a[4])?, with: kv("with").map(|w| w.split(',').map(|p| p.trim_start_matches('@').to_string()).collect()).unwrap_or_default() } }
        "goto" => {
            if a.first().is_some_and(|w| w.starts_with(|c: char| c == '-' || c.is_ascii_digit())) {
                need(2)?;
                Cmd::Goto(Target::Point([float(a[0])?, float(a[1])?, a.get(2).map_or(Ok(f32::NAN), |z| float(z))?]))
            } else {
                Cmd::Goto(target(a)?.0)
            }
        }
        "sync" => Cmd::Sync,
        "ask" => Cmd::Ask,
        "waitchat" => Cmd::WaitChat(rest.to_string()),
        "hearvar" => {
            need(2)?;
            Cmd::HearVar(a[0].to_string(), rest.trim_start().strip_prefix(a[0]).unwrap_or("").trim().to_string())
        }
        "talk" => { need(1)?; Cmd::Talk(val(a[0])?) }
        "choose" => { need(1)?; Cmd::Choose(num(a[0])? as u8) }
        "leave" => Cmd::Leave,
        "enter" => {
            need(5)?;
            let cell = num(a[1])?;
            let place = match a[0] {
                "interior" => Place::Interior(cell),
                "world" => Place::Exterior(cell),
                w => return Err(format!("enter: interior or world, not {w}")),
            };
            Cmd::Enter(place, [float(a[2])?, float(a[3])?, float(a[4])?])
        }
        "door" => { need(1)?; Cmd::Door(val(a[0])?, a.get(1) != Some(&"close")) }
        "unlock" => { need(1)?; Cmd::Unlock(val(a[0])?, a.get(1) == Some(&"terminal")) }
        "gm" => { need(2)?; Cmd::Gm(val(a[0])?, int(a[1])?) }
        "bank" => {
            need(2)?;
            let what = match (a[1], a.get(2)) {
                ("open", _) => BankDo::Open,
                ("close", _) => BankDo::Close,
                ("back", _) => BankDo::Back,
                ("row", Some(n)) => BankDo::Row(num(n)? as u16),
                ("amount", Some(n)) => BankDo::Amount(num(n)?),
                (w, _) => return Err(format!("bank: open, close, back, row <n> or amount <n>, not {w}")),
            };
            Cmd::Bank(val(a[0])?, what)
        }
        w => return Err(format!("no such step: {w}")),
    })
}

/// The script's steps by bot (0 for the first).
pub fn parse(text: &str) -> Result<BTreeMap<usize, Vec<Step>>, String> {
    let mut out: BTreeMap<usize, Vec<Step>> = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (bot, line) = match line.strip_prefix('@') {
            Some(r) => {
                let (b, l) = r.split_once(char::is_whitespace).ok_or(format!("line {}: a bot and no step", n + 1))?;
                (b.parse::<usize>().map_err(|_| format!("line {}: no bot {b}", n + 1))?.max(1) - 1, l.trim())
            }
            None => (0, line),
        };
        let mut words: Vec<&str> = line.split_whitespace().collect();
        let mut times = 1;
        if let Some(t) = words.last().and_then(|w| w.strip_prefix('x')).and_then(|t| t.parse::<u8>().ok()).filter(|_| words.len() > 1) {
            times = t.clamp(1, 10);
            words.pop();
        }
        let rest = line.split_once(char::is_whitespace).map_or("", |r| r.1).trim();
        let cmd = parse_cmd(&words, rest).map_err(|e| format!("line {}: {e}", n + 1))?;
        out.entry(bot).or_default().push(Step { text: words.join(" "), cmd, times });
    }
    Ok(out)
}

/// The old test aids as a script for the first bot (`NVF_NETBOT_STASH`, `_DROP`,
/// `_PICKUP`): the same messages, the steps one after another.
pub fn shortcuts(stash: Option<&str>, drop: Option<i32>, pick_up: bool, pick_ref: Option<u32>) -> String {
    let mut s = String::new();
    if drop.is_some() || pick_ref.is_some() {
        s.push_str("wait 5\n");
    }
    if let Some(n) = drop {
        s.push_str(&format!("drop 0x0000000F {n} x2\n"));
        if pick_up {
            s.push_str("wait 4\npickup $made x2\n");
        }
    }
    if let Some(r) = pick_ref {
        s.push_str(&format!("pickup {r:#010X} x2\n"));
    }
    if let Some(f) = stash {
        let c = format!("$file:{f}");
        for step in [
            format!("open {c}"),
            format!("put {c} 0x0000000F 10"),
            format!("take {c} 0x0000000F 4"),
            format!("take {c} 0x0000000F 1000"),
            format!("put {c} 0x00015169 5"),
            format!("take {c} 0x00015169 2 x2"),
            format!("take {c} 0x0000000F 4 x2"),
            format!("open {c}"),
        ] {
            s.push_str(&step);
            s.push('\n');
        }
    }
    s
}

/// What a step heard: the answers, and whether one refused it.
#[derive(Default)]
struct Heard {
    notes: Vec<String>,
    refused: bool,
}

/// A bot running its script.
pub struct Runner {
    bot: usize,
    steps: Vec<Step>,
    next: usize,
    /// The step under way: its line, what it heard, when it may end.
    doing: Option<(usize, Heard, f32)>,
    /// When the next step may start; when the script began (after the log-in's sync).
    due: f32,
    started: Option<f32>,
    pace: f32,
    vars: HashMap<String, u32>,
    pub feet: [f32; 3],
    /// Whether the server has put it somewhere yet (its state is sent from then on).
    pub placed: bool,
    home: [f32; 3],
    place: Place,
    yaw: f32,
    walking: Option<(Target, f32)>,
    /// A chat line waited for, since when; heard. The chat lines heard, and how many of
    /// them a `waitchat` has looked at (a cue heard before its step began still counts).
    awaiting: Option<(String, f32)>,
    chat: Vec<String>,
    chat_seen: usize,
    /// What a step heard while it was sent (its line's first notes).
    early: Vec<String>,
    woke: bool,
    fell_at: [f32; 3],
    sneaking: bool,
    down: bool,
    weapon: u32,
    worn: Vec<u32>,
    attacks: u16,
    /// Its items as the server last said them (the sync, the counts it sends), and its
    /// own moves since.
    items: BTreeMap<u32, i32>,
    health: Option<f32>,
    xp: Option<i32>,
    serial: u32,
    intents: u32,
    me: Option<u8>,
    names: HashMap<String, PlayerId>,
    players: HashMap<PlayerId, [f32; 3]>,
    npcs: HashMap<u32, ([f32; 3], u8)>,
    syncs: nvf_net::parts::Reassembly,
    /// Steps whose answer came, and steps refused (for the summary).
    pub done: usize,
    pub refused: usize,
}

impl Runner {
    pub fn new(bot: usize, mut steps: Vec<Step>, home: [f32; 3]) -> Self {
        // First the server's items, as its game would ask them (a sync).
        steps.insert(0, Step { text: "sync (its items at the start)".into(), cmd: Cmd::Sync, times: 1 });
        Self {
            bot,
            steps,
            next: 0,
            doing: None,
            due: 0.0,
            started: None,
            pace: 2.0,
            vars: HashMap::new(),
            feet: home,
            placed: false,
            home,
            place: Place::Exterior(MOJAVE),
            yaw: 0.0,
            walking: None,
            awaiting: None,
            chat: Vec::new(),
            chat_seen: 0,
            early: Vec::new(),
            woke: false,
            fell_at: home,
            sneaking: false,
            down: false,
            weapon: 0,
            worn: Vec::new(),
            attacks: 0,
            items: BTreeMap::new(),
            health: None,
            xp: None,
            serial: 0,
            intents: 0,
            me: None,
            names: HashMap::new(),
            players: HashMap::new(),
            npcs: HashMap::new(),
            syncs: nvf_net::parts::Reassembly::default(),
            done: 0,
            refused: 0,
        }
    }

    fn say(&self, text: &str) {
        println!("netbot {}: {text}", self.bot + 1);
    }

    /// Its state for the link.
    pub fn state(&self) -> PlayerState {
        let mut s = PlayerState::at(self.place, self.feet, self.yaw);
        s.weapon = self.weapon;
        s.attacks = self.attacks;
        s.flags = if self.sneaking { flag::SNEAKING } else { 0 } | if self.down { flag::DOWN } else { 0 } | if self.weapon != 0 { flag::DRAWN } else { 0 };
        for (k, w) in self.worn.iter().take(net::MAX_WORN).enumerate() {
            s.worn[k] = *w;
        }
        s.worn_len = self.worn.len().min(net::MAX_WORN) as u8;
        s
    }

    pub fn finished(&self) -> bool {
        self.next >= self.steps.len() && self.doing.is_none()
    }

    /// Logged in: the server's items asked first (a sync), then the steps.
    pub fn logged_in(&mut self, s: &mut Session, t: f32) {
        if self.started.is_some() {
            return;
        }
        let _ = s;
        self.started = Some(t);
        // Its character made or come back on the server first.
        self.due = t + 3.0;
        self.say(&format!("script: {} steps", self.steps.len() - 1));
    }

    fn send_sync(&mut self, s: &mut Session) {
        let sum = net::inventory_sum(self.items.iter().map(|(f, n)| (*f, *n)));
        for _ in 0..2 {
            s.send_progress(Progress::InvCheck { serial: self.intents, sum });
        }
    }

    fn get(&self, v: &Val) -> Result<u32, String> {
        match v {
            Val::Num(n) => Ok(*n),
            Val::Var(k) => self.vars.get(k).copied().ok_or(format!("${k} is not known yet")),
            Val::File(p) => std::fs::read_to_string(p).ok().and_then(|t| u32::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok()).ok_or(format!("{p} names no reference yet")),
            Val::Player(n) => self.names.get(n).copied().ok_or(format!("player {n} not heard yet")),
        }
    }

    /// A player's public id, as the server named it (protocol 183).
    fn slot(&self, name: &str) -> Result<PlayerId, String> {
        self.names.get(name).copied().ok_or(format!("player {name} not heard yet"))
    }

    /// The counts of the items a step names, as the bot knows them.
    fn counts_of(&self, step: &Step) -> String {
        let mut forms: Vec<u32> = Vec::new();
        let mut add = |v: &Val| {
            if let Ok(f) = self.get(v) {
                if !forms.contains(&f) {
                    forms.push(f);
                }
            }
        };
        match &step.cmd {
            Cmd::Wield(i) | Cmd::Wear(i) | Cmd::TakeOff(i) | Cmd::Intent(_, i, _) | Cmd::Gm(i, _) => add(i),
            Cmd::Drop { item, .. } | Cmd::Move { item, .. } | Cmd::Steal { item, .. } | Cmd::Wager { item, .. } => add(item),
            Cmd::Barter { sell, buy, .. } => {
                add(&Val::Num(0x0000_000F));
                sell.iter().chain(buy).for_each(|(i, _)| add(i));
            }
            Cmd::Craft { uses, makes, .. } => uses.iter().chain(makes).for_each(|(i, _)| add(i)),
            Cmd::Hit { weapon: Some(w), .. } => add(w),
            Cmd::Bank(..) => add(&Val::Num(0x0000_000F)),
            _ => {}
        }
        forms.iter().map(|f| format!("{f:#010X}={}", self.items.get(f).copied().unwrap_or(0))).collect::<Vec<_>>().join(" ")
    }

    fn report(&mut self, k: usize, heard: Heard) {
        let step = &self.steps[k];
        let outcome = if heard.refused {
            self.refused += 1;
            format!("REFUSED: {}", heard.notes.join("; "))
        } else if heard.notes.is_empty() && matches!(step.cmd, Cmd::Sync) {
            // A sum the server took as its own is not answered.
            let list: Vec<String> = self.items.iter().filter(|(_, n)| **n > 0).take(16).map(|(f, n)| format!("{f:#010X}x{n}")).collect();
            format!("its items are the server's: {}", list.join(" "))
        } else if heard.notes.is_empty() {
            "no refusal heard".to_string()
        } else {
            format!("answered: {}", heard.notes.join("; "))
        };
        self.done += 1;
        let counts = self.counts_of(step);
        let hp = self.health.map_or("?".to_string(), |h| format!("{h:.0}"));
        let life = if self.down { " DOWN" } else { "" };
        println!(
            "netbot {}: step {} `{}`{}: {outcome} | at ({:.0}, {:.0}, {:.0}) health {hp}{life}, {} stacks{}{}",
            self.bot + 1,
            k + 1,
            step.text,
            if step.times > 1 { format!(" x{}", step.times) } else { String::new() },
            self.feet[0],
            self.feet[1],
            self.feet[2],
            self.items.values().filter(|n| **n > 0).count(),
            if counts.is_empty() { "" } else { ", " },
            counts
        );
    }

    fn note(&mut self, text: String, refused: bool) {
        match self.doing.as_mut() {
            Some((_, h, _)) => {
                h.notes.push(text);
                h.refused |= refused;
            }
            None => self.say(&format!("heard {text}")),
        }
    }

    /// Each round: the step under way ended, the next started, the walk taken a step on.
    pub fn tick(&mut self, s: &mut Session, t: f32, dt: f32) {
        if let Some((target, since)) = self.walking.clone() {
            match self.walk(&target, dt) {
                Ok(true) => {
                    self.walking = None;
                    self.note(format!("arrived after {:.1} s", t - since), false);
                }
                Ok(false) if t - since > GIVE_UP => {
                    self.walking = None;
                    self.note("did not get there in time".into(), true);
                }
                Ok(false) => return,
                Err(e) => {
                    self.walking = None;
                    self.note(e, true);
                }
            }
            self.due = t + self.pace;
        }
        if let Some((text, since)) = self.awaiting.clone() {
            if std::mem::take(&mut self.woke) {
                self.awaiting = None;
                self.due = t;
            } else if t - since > CUE_WAIT {
                self.awaiting = None;
                self.note(format!("\"{text}\" not heard"), true);
                self.due = t;
            } else {
                return;
            }
        }
        // A server that puts a new player nowhere (no first-join point): its game's own
        // place stands, sent from a few seconds after the log-in.
        if !self.placed && self.started.is_some_and(|s| t - s > PUT_WAIT) {
            self.placed = true;
        }
        if self.started.is_none() || t < self.due {
            return;
        }
        if let Some((k, heard, _)) = self.doing.take() {
            self.report(k, heard);
        }
        let Some(step) = self.steps.get(self.next).cloned() else { return };
        // A value not heard yet: the step waits for it (up to GIVE_UP).
        let start = *self.vars.entry(format!("#waited{}", self.next)).or_insert((t * 1000.0) as u32) as f32 / 1000.0;
        match self.run(s, &step, t) {
            Ok(wait) => {
                self.doing = Some((self.next, Heard { notes: std::mem::take(&mut self.early), refused: false }, t));
                self.next += 1;
                self.due = t + wait.unwrap_or(self.pace);
            }
            Err(e) if e.ends_with("yet") && t - start < GIVE_UP => {
                self.due = t + 0.5;
            }
            Err(e) => {
                self.doing = Some((self.next, Heard { notes: vec![format!("not sent: {e}")], refused: true }, t));
                self.next += 1;
                self.due = t;
            }
        }
    }

    /// One step's messages; `Some(seconds)` to wait other than the pace.
    fn run(&mut self, s: &mut Session, step: &Step, t: f32) -> Result<Option<f32>, String> {
        let times = step.times;
        let reliable = |s: &mut Session, m: Vec<u8>| {
            for _ in 0..times {
                s.send_reliable(None, m.clone());
            }
        };
        match &step.cmd {
            Cmd::Wait(w) => return Ok(Some(*w)),
            Cmd::Pace(p) => {
                self.pace = *p;
                return Ok(Some(0.0));
            }
            Cmd::Let(k, v) => {
                let v = self.get(v)?;
                self.vars.insert(k.clone(), v);
                return Ok(Some(0.0));
            }
            Cmd::Say(channel, text) => reliable(s, repl::pack_chat(&Chat::Say { channel: *channel, text: text.clone() })),
            Cmd::Wield(w) => {
                let w = self.get(w)?;
                self.intent(s, intent::EQUIP, w, 0, times);
                self.weapon = w;
            }
            Cmd::Unwield => {
                if self.weapon != 0 {
                    let w = self.weapon;
                    self.intent(s, intent::UNEQUIP, w, 0, times);
                }
                self.weapon = 0;
            }
            Cmd::Wear(i) => {
                let i = self.get(i)?;
                self.intent(s, intent::EQUIP, i, 0, times);
                if !self.worn.contains(&i) {
                    self.worn.push(i);
                }
            }
            Cmd::TakeOff(i) => {
                let i = self.get(i)?;
                self.intent(s, intent::UNEQUIP, i, 0, times);
                self.worn.retain(|w| *w != i);
            }
            Cmd::Intent(kind, item, n) => {
                let item = self.get(item)?;
                self.intent(s, *kind, item, *n, times);
                if *kind == intent::USE || *kind == intent::SPENT {
                    *self.items.entry(item).or_default() -= n;
                }
            }
            Cmd::Drop { item, n, mods, condition } => {
                let base = self.get(item)?;
                self.serial += 1;
                let local = 0xFF80_0000 + self.serial;
                reliable(s, repl::pack_loose(&Loose::Dropped { serial: self.serial, local, base, count: *n, cell: self.cell(), pos: self.feet, rot: [0.0; 3], mods: *mods, condition: *condition }));
                *self.items.entry(base).or_default() -= n;
            }
            Cmd::Pickup(r) => {
                let reference = self.get(r)?;
                self.serial += 1;
                reliable(s, repl::pack_loose(&Loose::Took { serial: self.serial, reference }));
            }
            Cmd::Open(c) => {
                let container = self.get(c)?;
                reliable(s, repl::pack_stash(&Stash::Open { container }));
            }
            Cmd::Close(c) => {
                let container = self.get(c)?;
                reliable(s, repl::pack_stash(&Stash::Close { container }));
            }
            Cmd::Move { put, container, item, n } => {
                let (container, item) = (self.get(container)?, self.get(item)?);
                self.serial += 1;
                let serial = self.serial;
                let m = if *put { Stash::Put { serial, container, item, count: *n } } else { Stash::Take { serial, container, item, count: *n } };
                reliable(s, repl::pack_stash(&m));
                // As a menu does: moved in its own game at once, given back on a refusal.
                *self.items.entry(item).or_default() += if *put { -n } else { *n };
            }
            Cmd::Steal { victim, item, n, put } => {
                let (victim, item) = (self.get(victim)?, self.get(item)?);
                self.serial += 1;
                self.vars.insert("#steal".into(), self.serial);
                self.vars.insert("#steal_item".into(), item);
                self.vars.insert("#steal_n".into(), if *put { (-n) as u32 } else { *n as u32 });
                reliable(s, repl::pack_stash(&Stash::Steal { serial: self.serial, victim, item, count: *n, put: *put }));
            }
            Cmd::Sneak(on) => self.sneaking = *on,
            Cmd::Hit { target, damage, weapon, location, crit } => {
                let (reference, player) = match target {
                    Target::Player(name) => (PLAYER_TARGET, Some(self.slot(name)?)),
                    Target::Npc(v) => (self.get(v)?, None),
                    _ => return Err("hit: no such target".into()),
                };
                let weapon = match weapon {
                    Some(w) => self.get(w)?,
                    None => self.weapon,
                };
                self.attacks = self.attacks.wrapping_add(1);
                let mut b = Vec::with_capacity(20);
                b.extend_from_slice(&reference.to_le_bytes());
                if let Some(p) = player {
                    b.extend_from_slice(&p.to_le_bytes());
                }
                b.extend_from_slice(&damage.to_le_bytes());
                b.extend_from_slice(&weapon.to_le_bytes());
                b.extend_from_slice(&(*location as u32).to_le_bytes());
                b.push(*crit as u8);
                b.push(0); // no limb
                b.push(0); // no armour step: the damage as reckoned
                for _ in 0..times {
                    s.send_hit(b.clone());
                }
            }
            Cmd::Hurt(amount) => {
                for _ in 0..times {
                    s.send_progress(Progress::Hurt { cause: 0, amount: *amount });
                }
            }
            Cmd::Fell => {
                self.down = true;
                self.fell_at = self.feet;
                reliable(s, repl::pack_life(&Life::Fell { cell: self.cell(), pos: self.feet, yaw: self.yaw }));
            }
            Cmd::Respawn(choice) => reliable(s, repl::pack_life(&Life::Respawn { choice: *choice })),
            Cmd::BarterOpen(m, stock) => {
                let (merchant, stock) = (self.get(m)?, self.get(stock)?);
                self.vars.insert("#merchant".into(), merchant);
                reliable(s, repl::pack_trade(&Trade::Open { merchant, stock }));
            }
            Cmd::Barter { merchant, stock, sell, buy, paid } => {
                let (merchant, stock) = (self.get(merchant)?, self.get(stock)?);
                let sell = sell.iter().map(|(i, n)| self.get(i).map(|i| (i, *n))).collect::<Result<Vec<_>, _>>()?;
                let buy = buy.iter().map(|(i, n)| self.get(i).map(|i| (i, *n))).collect::<Result<Vec<_>, _>>()?;
                self.serial += 1;
                reliable(s, repl::pack_trade(&Trade::Barter { serial: self.serial, merchant, stock, sell, buy, paid: *paid }));
            }
            Cmd::Craft { recipe, times: k, uses, makes } => {
                let recipe = self.get(recipe)?;
                let uses = uses.iter().map(|(i, n)| self.get(i).map(|i| (i, *n))).collect::<Result<Vec<_>, _>>()?;
                let makes = makes.iter().map(|(i, n)| self.get(i).map(|i| (i, *n))).collect::<Result<Vec<_>, _>>()?;
                self.serial += 1;
                reliable(s, repl::pack_trade(&Trade::Craft { serial: self.serial, recipe, times: *k, uses, makes }));
            }
            Cmd::Wager { game, payer, place, item, change, with } => {
                let (place, item) = (self.get(place)?, self.get(item)?);
                let with = with.iter().map(|n| self.slot(n)).collect::<Result<Vec<_>, _>>()?;
                reliable(s, repl::pack_wager(&Wager { game: *game, payer: *payer, place, item, change: *change, with }));
                // As a game does: the stake off, the win on, in its own inventory at once.
                if *change != 0 {
                    *self.items.entry(item).or_default() += change;
                }
                // A weapon given away is no longer in its hands.
                if item == self.weapon && self.items.get(&item).copied().unwrap_or(0) <= 0 {
                    self.weapon = 0;
                }
            }
            Cmd::Goto(target) => {
                self.walking = Some((target.clone(), t));
                return Ok(Some(0.0));
            }
            Cmd::Sync => self.send_sync(s),
            Cmd::Ask => {
                for _ in 0..times {
                    s.send_progress(Progress::CharacterPart { to: 0, serial: 0, index: 0, total: 0, bytes: Vec::new() });
                }
            }
            Cmd::WaitChat(text) => {
                if let Some(k) = self.chat[self.chat_seen..].iter().position(|l| l.contains(text.as_str())) {
                    self.chat_seen += k + 1;
                    self.early.push(format!("\"{text}\" heard already"));
                } else {
                    self.chat_seen = self.chat.len();
                    self.awaiting = Some((text.clone(), t));
                }
                return Ok(Some(0.0));
            }
            Cmd::HearVar(name, text) => {
                let line = self.chat.iter().rev().find(|l| l.contains(text.as_str())).ok_or_else(|| format!("no line heard with \"{text}\""))?;
                let after = &line[line.find(text.as_str()).map_or(0, |i| i + text.len())..];
                let word = after.split_whitespace().next().unwrap_or("").trim_matches(|c: char| !c.is_ascii_hexdigit());
                let v = u32::from_str_radix(word.trim_start_matches("0x"), 16).map_err(|_| format!("no number after \"{text}\" in \"{line}\""))?;
                self.vars.insert(name.clone(), v);
                self.early.push(format!("${name} = {v:#010X}"));
            }
            Cmd::Talk(npc) => {
                let npc = self.get(npc)?;
                s.send_progress(Progress::TalkStart { npc });
            }
            Cmd::Choose(i) => s.send_progress(Progress::TalkChoose { index: *i }),
            Cmd::Leave => s.send_progress(Progress::TalkLeave),
            Cmd::Door(r, open) => {
                let r = self.get(r)?;
                s.send_door(r, *open);
            }
            Cmd::Enter(place, feet) => {
                self.place = *place;
                self.feet = *feet;
                // The NPCs heard were the last place's.
                self.npcs.clear();
            }
            Cmd::Unlock(r, terminal) => {
                let r = self.get(r)?;
                s.send_unlock(r, *terminal);
            }
            Cmd::Gm(item, n) => {
                let form = self.get(item)?;
                reliable(s, repl::pack_gm(&Gm::Spawn { form, count: *n }));
            }
            Cmd::Bank(t, what) => {
                let reference = self.get(t)?;
                let page = self.vars.get("#bankpage").copied().unwrap_or(0);
                self.serial += 1;
                let serial = self.serial;
                let m = match *what {
                    BankDo::Open => Term::Open { reference },
                    BankDo::Close => Term::Close { reference },
                    BankDo::Back => Term::Choose { reference, page, row: repl::TERM_BACK, serial },
                    BankDo::Row(row) => Term::Choose { reference, page, row, serial },
                    BankDo::Amount(value) => Term::Amount { reference, page, value, serial },
                };
                reliable(s, repl::pack_term(&m));
            }
        }
        Ok(None)
    }

    /// The cell a drop or a fall names: its interior, or its worldspace.
    fn cell(&self) -> u32 {
        match self.place {
            Place::Interior(c) | Place::Exterior(c) => c,
        }
    }

    fn intent(&mut self, s: &mut Session, kind: u8, form: u32, value: i32, times: u8) {
        self.intents += 1;
        for _ in 0..times {
            s.send_progress(Progress::Intents { serial: self.intents, list: vec![(kind, form, value)] });
        }
    }

    /// A step of the walk; true once there.
    fn walk(&mut self, target: &Target, dt: f32) -> Result<bool, String> {
        let to = match target {
            Target::Point(p) => [p[0], p[1], if p[2].is_nan() { self.feet[2] } else { p[2] }],
            Target::Home => self.home,
            Target::Body => self.fell_at,
            Target::Npc(v) => {
                let r = self.get(v)?;
                self.npcs.get(&r).map(|n| n.0).ok_or(format!("{r:#010X} is not among the NPCs heard"))?
            }
            Target::Player(name) => {
                let id = self.slot(name)?;
                *self.players.get(&id).ok_or(format!("{name}'s place is not heard"))?
            }
        };
        let d = [to[0] - self.feet[0], to[1] - self.feet[1], to[2] - self.feet[2]];
        let len = (d[0] * d[0] + d[1] * d[1]).sqrt();
        // An NPC or a player is walked up to, not into.
        let near = if matches!(target, Target::Npc(_) | Target::Player(_)) { 96.0 } else { THERE };
        if len <= near {
            self.feet[2] = to[2];
            return Ok(true);
        }
        let step = (SPEED * dt).min(len - near * 0.5);
        self.yaw = d[1].atan2(d[0]);
        self.feet = [self.feet[0] + d[0] / len * step, self.feet[1] + d[1] / len * step, self.feet[2] + d[2] * (step / len)];
        Ok(false)
    }

    /// What the bot heard, for its step and its state.
    pub fn hear(&mut self, e: &Event) {
        match e {
            Event::Welcomed(id) => self.me = Some(*id),
            Event::Joined { id, name, .. } | Event::Named { id, name } => {
                self.names.insert(name.clone(), *id);
            }
            Event::Left(id) => {
                self.players.remove(id);
            }
            Event::State { id, state } => {
                self.players.insert(*id, state.feet);
            }
            Event::Npcs(list) => {
                for n in list {
                    let was = self.npcs.insert(n.reference, (n.feet, n.flags));
                    let dead = n.flags & npc_flag::DEAD != 0;
                    if was.is_some_and(|w| w.1 & npc_flag::DEAD == 0) && dead {
                        self.note(format!("{:#010X} is dead now", n.reference), false);
                    }
                }
            }
            Event::Hit { hit, .. } if hit.len() >= 12 => {
                let by = u32::from_le_bytes(hit[0..4].try_into().unwrap_or_default());
                let dealt = f32::from_le_bytes(hit[8..12].try_into().unwrap_or_default());
                self.note(format!("hit by {by:#010X} for {dealt:.1}"), false);
            }
            Event::Progress { what, .. } => self.hear_progress(what),
            Event::Reliable { item, .. } => self.hear_reliable(item),
            _ => {}
        }
    }

    fn hear_progress(&mut self, what: &Progress) {
        let me = self.me;
        match what {
            Progress::CharDelta { to, items, health, xp } if Some(*to) == me => {
                for (f, n) in items {
                    self.items.insert(*f, *n);
                }
                if let Some(h) = health {
                    self.health = Some(*h);
                }
                if let Some(x) = xp {
                    self.xp = Some(*x);
                }
                let list: Vec<String> = items.iter().map(|(f, n)| format!("{f:#010X}={n}")).collect();
                let mut t = format!("the server's counts {}", list.join(" "));
                if let Some(h) = health {
                    t.push_str(&format!(" health {h:.0}"));
                }
                if let Some(x) = xp {
                    t.push_str(&format!(" xp {x}"));
                }
                // A count sent back for one of the step's own items is the server's refusal
                // of the bot's own move (an intent, a stake, a gain).
                let refused = self.doing.as_ref().is_some_and(|(k, ..)| matches!(self.steps[*k].cmd, Cmd::Intent(..) | Cmd::Wield(_) | Cmd::Wear(_) | Cmd::Wager { .. })) && !items.is_empty();
                self.note(t, refused);
            }
            Progress::CharSync { to, serial, index, total, bytes } if Some(*to) == me => {
                if let Some(whole) = self.syncs.take(0, *serial, *index, *total, bytes.clone()) {
                    match sync_items(&whole) {
                        Some(items) => {
                            let n = items.len();
                            self.items = items;
                            let list: Vec<String> = self.items.iter().take(16).map(|(f, c)| format!("{f:#010X}x{c}")).collect();
                            self.note(format!("the server's items: {n} stacks: {}{}", list.join(" "), if n > 16 { " ..." } else { "" }), false);
                        }
                        None => self.note("the server's items do not read".into(), false),
                    }
                }
            }
            Progress::CharacterPart { to, serial, index: 0, total, bytes } if Some(*to) == me && *total > 0 => {
                self.note(format!("the server's character (serial {serial}, {total} parts, the first {} bytes)", bytes.len()), false);
            }
            Progress::TalkView { to, total, .. } if Some(*to) == me => {
                self.note(if *total == 0 { "the talk ended".into() } else { format!("a talk's view ({total} parts)") }, false);
            }
            _ => {}
        }
    }

    fn hear_reliable(&mut self, item: &[u8]) {
        if let Some(m) = repl::unpack_stash(item) {
            match m {
                Stash::View { container, items, page, pages, .. } => {
                    self.vars.insert("view".into(), container);
                    if self.vars.contains_key("#merchant") && self.doing.as_ref().is_some_and(|(k, ..)| matches!(self.steps[*k].cmd, Cmd::BarterOpen(..))) {
                        self.vars.insert("stock".into(), container);
                    }
                    let list: Vec<String> = items.iter().take(8).map(|(f, n)| format!("{f:#010X}x{n}")).collect();
                    self.note(format!("view of {container:#010X} page {}/{pages}: {} stacks {}{}", page + 1, items.len(), list.join(" "), if items.len() > 8 { " ..." } else { "" }), false);
                }
                // What lies near, sent unasked (§26.65).
                Stash::Glance { container, items, page, pages, .. } => {
                    self.vars.insert("glance".into(), container);
                    let list: Vec<String> = items.iter().take(8).map(|(f, n)| format!("{f:#010X}x{n}")).collect();
                    self.note(format!("glance of {container:#010X} page {}/{pages}: {} stacks {}{}", page + 1, items.len(), list.join(" "), if items.len() > 8 { " ..." } else { "" }), false);
                }
                Stash::Refused { container, item, count, put, gone } => {
                    // Given back, as a menu would.
                    *self.items.entry(item).or_default() += if put { count } else { -count };
                    self.note(format!("{} of {item:#010X} {} {container:#010X} refused ({})", count, if put { "into" } else { "from" }, if gone { "gone already" } else { "out of reach" }), true);
                }
                Stash::Stolen { serial, how } => {
                    let ok = how == repl::stolen::DONE;
                    if ok && self.vars.get("#steal") == Some(&serial) {
                        let (item, n) = (self.vars.get("#steal_item").copied().unwrap_or(0), self.vars.get("#steal_n").copied().unwrap_or(0) as i32);
                        *self.items.entry(item).or_default() += n;
                    }
                    let why = match how {
                        repl::stolen::DONE => "unnoticed",
                        repl::stolen::CAUGHT => "caught",
                        repl::stolen::CAUGHT_BEFORE => "caught before",
                        _ => "not allowed",
                    };
                    self.note(format!("steal #{serial}: {why}"), !ok);
                }
                _ => {}
            }
        } else if let Some(l) = repl::unpack_loose(item) {
            match l {
                Loose::Made { local, host } => {
                    self.vars.insert("made".into(), host);
                    self.note(format!("made {host:#010X} (its {local:#010X})"), false);
                }
                Loose::Refused { reference, base, count } => {
                    *self.items.entry(base).or_default() -= count;
                    self.note(format!("pickup of {reference:#010X} refused ({count} of {base:#010X} given back)"), true);
                }
                _ => {}
            }
        } else if let Some(t) = repl::unpack_trade(item) {
            match t {
                Trade::Done { serial } => {
                    self.apply_trade();
                    self.note(format!("#{serial} done"), false);
                }
                Trade::Refused { serial, why } => self.note(format!("#{serial} refused: {why}"), true),
                Trade::Prices { merchant, stock, buy, sell } => {
                    self.vars.insert("stock".into(), stock);
                    self.note(format!("prices of {merchant:#010X} (goods {stock:#010X}): buy {buy:.2} sell {sell:.2}"), false);
                }
                Trade::Restocked { stock } => self.note(format!("{stock:#010X} restocked"), false),
                _ => {}
            }
        } else if let Some(l) = repl::unpack_life(item) {
            match l {
                Life::Body { container, points, wait } => {
                    // Dead: what it held and wore is in the body now (container 0: no
                    // body, it keeps them, a script's rule).
                    self.down = true;
                    if container != 0 {
                        self.weapon = 0;
                        self.worn.clear();
                    }
                    self.vars.insert("body".into(), container);
                    self.note(format!("its body is {container:#010X}; it can come back in {wait} s; points: {}", points.join(", ")), false);
                }
                Life::SpawnAt { world, interior, pos, yaw, kit } => {
                    self.down = false;
                    self.placed = true;
                    self.place = if interior != 0 { Place::Interior(interior) } else { Place::Exterior(world) };
                    (self.feet, self.yaw) = (pos, yaw);
                    for (f, n) in &kit {
                        *self.items.entry(*f).or_default() += n;
                    }
                    self.note(format!("placed at ({:.0}, {:.0}, {:.0}){}", pos[0], pos[1], pos[2], if kit.is_empty() { String::new() } else { format!(" with a kit of {} stacks", kit.len()) }), false);
                }
                _ => {}
            }
        } else if let Some(Chat::Line { channel, from, text }) = repl::unpack_chat(item) {
            self.chat.push(text.clone());
            if self.awaiting.as_ref().is_some_and(|(w, _)| text.contains(w.as_str())) {
                self.woke = true;
                self.chat_seen = self.chat.len();
            }
            self.note(format!("chat [{}] {}: {text}", match channel {
                chat_channel::NEAR => "near",
                chat_channel::FACTION => "faction",
                _ => "all",
            }, if from.is_empty() { "server" } else { &from }), false);
        } else if let Some(text) = repl::unpack_notice(item) {
            // A server console's `say`/`tell`, the bank's words: `waitchat` hears a notice too.
            {
                self.chat.push(text.clone());
                if self.awaiting.as_ref().is_some_and(|(w, _)| text.contains(w.as_str())) {
                    self.woke = true;
                    self.chat_seen = self.chat.len();
                }
            }
            let refused = text.contains("refused") || text.contains("failed") || text.contains("cannot") || text.contains("not ");
            self.note(format!("notice \"{text}\""), refused);
        } else if let Some(Gm::Role { admin }) = repl::unpack_gm(item) {
            self.note(format!("game master: {admin}"), false);
        } else if let Some(t) = repl::unpack_term(item) {
            match t {
                Term::Remote { references } => {
                    if let Some(first) = references.first() {
                        self.vars.insert("terminal".into(), *first);
                    }
                    self.note(format!("the server's terminals: {}", references.iter().map(|r| format!("{r:#010X}")).collect::<Vec<_>>().join(" ")), false);
                }
                Term::Page(p) => {
                    self.vars.insert("#bankpage".into(), p.page);
                    let refused = p.result.starts_with("Refused") || p.result.contains("too far") || p.result.contains("not working") || p.result.contains("closed");
                    let rows: Vec<String> = p.rows.iter().map(|(r, on)| if *on { r.clone() } else { format!("({r})") }).collect();
                    self.note(format!("page {}: {} | {} | {}{}", p.page, p.body.join("; "), rows.join(", "), p.result, if p.note.is_empty() { String::new() } else { format!(" | note: {}", p.note.join(" / ")) }), refused);
                }
                // A banker's screen and a vault the server opens (§26.105): `$banker`,
                // `$vaultbox` for the script's next steps (`bank $banker open`, `open $vaultbox`).
                Term::Show { reference } => {
                    self.vars.insert("banker".into(), reference);
                    self.note(format!("the server shows the banker {reference:#010X}'s screen"), false);
                }
                Term::OpenContainer { reference } => {
                    self.vars.insert("vaultbox".into(), reference);
                    self.note(format!("the server opens the vault {reference:#010X}"), false);
                }
                _ => {}
            }
        }
    }

    /// A barter or a recipe done: its moves in the bot's own items, as the menu makes them.
    fn apply_trade(&mut self) {
        let Some((k, ..)) = self.doing.as_ref() else { return };
        match self.steps[*k].cmd.clone() {
            Cmd::Barter { sell, buy, paid, .. } => {
                for (i, n) in sell {
                    if let Ok(i) = self.get(&i) {
                        *self.items.entry(i).or_default() -= n;
                    }
                }
                for (i, n) in buy {
                    if let Ok(i) = self.get(&i) {
                        *self.items.entry(i).or_default() += n;
                    }
                }
                *self.items.entry(0x0000_000F).or_default() += paid;
            }
            Cmd::Craft { times, uses, makes, .. } => {
                for (i, n) in uses {
                    if let Ok(i) = self.get(&i) {
                        *self.items.entry(i).or_default() -= n * times;
                    }
                }
                for (i, n) in makes {
                    if let Ok(i) = self.get(&i) {
                        *self.items.entry(i).or_default() += n * times;
                    }
                }
            }
            _ => {}
        }
    }

    /// The last step's line, at the end of the run.
    pub fn end(&mut self) {
        if let Some((k, heard, _)) = self.doing.take() {
            self.report(k, heard);
        }
        let left = self.steps.len().saturating_sub(self.next);
        println!("netbot {}: script: {} steps reported, {} refused, {left} not reached", self.bot + 1, self.done, self.refused);
    }
}

/// The items of a `CharSync`'s body (`{"items":{"<form>":<count>,...},...}`).
fn sync_items(b: &[u8]) -> Option<BTreeMap<u32, i32>> {
    let s = std::str::from_utf8(b).ok()?;
    let at = s.find("\"items\"")?;
    let rest = &s[at + 7..];
    let open = rest.find('{')?;
    let close = rest[open..].find('}')? + open;
    let mut out = BTreeMap::new();
    for pair in rest[open + 1..close].split(',').filter(|p| !p.trim().is_empty()) {
        let (k, v) = pair.split_once(':')?;
        out.insert(k.trim().trim_matches('"').parse().ok()?, v.trim().parse().ok()?);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_script_reads_by_bot_with_its_repeats() {
        let s = parse("# a comment\nlet caps 0xF\nput $file:x.txt caps 10 x2\n@2 say hello there\n@2 hit player Tester1 5.5 0x1 3 crit\nbarter 0x104C79 $stock sell=caps*3 buy=0x15169*1 paid=-20\n").unwrap();
        assert_eq!(s[&0].len(), 3);
        assert_eq!(s[&0][1].times, 2);
        assert!(matches!(s[&1][0].cmd, Cmd::Say(chat_channel::GLOBAL, ref t) if t == "hello there"));
        assert!(matches!(s[&1][1].cmd, Cmd::Hit { target: Target::Player(ref n), crit: true, location: 3, .. } if n == "Tester1"));
        assert!(matches!(s[&0][2].cmd, Cmd::Barter { paid: -20, ref sell, .. } if sell.len() == 1));
        assert!(parse("fly away").is_err());
    }

    #[test]
    fn the_old_aids_are_a_script() {
        let s = parse(&shortcuts(Some("f.txt"), Some(3), true, None)).unwrap();
        assert_eq!(s[&0].len(), 12);
        assert_eq!(s[&0][1].times, 2);
    }

    #[test]
    fn a_syncs_items_read() {
        let m = sync_items(br#"{"items":{"15":94,"86377":7},"character":{"a":1}}"#).unwrap();
        assert_eq!(m.get(&15), Some(&94));
        assert_eq!(m.get(&86377), Some(&7));
    }
}
