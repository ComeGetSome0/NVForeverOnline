//! An online server's Lua scripts (private fork, docs/design/online-server.md §26.63): the
//! server owner's packages of Luau scripts, run on the server only (no client gets or runs
//! them), acting on the world only through the server's own ways.
//!
//! - **Packages**: each folder of the scripts' folder (`scripts` in server.toml) is one
//!   package: its `main.luau` (or `main.lua`, `init.luau`), its own `package.toml`
//!   (permissions, `[config]`), its own Lua state with its own globals and memory limit.
//!   A package that fails to load is off, the others run.
//! - **Sandbox**: Luau's (`Lua::sandbox`): the globals read-only, no `io`, no `debug`, no
//!   `loadstring`, `os` only Luau's clock and date; `require` reads only `.luau`/`.lua`
//!   files of the package's own folder. No network, no files, no processes.
//! - **What a script does**: it listens for events (`nvf.on`), answers hooks (`nvf.hook`),
//!   makes commands (`nvf.command`) and timers (`nvf.after`, `nvf.every`, `nvf.at`), reads
//!   the frame's [`View`] and asks for [`Action`]s, which the server makes in its own phase
//!   ([`Host::take_actions`]) through the same paths a player's or the operator's take, and
//!   answers ([`Host::done`]). So no script bypasses the server's checks or its journal.
//! - **Limits** ([`Limits`]): all packages' events and timers share a budget each frame
//!   (2 ms by default; what is left waits for the next frame, in a bounded queue); one call
//!   is cut by Luau's interrupt after 50 ms, one hook after 5 ms, of the processor's time
//!   (a thread the system keeps waiting runs no script: its waits do not count, §26.214); a package holds at most
//!   64 MB. A call that fails or is cut is logged and changes nothing; three in a minute
//!   turn its package off until `lua reload`, and the admins are told. A hook that fails
//!   leaves the value as it was. The server never stops for a script.
//! - **Reload** ([`Host::reload`]): the package's `unload` listeners, its state dropped, a
//!   new one loaded and its `load` listeners; its store is kept. A package that does not
//!   load keeps its old state running.
//! - **Store** (`nvf.store`): a key-value store per package, JSON values; the server keeps
//!   it in its database ([`Host::take_store_writes`], [`Host::load_store`]). A character's
//!   variables, its with an NPC and a party's (`p:vars()`, `p:party_vars()`) are rows of the
//!   same store under keys of their own ([`VARS_MARK`]).
//!
//! No game types here: the server fills the view and makes the actions
//! (`nvforever::online::server::scripting`).

mod api;
mod types;

pub use types::*;

use mlua::{Function, Lua, LuaOptions, StdLib, Value, VmState};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// The first character of a store key that holds a scoped variable (`p:vars()`,
/// online-server.md §26.202): `nvf.store` neither reads, writes nor lists such a key. After
/// it `p/<character>/<name>` (a character's), `n/<character>/<with>/<name>` (a character's
/// with an NPC) or `g/<party>/<name>` (a party's).
pub const VARS_MARK: char = '\u{1}';
/// What a kept timer's key starts with (`p:timer`, `nvf.timer`; §26.204): after it
/// `<character>/<name>`, or `-/<name>` for the server's own. Its value is
/// `{"due": <real seconds>, "data": ...}`.
pub const TIMERS: &str = "\u{1}t/";
/// What the key of a tag's spawns starts with (`nvf.world.spawn`'s tag; §26.205): after it
/// the tag, its value the references made under it (a JSON list of numbers).
pub const SPAWNS: &str = "\u{1}s/";
/// The most references a tag holds.
pub const SPAWNS_MAX: usize = 256;
/// What the key of what is kept for a character until it plays starts with (`nvf.gift`;
/// §26.298): after it `<the character's number>/<when it was given>`, its value a [`Gift`].
pub const GIFTS: &str = "\u{1}o/";
/// The most of them one character has waiting in a package, and how long (seconds) one that
/// was refused waits before it is tried again.
pub const GIFTS_MAX: usize = 64;
const GIFT_AGAIN: f64 = 60.0;
/// The most zones a package has (`nvf.zones.add`).
pub const ZONES_MAX: usize = 64;
/// What a party's variables' keys start with.
pub const PARTY_VARS: &str = "\u{1}g/";

/// The scripts' limits (module notes; server.toml's `lua-*` keys).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// All packages' events and timers in one frame.
    pub budget: Duration,
    /// One call of an event's listener, a timer or a command.
    pub call: Duration,
    /// One hook.
    pub hook: Duration,
    /// Loading a package (its main chunk and its `load` listeners).
    pub load: Duration,
    /// A package's memory.
    pub memory: usize,
    /// Events waiting for the next frames, at most (more are dropped, logged).
    pub queue: usize,
    /// Failures (errors and cuts) in a minute that turn a package off.
    pub strikes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { budget: Duration::from_millis(2), call: Duration::from_millis(50), hook: Duration::from_millis(5), load: Duration::from_millis(250), memory: 64 << 20, queue: 4096, strikes: 3 }
    }
}

/// The time now, as the server gives it each frame ([`Host::tick`]).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Clock {
    /// Seconds since 1970 (the real clock), and since the server started.
    pub real: f64,
    pub uptime: f64,
    /// The frame's number.
    pub frame: u64,
}

/// A line for the server's log ([`Host::take_log`]): a warning or plain.
#[derive(Clone, Debug, PartialEq)]
pub struct LogLine {
    pub warn: bool,
    pub text: String,
}

/// A timer a script made.
pub(crate) struct Timer {
    pub id: u64,
    /// When it runs next: real seconds since the server started, or a game hour.
    pub due: f64,
    pub every: Option<f64>,
    /// `nvf.at`: the game hour it runs at, once a game day.
    pub at_hour: Option<f32>,
    pub f: Function,
}

/// A command a script made (`nvf.command`).
pub(crate) struct Command {
    pub admin: bool,
    pub help: String,
    pub f: Function,
}

/// What a package's Lua functions share with the host (the state's app data).
pub(crate) struct Ctx {
    pub package: String,
    pub perms: BTreeSet<String>,
    pub view: Rc<View>,
    pub clock: Clock,
    /// Whether actions may be asked now (not in a hook).
    pub acting: bool,
    pub actions: Vec<(u64, Action)>,
    pub ids: Rc<Cell<u64>>,
    pub listeners: BTreeMap<String, Vec<Function>>,
    pub hooks: BTreeMap<String, Function>,
    pub commands: BTreeMap<String, Command>,
    pub timers: Vec<Timer>,
    pub store: Rc<RefCell<Store>>,
    pub dirty: Rc<RefCell<BTreeSet<String>>>,
    pub rules: Vec<QuestRule>,
    /// The topics it gates (`nvf.dialogue.gate`) and hears (`nvf.dialogue.on`), by the
    /// topic's Editor ID in lower case.
    pub gates: BTreeMap<String, Function>,
    pub topics: BTreeMap<String, Vec<Function>>,
    pub log: Rc<RefCell<Vec<LogLine>>>,
    /// The package's folder and the modules `require` loaded.
    pub dir: PathBuf,
    pub modules: BTreeMap<String, Value>,
    pub config: toml::Table,
    /// Windows shown, by player and window id, and the functions their buttons call.
    pub windows: BTreeSet<(u64, String)>,
    pub window_fns: BTreeMap<(u64, String), Function>,
    /// Terminals whose use it hears (`nvf.world.terminal`), as it named them.
    pub terminals: BTreeSet<String>,
    /// The things whose use by hand it hears (`nvf.world.use`), in lower case.
    pub uses: BTreeSet<String>,
    /// The references it watches (`nvf.world.where`, `p:distance`) and the ways between two
    /// it asked for (`nvf.world.way`), by name in lower case.
    pub watched: BTreeSet<String>,
    pub ways: BTreeSet<(String, String)>,
    /// Who hears of an action asked (`nvf.exchange`'s last argument), by the action's id.
    pub answers: BTreeMap<u64, Function>,
    /// Its zones (`nvf.zones.add`).
    pub zones: BTreeMap<String, ZoneAt>,
}

/// What is kept for a character until it plays (`nvf.gift`).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Gift {
    pub give: Vec<(String, i32)>,
    pub xp: u32,
    pub perks: Vec<String>,
    /// Words on its screen once it has it.
    pub note: String,
    pub why: String,
}

impl Ctx {
    pub fn next_id(&self) -> u64 {
        let id = self.ids.get() + 1;
        self.ids.set(id);
        id
    }

    pub fn log(&self, warn: bool, text: String) {
        self.log.borrow_mut().push(LogLine { warn, text: format!("lua[{}]: {text}", self.package) });
    }
}

/// Why a call came to nothing.
#[derive(Debug)]
enum Fail {
    Cut,
    Error(String),
}

/// One package (module notes).
struct Package {
    name: String,
    lua: Lua,
    /// The interrupt's deadline, and whether it cut the last call.
    deadline: Rc<Cell<Option<Deadline>>>,
    cut: Rc<Cell<bool>>,
    off: Option<String>,
    strikes: VecDeque<Instant>,
    /// The last call past its limit on the clock, not told yet: how long it took, and the
    /// processor's time of it.
    slow: Option<(Duration, Option<Duration>)>,
    spent: Duration,
    spent_window: Duration,
    calls: u64,
    errors: u64,
    cuts: u64,
}

/// A package's store and the keys written since the database last took them.
type Shared = (Rc<RefCell<Store>>, Rc<RefCell<BTreeSet<String>>>);

/// The scripts on a server (module notes).
pub struct Host {
    dir: PathBuf,
    limits: Limits,
    packages: Vec<Package>,
    queue: VecDeque<Event>,
    view: Rc<View>,
    clock: Clock,
    /// The game hour of the last frame (for `nvf.at`).
    last_hour: Option<f32>,
    /// When (uptime) the kept timers were last looked at.
    kept_timers_at: f64,
    /// The gifts under way, by their action: session, the words for its screen; and
    /// when (uptime) each gift was last tried, by package and key.
    gifts: BTreeMap<u64, (u64, String)>,
    gifts_tried: BTreeMap<(String, String), f64>,
    ids: Rc<Cell<u64>>,
    stores: BTreeMap<String, Shared>,
    log: Rc<RefCell<Vec<LogLine>>>,
    actions: Vec<(String, u64, Action)>,
    /// The milliseconds spent last frame (all packages), and in the window of the status.
    pub last_ms: f64,
    window_start: f64,
    window_ms: Vec<f64>,
    dropped: u64,
}

/// The file names a package's main chunk may have, in this order.
const MAINS: &[&str] = &["main.luau", "main.lua", "init.luau", "init.lua"];

impl Host {
    /// A host for the packages in `dir` (none loaded yet: [`Host::load_all`]).
    pub fn new(dir: impl Into<PathBuf>, limits: Limits) -> Host {
        Host {
            dir: dir.into(),
            limits,
            packages: Vec::new(),
            queue: VecDeque::new(),
            view: Rc::new(View::default()),
            clock: Clock::default(),
            last_hour: None,
            kept_timers_at: 0.0,
            gifts: BTreeMap::new(),
            gifts_tried: BTreeMap::new(),
            ids: Rc::new(Cell::new(0)),
            stores: BTreeMap::new(),
            log: Rc::new(RefCell::new(Vec::new())),
            actions: Vec::new(),
            last_ms: 0.0,
            window_start: 0.0,
            window_ms: Vec::new(),
            dropped: 0,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn limits(&self) -> Limits {
        self.limits
    }

    /// The store as the database kept it (before [`Host::load_all`]): rows of package, key,
    /// value.
    pub fn load_store(&mut self, rows: impl IntoIterator<Item = (String, String, String)>) {
        for (p, k, v) in rows {
            let (store, dirty) = self.store_of(&p);
            // A party's variables do not outlast the run that made the party: the row goes.
            if k.starts_with(PARTY_VARS) {
                dirty.borrow_mut().insert(k);
            } else {
                store.borrow_mut().insert(k, v);
            }
        }
    }

    /// The host's own values in the store under `package` (a name no package folder has,
    /// such as one starting with `_`): key, value (JSON).
    pub fn store_values(&self, package: &str) -> Vec<(String, String)> {
        self.stores.get(package).map(|(s, _)| s.borrow().iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default()
    }

    /// Keep the host's own value (JSON) under `package` and `key`; the database gets it with
    /// the scripts' writes ([`Host::take_store_writes`]).
    pub fn store_put(&mut self, package: &str, key: &str, value: &str) {
        let (s, d) = self.store_of(package);
        s.borrow_mut().insert(key.to_string(), value.to_string());
        d.borrow_mut().insert(key.to_string());
    }

    /// The host's own value under `package` and `key` is kept no longer.
    pub fn store_drop(&mut self, package: &str, key: &str) {
        let (s, d) = self.store_of(package);
        if s.borrow_mut().remove(key).is_some() {
            d.borrow_mut().insert(key.to_string());
        }
    }

    /// Whether `rows` of `package`'s store are still as they were when they were asked to
    /// change ([`Action::Exchange`]).
    pub fn unchanged(&mut self, package: &str, rows: &[Row]) -> bool {
        let (s, _) = self.store_of(package);
        let s = s.borrow();
        rows.iter().all(|r| s.get(&r.key) == r.was.as_ref())
    }

    /// The rows of an [`Action::Exchange`] made: in the store now. The database has them with
    /// the exchange's items; they go to it once more with the other writes, for an exchange
    /// whose write failed and is tried again without them.
    pub fn write_rows(&mut self, package: &str, rows: &[Row]) {
        let (s, d) = self.store_of(package);
        for r in rows {
            match &r.now {
                Some(v) => s.borrow_mut().insert(r.key.clone(), v.clone()),
                None => s.borrow_mut().remove(&r.key),
            };
            d.borrow_mut().insert(r.key.clone());
        }
    }

    /// The server made `refs` for `package`'s spawn under `tag`: kept with the tag's others
    /// in the package's store (so a restart still knows them), [`SPAWNS_MAX`] at most.
    pub fn spawned(&mut self, package: &str, tag: &str, refs: &[u32]) {
        let key = format!("{SPAWNS}{tag}");
        let (s, d) = self.store_of(package);
        let mut all: Vec<u32> = s.borrow().get(&key).and_then(|v| serde_json::from_str(v).ok()).unwrap_or_default();
        all.extend(refs.iter().copied().filter(|r| !all.contains(r)).collect::<Vec<_>>());
        if all.len() > SPAWNS_MAX {
            self.note(true, format!("lua[{package}]: tag {tag:?} holds {SPAWNS_MAX} spawns at most: {} more are not its", all.len() - SPAWNS_MAX));
            all.truncate(SPAWNS_MAX);
        }
        s.borrow_mut().insert(key.clone(), serde_json::to_string(&all).unwrap_or_else(|_| "[]".into()));
        d.borrow_mut().insert(key);
    }

    /// Every tag's spawns: package, tag, references.
    pub fn spawns(&self) -> Vec<(String, String, Vec<u32>)> {
        let mut out = Vec::new();
        for (p, (s, _)) in &self.stores {
            for (k, v) in s.borrow().range(SPAWNS.to_string()..).take_while(|(k, _)| k.starts_with(SPAWNS)) {
                out.push((p.clone(), k[SPAWNS.len()..].to_string(), serde_json::from_str(v).unwrap_or_default()));
            }
        }
        out
    }

    /// The references of `package`'s `tag`, which it holds no longer (`nvf.world.despawn`).
    pub fn take_spawns(&mut self, package: &str, tag: &str) -> Vec<u32> {
        let key = format!("{SPAWNS}{tag}");
        let (s, d) = self.store_of(package);
        let Some(v) = s.borrow_mut().remove(&key) else { return Vec::new() };
        d.borrow_mut().insert(key);
        serde_json::from_str(&v).unwrap_or_default()
    }

    fn store_of(&mut self, package: &str) -> Shared {
        self.stores.entry(package.to_string()).or_default().clone()
    }

    /// The packages in the folder, in name order. Each package's error is logged and the
    /// others load. Packages loaded before are dropped first (their `unload` heard).
    pub fn load_all(&mut self) -> Vec<String> {
        for i in (0..self.packages.len()).rev() {
            self.unload_at(i);
        }
        let mut names: Vec<String> = match std::fs::read_dir(&self.dir) {
            Ok(rd) => rd.filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|n| !n.starts_with('.') && !n.starts_with('_')).collect(),
            Err(e) => {
                self.note(false, format!("lua: no scripts folder {} ({e}): no packages", self.dir.display()));
                return Vec::new();
            }
        };
        names.sort();
        let mut out = Vec::new();
        for name in names {
            match self.open(&name) {
                Ok(Some(p)) => {
                    self.packages.push(p);
                    out.push(name);
                }
                Ok(None) => {}
                Err(e) => {
                    self.note(true, format!("lua[{name}]: not loaded: {e}"));
                    // Kept off, so `lua list` names it and `lua reload` can try it again.
                    if let Ok(p) = self.empty(&name) {
                        let mut p = p;
                        p.off = Some(format!("not loaded: {e}"));
                        self.packages.push(p);
                    }
                }
            }
        }
        out
    }

    /// Load package `name` again, or for the first time (module notes). An error leaves the
    /// old one running.
    pub fn reload(&mut self, name: &str) -> Result<String, String> {
        let dir = self.dir.join(name);
        if !dir.is_dir() || name.contains(['/', '\\', '.']) {
            return Err(format!("no package {name} in {}", self.dir.display()));
        }
        let fresh = match self.open(name) {
            Ok(Some(p)) => p,
            Ok(None) => return Err(format!("{name} is turned off in its package.toml")),
            Err(e) => {
                self.note(true, format!("lua[{name}]: reload failed, the old one runs on: {e}"));
                return Err(e);
            }
        };
        let at = self.packages.iter().position(|p| p.name == name);
        if let Some(i) = at {
            self.unload_at(i);
            self.packages.insert(i, fresh);
        } else {
            self.packages.push(fresh);
            self.packages.sort_by(|a, b| a.name.cmp(&b.name));
        }
        self.note(false, format!("lua[{name}]: reloaded"));
        Ok(format!("{name} reloaded"))
    }

    /// Turn package `name` off until it is reloaded.
    pub fn turn_off(&mut self, name: &str) -> Result<(), String> {
        let p = self.packages.iter_mut().find(|p| p.name == name).ok_or_else(|| format!("no package {name}"))?;
        p.off = Some("turned off by the operator".into());
        Ok(())
    }

    fn unload_at(&mut self, i: usize) {
        let off = self.packages[i].off.is_some();
        if !off {
            self.call_listeners(i, "unload", &[], self.limits.call);
        }
        self.packages.remove(i);
    }

    /// A Lua state for a package not loaded (to keep it listed as off).
    fn empty(&mut self, name: &str) -> Result<Package, String> {
        let lua = Lua::new_with(StdLib::NONE, LuaOptions::default()).map_err(|e| e.to_string())?;
        Ok(Package { name: name.into(), lua, deadline: Rc::default(), cut: Rc::default(), off: None, strikes: VecDeque::new(), slow: None, spent: Duration::ZERO, spent_window: Duration::ZERO, calls: 0, errors: 0, cuts: 0 })
    }

    /// Read and run package `name`'s main chunk and its `load` listeners. `None`: turned
    /// off in its package.toml.
    fn open(&mut self, name: &str) -> Result<Option<Package>, String> {
        let dir = self.dir.join(name);
        let manifest: toml::Table = match std::fs::read_to_string(dir.join("package.toml")) {
            Ok(t) => t.parse().map_err(|e| format!("package.toml: {e}"))?,
            Err(_) => toml::Table::new(),
        };
        if manifest.get("enabled").and_then(toml::Value::as_bool) == Some(false) {
            self.note(false, format!("lua[{name}]: enabled = false in its package.toml: not loaded"));
            return Ok(None);
        }
        let mut perms = BTreeSet::new();
        for p in manifest.get("permissions").and_then(toml::Value::as_array).into_iter().flatten() {
            let p = p.as_str().ok_or("package.toml: permissions are words in quotes")?;
            if !PERMISSIONS.contains(&p) {
                return Err(format!("package.toml: no permission {p:?} (there are {})", PERMISSIONS.join(", ")));
            }
            perms.insert(p.to_string());
        }
        let config = manifest.get("config").and_then(toml::Value::as_table).cloned().unwrap_or_default();
        let main = MAINS.iter().map(|m| dir.join(m)).find(|p| p.is_file()).ok_or_else(|| format!("no {} in {}", MAINS.join(" or "), dir.display()))?;
        let source = std::fs::read_to_string(&main).map_err(|e| format!("{}: {e}", main.display()))?;
        let libs = StdLib::COROUTINE | StdLib::TABLE | StdLib::OS | StdLib::STRING | StdLib::UTF8 | StdLib::BIT | StdLib::MATH | StdLib::BUFFER;
        let lua = Lua::new_with(libs, LuaOptions::default()).map_err(|e| e.to_string())?;
        lua.set_memory_limit(self.limits.memory).map_err(|e| e.to_string())?;
        let deadline: Rc<Cell<Option<Deadline>>> = Rc::default();
        let cut: Rc<Cell<bool>> = Rc::default();
        {
            let (deadline, cut) = (deadline.clone(), cut.clone());
            lua.set_interrupt(move |_| {
                if deadline.get().is_some_and(|d| d.over()) {
                    cut.set(true);
                    return Err(mlua::Error::runtime("cut: over its time limit"));
                }
                Ok(VmState::Continue)
            });
        }
        let (store, dirty) = self.store_of(name);
        lua.set_app_data(Ctx {
            package: name.to_string(),
            perms: perms.clone(),
            view: self.view.clone(),
            clock: self.clock,
            acting: true,
            actions: Vec::new(),
            ids: self.ids.clone(),
            listeners: BTreeMap::new(),
            hooks: BTreeMap::new(),
            commands: BTreeMap::new(),
            timers: Vec::new(),
            store,
            dirty,
            rules: Vec::new(),
            gates: BTreeMap::new(),
            topics: BTreeMap::new(),
            log: self.log.clone(),
            dir: dir.clone(),
            modules: BTreeMap::new(),
            config,
            windows: BTreeSet::new(),
            window_fns: BTreeMap::new(),
            terminals: BTreeSet::new(),
            uses: BTreeSet::new(),
            watched: BTreeSet::new(),
            ways: BTreeSet::new(),
            answers: BTreeMap::new(),
            zones: BTreeMap::new(),
        });
        api::install(&lua).map_err(|e| e.to_string())?;
        lua.sandbox(true).map_err(|e| e.to_string())?;
        let mut p = Package { name: name.to_string(), lua, deadline, cut, off: None, strikes: VecDeque::new(), slow: None, spent: Duration::ZERO, spent_window: Duration::ZERO, calls: 0, errors: 0, cuts: 0 };
        let chunk = p.lua.load(source).set_name(format!("@{name}/{}", main.file_name().and_then(|f| f.to_str()).unwrap_or("main.luau")));
        let f = chunk.into_function().map_err(|e| first_lines(&e.to_string()))?;
        match timed(&mut p, self.limits.load, |_| f.call::<()>(())) {
            Ok(()) => {}
            Err(Fail::Cut) => return Err(format!("its main chunk ran over {} ms", self.limits.load.as_millis())),
            Err(Fail::Error(e)) => return Err(e),
        }
        let perms: Vec<String> = perms.into_iter().collect();
        self.note(false, format!("lua[{name}]: loaded ({}), permissions: {}", main.file_name().and_then(|f| f.to_str()).unwrap_or(""), if perms.is_empty() { "none".into() } else { perms.join(", ") }));
        self.packages.push(p);
        let i = self.packages.len() - 1;
        self.call_listeners(i, "load", &[], self.limits.load);
        self.collect(i);
        let p = self.packages.pop().expect("pushed above");
        if let Some(off) = &p.off {
            return Err(off.clone());
        }
        Ok(Some(p))
    }

    fn note(&self, warn: bool, text: String) {
        self.log.borrow_mut().push(LogLine { warn, text });
    }

    /// The world as it is this frame (the server calls it before [`Host::tick`], and before
    /// a hook).
    pub fn set_view(&mut self, view: View) {
        self.view = Rc::new(view);
        for p in &self.packages {
            if let Some(mut c) = p.lua.app_data_mut::<Ctx>() {
                c.view = self.view.clone();
            }
        }
    }

    pub fn view(&self) -> &View {
        &self.view
    }

    /// An event for the next [`Host::tick`] (dropped when the queue is full).
    pub fn emit(&mut self, e: Event) {
        if self.queue.len() >= self.limits.queue {
            self.dropped += 1;
            if self.dropped.is_power_of_two() {
                self.note(true, format!("lua: the events' queue is full ({}): {} dropped so far", self.limits.queue, self.dropped));
            }
            return;
        }
        self.queue.push_back(e);
    }

    /// Whether a frame has anything for the scripts: events waiting or timers due. The
    /// server fills the view only then.
    pub fn wants(&self, clock: &Clock, game_hour: f32) -> bool {
        if !self.queue.is_empty() {
            return true;
        }
        self.packages.iter().filter(|p| p.off.is_none()).any(|p| {
            p.lua.app_data_ref::<Ctx>().is_some_and(|c| c.timers.iter().any(|t| match t.at_hour {
                Some(h) => self.last_hour.is_some_and(|last| crossed(last, game_hour, h)),
                None => t.due <= clock.uptime,
            }))
        })
    }

    /// One frame (module notes): the events waiting, then the timers due, within the
    /// budget; the actions asked are then in [`Host::take_actions`].
    pub fn tick(&mut self, clock: Clock, game_hour: f32) {
        let start = Instant::now();
        self.clock = clock;
        for p in &self.packages {
            if let Some(mut c) = p.lua.app_data_mut::<Ctx>() {
                c.clock = clock;
            }
        }
        let budget = self.limits.budget;
        while start.elapsed() < budget {
            let Some(e) = self.queue.pop_front() else { break };
            self.dispatch(&e);
        }
        // The kept timers that came due, looked at once a second.
        if clock.uptime - self.kept_timers_at >= 1.0 || clock.uptime < self.kept_timers_at {
            self.kept_timers_at = clock.uptime;
            self.kept_timers_due();
            self.gifts_due();
        }
        // Timers: each package's due ones, in the order they are due.
        let last_hour = self.last_hour.replace(game_hour);
        for i in 0..self.packages.len() {
            if start.elapsed() >= budget {
                break;
            }
            if self.packages[i].off.is_some() {
                continue;
            }
            let due: Vec<(u64, Function)> = {
                let Some(mut c) = self.packages[i].lua.app_data_mut::<Ctx>() else { continue };
                let mut due = Vec::new();
                c.timers.retain_mut(|t| {
                    let now_due = match t.at_hour {
                        Some(h) => last_hour.is_some_and(|last| crossed(last, game_hour, h)),
                        None => t.due <= clock.uptime,
                    };
                    if !now_due {
                        return true;
                    }
                    due.push((t.id, t.f.clone()));
                    if t.at_hour.is_some() {
                        return true;
                    }
                    match t.every {
                        Some(every) => {
                            t.due = clock.uptime + every;
                            true
                        }
                        None => false,
                    }
                });
                due
            };
            for (id, f) in due {
                if self.packages[i].off.is_some() {
                    break;
                }
                let r = timed(&mut self.packages[i], self.limits.call, |_| f.call::<()>(()));
                self.after_call(i, r, &format!("timer {id}"));
            }
            self.collect(i);
        }
        let spent = start.elapsed().as_secs_f64() * 1000.0;
        self.last_ms = spent;
        self.window_ms.push(spent);
    }

    /// Send event `e` to its listeners (or, for a command or a window's button, to its
    /// package's one function).
    fn dispatch(&mut self, e: &Event) {
        for i in 0..self.packages.len() {
            if self.packages[i].off.is_some() {
                continue;
            }
            if let Some(only) = e.package() {
                if self.packages[i].name != only {
                    continue;
                }
            }
            if let Event::Command { who, name, args, line, .. } = e {
                let f = self.packages[i].lua.app_data_ref::<Ctx>().and_then(|c| c.commands.get(name).map(|c| c.f.clone()));
                let Some(f) = f else { continue };
                let lua = self.packages[i].lua.clone();
                let r = timed(&mut self.packages[i], self.limits.call, |_| {
                    let p = match who {
                        Some(w) => Value::UserData(api::player(&lua, w)?),
                        None => Value::Nil,
                    };
                    let a = lua.create_sequence_from(args.iter().cloned())?;
                    f.call::<()>((p, a, line.clone()))
                });
                self.after_call(i, r, &format!("command /{name}"));
                self.collect(i);
                continue;
            }
            // Who asked for the action with a function of its own hears it first.
            if let Event::ActionDone { id, ok, why, .. } = e {
                let f = self.packages[i].lua.app_data_mut::<Ctx>().and_then(|mut c| c.answers.remove(id));
                if let Some(f) = f {
                    let r = timed(&mut self.packages[i], self.limits.call, |_| f.call::<()>((*ok, why.clone())));
                    self.after_call(i, r, "an action's answer");
                    if self.packages[i].off.is_some() {
                        self.collect(i);
                        continue;
                    }
                }
            }
            if let Event::Dialogue { who, topic, speaker } = e {
                let fs: Vec<Function> = self.packages[i].lua.app_data_ref::<Ctx>().and_then(|c| c.topics.get(&topic.to_ascii_lowercase()).cloned()).unwrap_or_default();
                let lua = self.packages[i].lua.clone();
                for f in fs {
                    let r = timed(&mut self.packages[i], self.limits.call, |_| f.call::<()>((api::player(&lua, who)?, api::actor(&lua, speaker)?)));
                    self.after_call(i, r, &format!("topic {topic}"));
                }
                self.collect(i);
                continue;
            }
            if let Event::Ui { who, window, button, selected, input, .. } = e {
                // A press shuts the window (the script shows it again to keep it).
                let f = self.packages[i].lua.app_data_mut::<Ctx>().and_then(|mut c| {
                    c.windows.remove(&(who.session, window.clone()));
                    c.window_fns.remove(&(who.session, window.clone()))
                });
                let lua = self.packages[i].lua.clone();
                let own = f.is_some();
                let listeners: Vec<Function> = match f {
                    Some(f) => vec![f],
                    None => lua.app_data_ref::<Ctx>().map(|c| c.listeners.get("ui").cloned().unwrap_or_default()).unwrap_or_default(),
                };
                for f in listeners {
                    let r = timed(&mut self.packages[i], self.limits.call, |_| {
                        let p = api::player(&lua, who)?;
                        // The game counts the list's lines from 0; a script, as Lua does, from 1.
                        let sel = selected.map_or(Value::Nil, |n| Value::Integer(i64::from(n) + 1));
                        let inp = match input {
                            Some(t) => Value::String(lua.create_string(t)?),
                            None => Value::Nil,
                        };
                        if own {
                            f.call::<()>((p, button.clone(), sel, inp))
                        } else {
                            f.call::<()>((p, window.clone(), button.clone(), sel, inp))
                        }
                    });
                    self.after_call(i, r, &format!("window {window}"));
                }
                self.collect(i);
                continue;
            }
            let lua = self.packages[i].lua.clone();
            let args = match api::event_args(&lua, e) {
                Ok(a) => a,
                Err(err) => {
                    self.note(true, format!("lua[{}]: event {}: {err}", self.packages[i].name, e.name()));
                    continue;
                }
            };
            self.call_listeners(i, e.name(), &args, self.limits.call);
            self.collect(i);
        }
    }

    /// Call package `i`'s listeners of `event` with `args`.
    fn call_listeners(&mut self, i: usize, event: &str, args: &[Value], limit: Duration) {
        let fs: Vec<Function> = self.packages[i].lua.app_data_ref::<Ctx>().map(|c| c.listeners.get(event).cloned().unwrap_or_default()).unwrap_or_default();
        for f in fs {
            if self.packages[i].off.is_some() {
                return;
            }
            let args = mlua::MultiValue::from_iter(args.iter().cloned());
            let r = timed(&mut self.packages[i], limit, |_| f.call::<()>(args));
            self.after_call(i, r, event);
        }
    }

    /// Log a call's failure and count its strike (module notes).
    fn after_call(&mut self, i: usize, r: Result<(), Fail>, what: &str) {
        let limits = self.limits;
        if let Some((took, ran)) = self.packages[i].slow.take() {
            let ms = |d: Duration| format!("{:.1} ms", d.as_secs_f64() * 1000.0);
            let name = self.packages[i].name.clone();
            self.note(r.is_err(), format!("lua[{name}]: {what}: took {}, of the processor's time {}", ms(took), ran.map_or("unknown".into(), ms)));
        }
        let p = &mut self.packages[i];
        let why = match r {
            Ok(()) => return,
            Err(Fail::Cut) => {
                p.cuts += 1;
                format!("{what}: cut after {} ms", limits.call.as_secs_f64() * 1000.0)
            }
            Err(Fail::Error(e)) => {
                p.errors += 1;
                format!("{what}: {e}")
            }
        };
        let name = p.name.clone();
        let now = Instant::now();
        p.strikes.push_back(now);
        while p.strikes.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60)) {
            p.strikes.pop_front();
        }
        let off = p.strikes.len() >= limits.strikes;
        if off {
            p.off = Some(format!("{} failures in a minute (the last: {why})", limits.strikes));
        }
        self.note(true, format!("lua[{name}]: {why}"));
        if off {
            let text = format!("Script package {name} is off: {} failures in a minute (lua reload {name} turns it on)", limits.strikes);
            self.note(true, format!("lua[{name}]: turned off until `lua reload {name}`"));
            self.actions.push((name, 0, Action::AdminNotice { text }));
        }
    }

    /// Move package `i`'s actions asked into the host's list.
    fn collect(&mut self, i: usize) {
        let p = &self.packages[i];
        let Some(mut c) = p.lua.app_data_mut::<Ctx>() else { return };
        let name = p.name.clone();
        for (id, a) in c.actions.drain(..) {
            self.actions.push((name.clone(), id, a));
        }
    }

    /// Ask the hooks (module notes): every package that hooks `h` in turn, within
    /// [`Limits::hook`] each. `None`: nobody hooks it (the server's own way stands).
    pub fn hook(&mut self, h: &Hook) -> Option<Answer> {
        let mut answer: Option<Answer> = None;
        for i in 0..self.packages.len() {
            if self.packages[i].off.is_some() {
                continue;
            }
            let f = self.packages[i].lua.app_data_ref::<Ctx>().and_then(|c| c.hooks.get(h.name()).cloned());
            let Some(f) = f else { continue };
            let lua = self.packages[i].lua.clone();
            if let Some(mut c) = lua.app_data_mut::<Ctx>() {
                c.acting = false;
            }
            let before = answer.clone();
            let mut got: Option<Answer> = None;
            let r = timed(&mut self.packages[i], self.limits.hook, |_| {
                got = Some(api::ask_hook(&lua, &f, h, before.as_ref())?);
                Ok(())
            });
            if let Some(mut c) = lua.app_data_mut::<Ctx>() {
                c.acting = true;
            }
            match r {
                Ok(()) => answer = got.or(answer),
                Err(Fail::Cut) => {
                    self.packages[i].cuts += 1;
                    let name = self.packages[i].name.clone();
                    self.note(true, format!("lua[{name}]: hook {}: cut after {} ms; the value stays", h.name(), self.limits.hook.as_secs_f64() * 1000.0));
                    self.strike(i);
                    answer = answer.or_else(|| Some(default_answer(h)));
                }
                Err(Fail::Error(e)) => {
                    self.packages[i].errors += 1;
                    let name = self.packages[i].name.clone();
                    self.note(true, format!("lua[{name}]: hook {}: {e}; the value stays", h.name()));
                    self.strike(i);
                    answer = answer.or_else(|| Some(default_answer(h)));
                }
            }
            // A refusal ends the round: no later package can allow it again.
            if matches!(answer, Some(Answer::Allow(Err(_))) | Some(Answer::Text(None))) {
                break;
            }
        }
        answer
    }

    fn strike(&mut self, i: usize) {
        let limits = self.limits;
        let p = &mut self.packages[i];
        let now = Instant::now();
        p.strikes.push_back(now);
        while p.strikes.front().is_some_and(|t| now.duration_since(*t) > Duration::from_secs(60)) {
            p.strikes.pop_front();
        }
        if p.strikes.len() >= limits.strikes && p.off.is_none() {
            let name = p.name.clone();
            p.off = Some(format!("{} failures in a minute", limits.strikes));
            self.note(true, format!("lua[{name}]: turned off until `lua reload {name}`"));
            self.actions.push((name.clone(), 0, Action::AdminNotice { text: format!("Script package {name} is off: {} failures in a minute (lua reload {name} turns it on)", limits.strikes) }));
        }
    }

    /// The kept timers that are due (module notes of [`TIMERS`]): the server's own, and
    /// those of the characters playing now (in the view and ready); a player's timer that
    /// came due while it was away runs when it is back. Each goes out of the store and to
    /// its package as a `timer` event.
    fn kept_timers_due(&mut self) {
        let playing: BTreeMap<String, Who> = self.view.players.iter().filter(|p| p.ready && !p.character.is_empty()).map(|p| (p.character.to_ascii_lowercase(), Who { session: p.session, id: p.id, character: p.character.clone(), name: p.name.clone() })).collect();
        let mut due: Vec<Event> = Vec::new();
        for p in self.packages.iter().filter(|p| p.off.is_none()) {
            let Some((store, dirty)) = self.stores.get(&p.name) else { continue };
            let mut gone = Vec::new();
            for (k, v) in store.borrow().range(TIMERS.to_string()..).take_while(|(k, _)| k.starts_with(TIMERS)) {
                let Some((owner, name)) = k[TIMERS.len()..].split_once('/') else { continue };
                let who = match owner {
                    "-" => None,
                    c => match playing.get(c) {
                        Some(w) => Some(w.clone()),
                        None => continue,
                    },
                };
                let Ok(t) = serde_json::from_str::<serde_json::Value>(v) else {
                    gone.push(k.clone());
                    continue;
                };
                if t.get("due").and_then(|d| d.as_f64()).is_some_and(|d| d > self.clock.real) {
                    continue;
                }
                gone.push(k.clone());
                due.push(Event::Timer { package: p.name.clone(), who, name: name.to_string(), data: t.get("data").map_or_else(|| "null".to_string(), |d| d.to_string()) });
            }
            for k in gone {
                store.borrow_mut().remove(&k);
                dirty.borrow_mut().insert(k);
            }
        }
        for e in due {
            self.emit(e);
        }
    }

    /// What waits for the characters playing now (module notes of [`GIFTS`]), asked as an
    /// exchange that takes it out of the store: it comes once, or stays kept.
    fn gifts_due(&mut self) {
        let playing: BTreeMap<u32, u64> = self.view.players.iter().filter(|p| p.ready && !p.dead && p.id != 0).map(|p| (p.id, p.session)).collect();
        if playing.is_empty() {
            return;
        }
        let now = self.clock.uptime;
        self.gifts_tried.retain(|_, at| now - *at < GIFT_AGAIN && *at <= now);
        for p in self.packages.iter().filter(|p| p.off.is_none()) {
            let Some((store, _)) = self.stores.get(&p.name) else { continue };
            for (k, v) in store.borrow().range(GIFTS.to_string()..).take_while(|(k, _)| k.starts_with(GIFTS)) {
                let Some(session) = k[GIFTS.len()..].split_once('/').and_then(|(id, _)| playing.get(&id.parse().ok()?)) else { continue };
                let tried = (p.name.clone(), k.clone());
                let Ok(g) = serde_json::from_str::<Gift>(v) else { continue };
                if self.gifts_tried.contains_key(&tried) {
                    continue;
                }
                self.gifts_tried.insert(tried, now);
                let id = self.ids.get() + 1;
                self.ids.set(id);
                self.gifts.insert(id, (*session, g.note));
                let share = Share { session: *session, take: Vec::new(), give: g.give, xp: g.xp, perks: g.perks };
                self.actions.push((p.name.clone(), id, Action::Exchange { shares: vec![share], money: Vec::new(), rows: vec![Row { key: k.clone(), was: Some(v.clone()), now: None }], why: g.why }));
            }
        }
    }

    /// The zones the packages made (`nvf.zones.add`): package, id, where.
    pub fn zones(&self) -> Vec<(String, String, ZoneAt)> {
        let mut out = Vec::new();
        for p in self.packages.iter().filter(|p| p.off.is_none()) {
            if let Some(c) = p.lua.app_data_ref::<Ctx>() {
                out.extend(c.zones.iter().map(|(id, z)| (p.name.clone(), id.clone(), z.clone())));
            }
        }
        out
    }

    /// Whether any package that runs has permission `perm`.
    pub fn permitted(&self, perm: &str) -> bool {
        self.packages.iter().filter(|p| p.off.is_none()).any(|p| p.lua.app_data_ref::<Ctx>().is_some_and(|c| c.perms.contains(perm)))
    }

    /// The topics the packages gate and those they hear (Editor IDs in lower case), in
    /// order, each once.
    pub fn dialogue_topics(&self) -> (Vec<String>, Vec<String>) {
        let (mut gated, mut heard) = (BTreeSet::new(), BTreeSet::new());
        for p in self.packages.iter().filter(|p| p.off.is_none()) {
            if let Some(c) = p.lua.app_data_ref::<Ctx>() {
                gated.extend(c.gates.keys().cloned());
                heard.extend(c.topics.keys().cloned());
            }
        }
        (gated.into_iter().collect(), heard.into_iter().collect())
    }

    /// Ask the gates of `topic` (`nvf.dialogue.gate`) whether `who`, talking with
    /// `speaker`, is offered it: every package that gates it must say so, within
    /// [`Limits::hook`] each. A gate that fails or is cut says no. True when nobody gates it.
    pub fn gate(&mut self, topic: &str, who: &Who, speaker: &Victim) -> bool {
        let key = topic.to_ascii_lowercase();
        for i in 0..self.packages.len() {
            if self.packages[i].off.is_some() {
                continue;
            }
            let f = self.packages[i].lua.app_data_ref::<Ctx>().and_then(|c| c.gates.get(&key).cloned());
            let Some(f) = f else { continue };
            let lua = self.packages[i].lua.clone();
            if let Some(mut c) = lua.app_data_mut::<Ctx>() {
                c.acting = false;
            }
            let mut open = false;
            let r = timed(&mut self.packages[i], self.limits.hook, |_| {
                let v: Value = f.call((api::player(&lua, who)?, api::actor(&lua, speaker)?))?;
                open = !matches!(v, Value::Nil | Value::Boolean(false));
                Ok(())
            });
            if let Some(mut c) = lua.app_data_mut::<Ctx>() {
                c.acting = true;
            }
            let why = match r {
                Ok(()) => None,
                Err(Fail::Cut) => {
                    self.packages[i].cuts += 1;
                    Some(format!("cut after {} ms", self.limits.hook.as_secs_f64() * 1000.0))
                }
                Err(Fail::Error(e)) => {
                    self.packages[i].errors += 1;
                    Some(e)
                }
            };
            if let Some(why) = why {
                let name = self.packages[i].name.clone();
                self.note(true, format!("lua[{name}]: gate of topic {topic}: {why}; the topic is not offered"));
                self.strike(i);
                return false;
            }
            if !open {
                return false;
            }
        }
        true
    }

    /// Whether any package hooks `name` (the server asks only then).
    pub fn hooks(&self, name: &str) -> bool {
        self.packages.iter().filter(|p| p.off.is_none()).any(|p| p.lua.app_data_ref::<Ctx>().is_some_and(|c| c.hooks.contains_key(name)))
    }

    /// The actions asked since the last call: package, id, action. Those of a package
    /// without the permission they need are answered as refused here.
    pub fn take_actions(&mut self) -> Vec<(String, u64, Action)> {
        for i in 0..self.packages.len() {
            self.collect(i);
        }
        let all = std::mem::take(&mut self.actions);
        let mut out = Vec::with_capacity(all.len());
        for (p, id, a) in all {
            if let Some(need) = a.permission() {
                let has = self.packages.iter().find(|q| q.name == p).and_then(|q| q.lua.app_data_ref::<Ctx>().map(|c| c.perms.contains(need))).unwrap_or(false);
                if !has {
                    self.done(&p, id, false, &format!("needs the permission {need} in its package.toml"));
                    continue;
                }
            }
            out.push((p, id, a));
        }
        out
    }

    /// The server made action `id` of `package` (or not, `why`): the package hears
    /// `action_done` (an action of id 0 is the host's own: nobody hears it).
    pub fn done(&mut self, package: &str, id: u64, ok: bool, why: &str) {
        if id == 0 {
            return;
        }
        if !ok {
            self.note(true, format!("lua[{package}]: action {id} refused: {why}"));
        }
        if let Some((session, note)) = self.gifts.remove(&id) {
            if ok && !note.is_empty() {
                self.actions.push((package.into(), 0, Action::Notify { session, text: note }));
            }
            return;
        }
        self.emit(Event::ActionDone { package: package.into(), id, ok, why: why.into() });
    }

    /// The commands the packages made: name, admin only, help, package. A name two packages
    /// make is the first's.
    pub fn commands(&self) -> Vec<(String, bool, String, String)> {
        let mut out: Vec<(String, bool, String, String)> = Vec::new();
        for p in self.packages.iter().filter(|p| p.off.is_none()) {
            if let Some(c) = p.lua.app_data_ref::<Ctx>() {
                for (n, cmd) in &c.commands {
                    if !out.iter().any(|o| &o.0 == n) {
                        out.push((n.clone(), cmd.admin, cmd.help.clone(), p.name.clone()));
                    }
                }
            }
        }
        out
    }

    /// The terminals the packages named (`nvf.world.terminal`): reference as named,
    /// package. A reference two packages name is the first's.
    pub fn terminals(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        for p in self.packages.iter().filter(|p| p.off.is_none()) {
            if let Some(c) = p.lua.app_data_ref::<Ctx>() {
                for r in &c.terminals {
                    if !out.iter().any(|o| o.0.eq_ignore_ascii_case(r)) {
                        out.push((r.clone(), p.name.clone()));
                    }
                }
            }
        }
        out
    }

    /// The things whose use by hand the packages hear (`nvf.world.use`): the name in lower
    /// case, the package. Each package hears for itself.
    pub fn uses(&self) -> Vec<(String, String)> {
        let on = self.packages.iter().filter(|p| p.off.is_none());
        on.filter_map(|p| Some((p, p.lua.app_data_ref::<Ctx>()?))).flat_map(|(p, c)| c.uses.iter().map(|r| (r.clone(), p.name.clone())).collect::<Vec<_>>()).collect()
    }

    /// The references the packages watch, and the ways between two they asked for
    /// ([`View::refs`], [`View::ways`]), by name in lower case.
    pub fn watched(&self) -> (BTreeSet<String>, BTreeSet<(String, String)>) {
        let (mut refs, mut ways) = (BTreeSet::new(), BTreeSet::new());
        for p in self.packages.iter().filter(|p| p.off.is_none()) {
            if let Some(c) = p.lua.app_data_ref::<Ctx>() {
                refs.extend(c.watched.iter().cloned());
                ways.extend(c.ways.iter().cloned());
            }
        }
        (refs, ways)
    }

    /// The quest rules the packages made.
    pub fn quest_rules(&self) -> Vec<QuestRule> {
        self.packages.iter().filter(|p| p.off.is_none()).filter_map(|p| p.lua.app_data_ref::<Ctx>().map(|c| c.rules.clone())).flatten().collect()
    }

    /// The store's writes since the last call: package, key, value (none: deleted).
    pub fn take_store_writes(&mut self) -> Vec<StoreRow> {
        let mut out = Vec::new();
        for (p, (store, dirty)) in &self.stores {
            let keys: Vec<String> = std::mem::take(&mut *dirty.borrow_mut()).into_iter().collect();
            let s = store.borrow();
            for k in keys {
                out.push((p.clone(), k.clone(), s.get(&k).cloned()));
            }
        }
        out
    }

    /// The log's lines since the last call.
    pub fn take_log(&mut self) -> Vec<LogLine> {
        std::mem::take(&mut *self.log.borrow_mut())
    }

    /// Every package's state (`lua list`); the milliseconds of the last second start again.
    pub fn status(&mut self) -> Vec<PackageStatus> {
        let out = self
            .packages
            .iter()
            .map(|p| {
                let c = p.lua.app_data_ref::<Ctx>();
                PackageStatus {
                    name: p.name.clone(),
                    on: p.off.is_none(),
                    off: p.off.clone(),
                    ms_last: p.spent_window.as_secs_f64() * 1000.0,
                    ms_total: p.spent.as_secs_f64() * 1000.0,
                    calls: p.calls,
                    errors: p.errors,
                    cuts: p.cuts,
                    memory_kb: p.lua.used_memory() / 1024,
                    permissions: c.as_ref().map(|c| c.perms.iter().cloned().collect()).unwrap_or_default(),
                    commands: c.as_ref().map(|c| c.commands.keys().cloned().collect()).unwrap_or_default(),
                }
            })
            .collect();
        out
    }

    /// The milliseconds all packages spent in the frames since the last call, at most and
    /// on average (the status line), the window started again.
    pub fn window(&mut self, uptime: f64) -> (f64, f64) {
        let max = self.window_ms.iter().copied().fold(0.0, f64::max);
        let n = self.window_ms.len().max(1) as f64;
        let avg = self.window_ms.iter().sum::<f64>() / n;
        self.window_ms.clear();
        self.window_start = uptime;
        for p in &mut self.packages {
            p.spent_window = Duration::ZERO;
        }
        (max, avg)
    }

    /// Run `code` in package `name`'s state now (the console's `lua run`), with the call's
    /// limit: what it returns, as text.
    pub fn run(&mut self, name: &str, code: &str) -> Result<String, String> {
        let i = self.packages.iter().position(|p| p.name == name).ok_or_else(|| format!("no package {name}"))?;
        let lua = self.packages[i].lua.clone();
        let f = lua.load(code).set_name("=console").into_function().map_err(|e| first_lines(&e.to_string()))?;
        let mut out = String::new();
        let r = timed(&mut self.packages[i], self.limits.call, |_| {
            let vals = f.call::<mlua::MultiValue>(())?;
            out = vals.iter().map(api::show).collect::<Vec<_>>().join("  ");
            Ok(())
        });
        self.collect(i);
        match r {
            Ok(()) => Ok(if out.is_empty() { "ran".into() } else { out }),
            Err(Fail::Cut) => Err(format!("cut after {} ms", self.limits.call.as_millis())),
            Err(Fail::Error(e)) => Err(e),
        }
    }

    pub fn packages(&self) -> impl Iterator<Item = &str> {
        self.packages.iter().map(|p| p.name.as_str())
    }

    /// The window ids a package has open on a player's screen, and whether `id` is one.
    pub fn has_window(&self, package: &str, session: u64, id: &str) -> bool {
        self.packages.iter().find(|p| p.name == package).and_then(|p| p.lua.app_data_ref::<Ctx>().map(|c| c.windows.contains(&(session, id.to_string())))).unwrap_or(false)
    }

    /// A player shut a window (or it was answered): no longer open.
    pub fn window_closed(&mut self, package: &str, session: u64, id: &str) {
        if let Some(p) = self.packages.iter().find(|p| p.name == package) {
            if let Some(mut c) = p.lua.app_data_mut::<Ctx>() {
                c.windows.remove(&(session, id.to_string()));
            }
        }
    }

    /// A player's session ended: its windows are gone.
    pub fn forget(&mut self, session: u64) {
        for p in &self.packages {
            if let Some(mut c) = p.lua.app_data_mut::<Ctx>() {
                c.windows.retain(|(s, _)| *s != session);
            }
        }
    }
}

/// Whether the game hour went past `h` between two frames (once a day; a clock moved on by
/// hours past it counts once).
fn crossed(last: f32, now: f32, h: f32) -> bool {
    if now >= last {
        last < h && h <= now
    } else {
        // Past midnight.
        h > last || h <= now
    }
}

/// The value a hook keeps when its script fails.
fn default_answer(h: &Hook) -> Answer {
    match h {
        Hook::ChatFilter { text, .. } => Answer::Text(Some(text.clone())),
        Hook::CanLogin { .. } | Hook::CanDamage { .. } | Hook::CanTake { .. } | Hook::CanCapture { .. } | Hook::CanTravel { .. } => Answer::Allow(Ok(())),
        Hook::Damage { amount, .. } => Answer::Number(*amount),
        Hook::XpReward { amount, .. } => Answer::Number(*amount),
        Hook::BarterPrice { price, .. } | Hook::TravelPrice { price, .. } => Answer::Number(*price),
    }
}

/// The first lines of an error (its message and where, not Lua's whole traceback).
fn first_lines(e: &str) -> String {
    let lines: Vec<&str> = e.lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with("stack traceback")).take(2).collect();
    lines.join(" | ")
}

/// When a call is cut: past `at` on the clock and past `cpu` of the thread's own processor
/// time (where the system tells it), so a call that waits for the machine is not cut for it.
#[derive(Clone, Copy)]
struct Deadline {
    at: Instant,
    cpu: Option<Duration>,
}

impl Deadline {
    fn over(&self) -> bool {
        Instant::now() >= self.at && self.cpu.zip(thread_cpu()).is_none_or(|(d, now)| now >= d)
    }
}

/// The processor time this thread has used, user and kernel (in steps of the system's
/// clock tick, about 16 ms).
#[cfg(windows)]
fn thread_cpu() -> Option<Duration> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let mut t = [FILETIME::default(); 4];
    let [made, ended, kernel, user] = &mut t;
    // SAFETY: the pseudo handle of the current thread needs no closing; the four out
    // pointers are to live FILETIMEs.
    let ok = unsafe { GetThreadTimes(GetCurrentThread(), made, ended, kernel, user) };
    let ticks = |f: &FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    (ok != 0).then(|| Duration::from_nanos((ticks(&t[2]) + ticks(&t[3])) * 100))
}

#[cfg(not(windows))]
fn thread_cpu() -> Option<Duration> {
    None
}

/// Run `f` with package `p`'s interrupt set to cut it after `limit`; its time counted.
fn timed(p: &mut Package, limit: Duration, f: impl FnOnce(&Lua) -> mlua::Result<()>) -> Result<(), Fail> {
    let start = Instant::now();
    let cpu = thread_cpu();
    p.deadline.set(Some(Deadline { at: start + limit, cpu: cpu.map(|c| c + limit) }));
    p.cut.set(false);
    let lua = p.lua.clone();
    let r = f(&lua);
    p.deadline.set(None);
    let spent = start.elapsed();
    if spent >= limit {
        let ran = cpu.zip(thread_cpu()).map(|(a, b)| b.saturating_sub(a));
        p.slow = Some((spent, ran));
    }
    p.spent += spent;
    p.spent_window += spent;
    p.calls += 1;
    match r {
        Ok(()) => Ok(()),
        Err(_) if p.cut.get() => Err(Fail::Cut),
        Err(e) => Err(Fail::Error(first_lines(&e.to_string()))),
    }
}

#[cfg(test)]
mod tests;
