//! The `nvf` table a package's scripts call (docs/design/online-server.md §26.63; the types
//! for editors: tools/online/server/scripts/nvf.d.luau). Every name is NVForever's own.

use crate::*;
use mlua::{AnyUserData, LuaSerdeExt, MultiValue, Table, UserData, UserDataFields, UserDataMethods};

/// The longest value `nvf.store.set` keeps (JSON bytes), and key.
const STORE_VALUE_MAX: usize = 64 * 1024;
const STORE_KEY_MAX: usize = 200;
/// A scoped variable's name, at most (bytes), and the variables one scope holds.
const VAR_NAME_MAX: usize = 64;
const VARS_MAX: usize = 64;
/// The shortest `nvf.every` (seconds).
const EVERY_MIN: f64 = 0.05;
/// The longest text a script sends a player or the chat (bytes).
const TEXT_MAX: usize = 1000;

fn ctx(lua: &Lua) -> mlua::Result<mlua::AppDataRefMut<'_, Ctx>> {
    lua.app_data_mut::<Ctx>().ok_or_else(|| mlua::Error::runtime("no package"))
}

fn view(lua: &Lua) -> Rc<View> {
    lua.app_data_ref::<Ctx>().map(|c| c.view.clone()).unwrap_or_default()
}

/// Ask for an action (its id), or an error: in a hook, or without its permission.
fn act(lua: &Lua, a: Action) -> mlua::Result<u64> {
    let mut c = ctx(lua)?;
    if !c.acting {
        return Err(mlua::Error::runtime("a hook only answers: ask for actions in an event, a timer or a command"));
    }
    if let Some(need) = a.permission() {
        if !c.perms.contains(need) {
            return Err(mlua::Error::runtime(format!("needs the permission {need:?} in its package.toml")));
        }
    }
    let id = c.next_id();
    c.actions.push((id, a));
    Ok(id)
}

fn need(lua: &Lua, perm: &str) -> mlua::Result<()> {
    if ctx(lua)?.perms.contains(perm) {
        Ok(())
    } else {
        Err(mlua::Error::runtime(format!("needs the permission {perm:?} in its package.toml")))
    }
}

fn text(s: String) -> String {
    if s.len() <= TEXT_MAX {
        return s;
    }
    let mut end = TEXT_MAX;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// The store's value under `key` as a Lua value (nil: none).
fn store_get(lua: &Lua, key: &str) -> mlua::Result<Value> {
    let json = ctx(lua)?.store.borrow().get(key).cloned();
    let Some(json) = json else { return Ok(Value::Nil) };
    let v: serde_json::Value = serde_json::from_str(&json).map_err(mlua::Error::external)?;
    lua.to_value_with(&v, mlua::serde::SerializeOptions::new().serialize_none_to_null(false).serialize_unit_to_null(false))
}

/// `v` as the store keeps it (JSON); `what` names the caller in an error.
fn stored(lua: &Lua, what: &str, v: Value) -> mlua::Result<String> {
    let json: serde_json::Value = lua.from_value(v)?;
    let text = serde_json::to_string(&json).map_err(mlua::Error::external)?;
    if text.len() > STORE_VALUE_MAX {
        return Err(mlua::Error::runtime(format!("{what}: a value of at most {STORE_VALUE_MAX} bytes as JSON")));
    }
    Ok(text)
}

/// Keep `v` under `key` in the store (nil deletes); `what` names the caller in an error.
fn store_set(lua: &Lua, what: &str, key: String, v: Value) -> mlua::Result<()> {
    let c = ctx(lua)?;
    if v.is_nil() {
        c.store.borrow_mut().remove(&key);
    } else {
        let text = stored(lua, what, v)?;
        c.store.borrow_mut().insert(key.clone(), text);
    }
    c.dirty.borrow_mut().insert(key);
    Ok(())
}

/// A scope's variables as a script holds them (`p:vars()`, `p:vars(npc)`,
/// `p:party_vars()`; online-server.md §26.202): `v.name` reads, `v.name = value` writes
/// (nil deletes). They are rows of the package's own store under a key no script can name
/// ([`crate::VARS_MARK`]), so the database keeps them as it keeps the store.
pub(crate) struct Vars {
    prefix: String,
}

impl Vars {
    fn key(&self, name: &str) -> mlua::Result<String> {
        if name.is_empty() || name.len() > VAR_NAME_MAX {
            return Err(mlua::Error::runtime(format!("a variable's name of 1 to {VAR_NAME_MAX} bytes")));
        }
        Ok(format!("{}{name}", self.prefix))
    }

    /// The names it holds, in order.
    fn names(&self, lua: &Lua) -> mlua::Result<Vec<String>> {
        let c = ctx(lua)?;
        let s = c.store.borrow();
        Ok(s.range(self.prefix.clone()..).take_while(|(k, _)| k.starts_with(&self.prefix)).map(|(k, _)| k[self.prefix.len()..].to_string()).collect())
    }
}

impl UserData for Vars {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method("__index", |lua, v, name: String| store_get(lua, &v.key(&name)?));
        methods.add_meta_method("__newindex", |lua, v, (name, value): (String, Value)| {
            let key = v.key(&name)?;
            if !value.is_nil() && !ctx(lua)?.store.borrow().contains_key(&key) && v.names(lua)?.len() >= VARS_MAX {
                return Err(mlua::Error::runtime(format!("{VARS_MAX} variables at most in one scope")));
            }
            store_set(lua, "a variable", key, value)
        });
        // Its names (`for _, name in v() do`: a table of them, in order).
        methods.add_meta_method("__call", |lua, v, ()| lua.create_sequence_from(v.names(lua)?));
        methods.add_meta_method("__len", |lua, v, ()| Ok(v.names(lua)?.len()));
    }
}

/// The kept timers one owner (a character, or the server) has in a package, at most, and the
/// longest one (seconds: a year).
const KEPT_TIMERS_MAX: usize = 32;
const KEPT_TIMER_LONGEST: f64 = 366.0 * 86400.0;

/// Set (`seconds`), or take away (none), the kept timer `name` of `owner` (a character's
/// key part, or `-` for the server's own); §26.204. It comes due by the real clock and is
/// kept in the package's store, so it outlasts a restart.
fn kept_timer(lua: &Lua, what: &str, owner: &str, name: &str, seconds: Option<f64>, data: Value) -> mlua::Result<()> {
    let prefix = format!("{}{owner}/", crate::TIMERS);
    let key = format!("{prefix}{}", key_part(what, name)?);
    let Some(seconds) = seconds else { return store_set(lua, what, key, Value::Nil) };
    if !(seconds.is_finite() && (0.0..=KEPT_TIMER_LONGEST).contains(&seconds)) {
        return Err(mlua::Error::runtime(format!("{what}: seconds from 0 to a year")));
    }
    let (has, count, real) = {
        let c = ctx(lua)?;
        let s = c.store.borrow();
        (s.contains_key(&key), s.range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)).count(), c.clock.real)
    };
    if !has && count >= KEPT_TIMERS_MAX {
        return Err(mlua::Error::runtime(format!("{what}: {KEPT_TIMERS_MAX} kept timers at most")));
    }
    let t = lua.create_table()?;
    t.set("due", real + seconds)?;
    t.set("data", data)?;
    store_set(lua, what, key, Value::Table(t))
}

/// The seconds left of the kept timer `name` of `owner` (0 when due and not yet run; nil:
/// no such timer).
fn kept_timer_left(lua: &Lua, what: &str, owner: &str, name: &str) -> mlua::Result<Option<f64>> {
    let key = format!("{}{owner}/{}", crate::TIMERS, key_part(what, name)?);
    let c = ctx(lua)?;
    let s = c.store.borrow();
    let Some(v) = s.get(&key).and_then(|j| serde_json::from_str::<serde_json::Value>(j).ok()) else { return Ok(None) };
    Ok(v.get("due").and_then(|d| d.as_f64()).map(|d| (d - c.clock.real).max(0.0)))
}

/// A name as a part of a variable's key: lower case, and none of the key's own marks.
fn key_part(what: &str, s: &str) -> mlua::Result<String> {
    let s = s.trim();
    if s.is_empty() || s.len() > 64 || s.contains(['/', crate::VARS_MARK]) {
        return Err(mlua::Error::runtime(format!("{what}: a name of 1 to 64 bytes without '/'")));
    }
    Ok(s.to_ascii_lowercase())
}

/// A player as a script holds it: by its session (module notes of [`crate::types::Who`]).
#[derive(Clone)]
pub(crate) struct PlayerRef {
    session: u64,
    id: u32,
    character: String,
    name: String,
}

/// A handle on player `w`.
pub(crate) fn player(lua: &Lua, w: &Who) -> mlua::Result<AnyUserData> {
    lua.create_userdata(PlayerRef { session: w.session, id: w.id, character: w.character.clone(), name: w.name.clone() })
}

/// Have the server look up a placed reference by name ([`crate::Host::watched`]): the name
/// in lower case. 256 a package.
fn watch(lua: &Lua, what: &str, name: &str) -> mlua::Result<String> {
    let r = name.trim().to_lowercase();
    if r.is_empty() || r.len() > 128 {
        return Err(mlua::Error::runtime(format!("{what}: a placed reference's Editor ID")));
    }
    let mut c = ctx(lua)?;
    if !c.watched.contains(&r) {
        if c.watched.len() >= 256 {
            return Err(mlua::Error::runtime(format!("{what}: 256 references at most")));
        }
        c.watched.insert(r.clone());
    }
    Ok(r)
}

fn player_of(lua: &Lua, p: &PlayerView) -> mlua::Result<AnyUserData> {
    lua.create_userdata(PlayerRef { session: p.session, id: p.id, character: p.character.clone(), name: p.name.clone() })
}

impl PlayerRef {
    /// Its view this frame; none once it left (a stale handle, warned once a call).
    fn get<R>(&self, lua: &Lua, f: impl FnOnce(&PlayerView) -> R) -> Option<R> {
        let v = view(lua);
        v.player(self.session).map(f)
    }

    fn live(&self, lua: &Lua, what: &str) -> mlua::Result<bool> {
        if view(lua).player(self.session).is_some() {
            return Ok(true);
        }
        ctx(lua)?.log(true, format!("{what} on {} who has left: nothing done", self.name));
        Ok(false)
    }
}

/// A teleport's or a spawn's place: a player handle, a reference's Editor ID, or a spot of
/// a cell (`{cell = "MPArena", x =, y =, z =, yaw =, lean_x =, lean_y =}`, degrees).
fn target(v: Value) -> mlua::Result<Target> {
    match v {
        Value::UserData(u) => Ok(Target::Player(u.borrow::<PlayerRef>()?.session)),
        Value::String(s) => Ok(Target::Reference(s.to_str()?.to_string())),
        Value::Integer(n) => Ok(Target::Reference(format!("{n:08X}"))),
        Value::Table(t) => {
            let cell: String = t.get::<Option<String>>("cell")?.ok_or_else(|| mlua::Error::runtime("a spot names its cell: {cell =, x =, y =, z =}"))?;
            let n = |k: &str| -> mlua::Result<f32> {
                let v: Option<f64> = t.get(k)?;
                match v {
                    Some(v) if v.is_finite() => Ok(v as f32),
                    None if matches!(k, "yaw" | "lean_x" | "lean_y") => Ok(0.0),
                    _ => Err(mlua::Error::runtime(format!("a spot's {k}: a number"))),
                }
            };
            Ok(Target::Spot { cell, pos: [n("x")?, n("y")?, n("z")?], yaw: n("yaw")?.to_radians(), lean: [n("lean_x")?.to_radians(), n("lean_y")?.to_radians()] })
        }
        _ => Err(mlua::Error::runtime("a place is a player, a reference's Editor ID or a spot {cell =, x =, y =, z =}")),
    }
}

/// What a spawned actor is like, from a script's table (`nvf.world.manner(tag, {level =,
/// health =, keeps =, route = {spots}, wait =})`).
fn manner(t: &Table) -> mlua::Result<Manner> {
    let number = |k: &str, most: f64| -> mlua::Result<Option<f64>> {
        let v: Option<f64> = t.get(k)?;
        match v {
            Some(v) if !v.is_finite() || !(1.0..=most).contains(&v) => Err(mlua::Error::runtime(format!("nvf.world.manner: {k}, 1 to {most}"))),
            v => Ok(v),
        }
    };
    let route = match t.get::<Option<Table>>("route")? {
        Some(list) => list.sequence_values::<Value>().map(|v| target(v?)).collect::<mlua::Result<Vec<_>>>()?,
        None => Vec::new(),
    };
    if route.len() > 64 || route.iter().any(|r| matches!(r, Target::Player(_))) {
        return Err(mlua::Error::runtime("nvf.world.manner: route, 64 spots or references at most"));
    }
    let wait: f64 = t.get::<Option<f64>>("wait")?.unwrap_or(0.0);
    if !wait.is_finite() || !(0.0..=86_400.0).contains(&wait) {
        return Err(mlua::Error::runtime("nvf.world.manner: wait, 0 to 86400 seconds"));
    }
    Ok(Manner { level: number("level", 1000.0)?.map(|v| v as u16), health: number("health", 1_000_000.0)?.map(|v| v as f32), keeps: t.get::<Option<bool>>("keeps")?.unwrap_or(false), route, wait: wait as f32 })
}

/// A respawn rule from a script's table (`p:respawn_rule{at = ..., wait =, keep =}`).
fn respawn_rule(t: &Table) -> mlua::Result<RespawnRule> {
    let at = match t.get::<Value>("at")? {
        Value::Table(list) if list.contains_key("cell")? => vec![target(Value::Table(list))?],
        Value::Table(list) => list.sequence_values::<Value>().map(|v| target(v?)).collect::<mlua::Result<Vec<_>>>()?,
        Value::Nil => return Err(mlua::Error::runtime("respawn_rule: at = a place or a list of places")),
        v => vec![target(v)?],
    };
    if at.is_empty() || at.len() > 64 {
        return Err(mlua::Error::runtime("respawn_rule: 1 to 64 places"));
    }
    let wait: f64 = t.get::<Option<f64>>("wait")?.unwrap_or(3.0);
    if !wait.is_finite() || !(0.0..=600.0).contains(&wait) {
        return Err(mlua::Error::runtime("respawn_rule: wait, 0 to 600 seconds"));
    }
    Ok(RespawnRule { at, wait: wait as f32, keep: t.get::<Option<bool>>("keep")?.unwrap_or(true) })
}

/// The most players in one exchange, and lines of one of them.
const SHARES_MAX: usize = 32;
const LINES_MAX: usize = 64;
/// The game's caps.
const CAPS: &str = "Caps001";

/// Items from a script's list: `{ {"Stimpak", 2}, {item = "Stimpak", count = 2} }`.
fn lines(what: &str, list: Option<Table>) -> mlua::Result<Vec<(String, i32)>> {
    let mut out = Vec::new();
    for l in list.iter().flat_map(|t| t.sequence_values::<Table>()) {
        let l = l?;
        let item: Option<String> = match l.get::<Option<String>>(1)? {
            Some(i) => Some(i),
            None => l.get("item")?,
        };
        let count: Option<i32> = match l.get::<Option<i32>>(2)? {
            Some(n) => Some(n),
            None => l.get("count")?,
        };
        let (item, count) = (item.unwrap_or_default(), count.unwrap_or(1));
        if item.is_empty() || count <= 0 {
            return Err(mlua::Error::runtime(format!("{what}: an item's Editor ID and a count above 0 on each line")));
        }
        out.push((item, count));
    }
    if out.len() > LINES_MAX {
        return Err(mlua::Error::runtime(format!("{what}: {LINES_MAX} lines at most")));
    }
    Ok(out)
}

/// A number of caps, whole, in a script's table: below 0 out of an account.
fn caps_of(what: &str, v: Option<f64>) -> mlua::Result<i64> {
    match v {
        None => Ok(0),
        Some(v) if v.is_finite() && v.abs() <= 1.0e9 => Ok(v.round() as i64),
        _ => Err(mlua::Error::runtime(format!("{what}: a number of caps"))),
    }
}

/// The character a script names: a player, or its number (`p.id`, `nvf.characters`).
fn number_of(what: &str, v: Value) -> mlua::Result<u32> {
    let id = match v {
        Value::UserData(u) => u.borrow::<PlayerRef>()?.id,
        Value::Integer(n) => u32::try_from(n).unwrap_or(0),
        Value::Number(n) if n.fract() == 0.0 && (1.0..=f64::from(u32::MAX)).contains(&n) => n as u32,
        _ => 0,
    };
    if id == 0 {
        return Err(mlua::Error::runtime(format!("{what}: a player or a character's number (p.id)")));
    }
    Ok(id)
}

/// What of an exchange is no player's: the caps on an account or in a treasury and the rows of
/// the package's own store it writes (`store = {key = value}`, `forget = {"key"}`).
fn own_rows(lua: &Lua, what: &str, t: &Table) -> mlua::Result<Vec<Row>> {
    let mut keys: Vec<(String, Option<String>)> = Vec::new();
    for kv in t.get::<Option<Table>>("store")?.iter().flat_map(|v| v.pairs::<String, Value>()) {
        let (key, v) = kv?;
        keys.push((key, Some(stored(lua, what, v)?)));
    }
    keys.extend(t.get::<Option<Vec<String>>>("forget")?.unwrap_or_default().into_iter().map(|k| (k, None)));
    if keys.iter().any(|(k, _)| k.is_empty() || k.len() > STORE_KEY_MAX || k.starts_with(crate::VARS_MARK)) {
        return Err(mlua::Error::runtime(format!("{what}: a key of the store of 1 to {STORE_KEY_MAX} bytes")));
    }
    let c = ctx(lua)?;
    let s = c.store.borrow();
    Ok(keys.into_iter().map(|(key, now)| Row { was: s.get(&key).cloned(), key, now }).collect())
}

/// The caps `t.bank` moves on character `id`'s account.
fn account_part(lua: &Lua, what: &str, id: Option<u32>, t: &Table) -> mlua::Result<Option<(Purse, i64)>> {
    let n = caps_of(what, t.get("bank")?)?;
    if n == 0 {
        return Ok(None);
    }
    need(lua, "bank")?;
    match id {
        Some(id) if id != 0 => Ok(Some((Purse::Account(id), n))),
        _ => Err(mlua::Error::runtime(format!("{what}: bank = without whose account it is"))),
    }
}

/// One player's part of an exchange, and the rows of the store it writes, from a script's
/// table (`p:exchange`'s).
fn share(lua: &Lua, what: &str, p: &PlayerRef, t: &Table) -> mlua::Result<(Share, Vec<Row>)> {
    let mut give = lines(what, t.get("give")?)?;
    let n = |k: &str| -> mlua::Result<u32> { Ok(t.get::<Option<f64>>(k)?.filter(|v| v.is_finite()).map_or(0, |v| v.clamp(0.0, 1.0e6).round() as u32)) };
    let caps = n("caps")?;
    if caps > 0 {
        give.push((CAPS.to_string(), caps as i32));
    }
    let perks: Vec<String> = t.get::<Option<Vec<String>>>("perks")?.unwrap_or_default();
    if !perks.is_empty() {
        need(lua, "players.write")?;
    }
    let mut keys: Vec<(String, Option<String>)> = Vec::new();
    let (vars, clear, timers) = (t.get::<Option<Table>>("vars")?, t.get::<Option<Vec<String>>>("clear")?, t.get::<Option<Table>>("timers")?);
    if vars.is_some() || clear.is_some() || timers.is_some() {
        if p.character.is_empty() {
            return Err(mlua::Error::runtime(format!("{what}: this player has no character yet")));
        }
        let who = key_part(what, &p.character)?;
        let own = Vars { prefix: format!("{}p/{who}/", crate::VARS_MARK) };
        for kv in vars.iter().flat_map(|v| v.pairs::<String, Value>()) {
            let (name, v) = kv?;
            keys.push((own.key(&name)?, Some(stored(lua, what, v)?)));
        }
        for name in clear.unwrap_or_default() {
            keys.push((own.key(&name)?, None));
        }
        let real = ctx(lua)?.clock.real;
        for kv in timers.iter().flat_map(|v| v.pairs::<String, f64>()) {
            let (name, seconds) = kv?;
            if !(seconds.is_finite() && (0.0..=KEPT_TIMER_LONGEST).contains(&seconds)) {
                return Err(mlua::Error::runtime(format!("{what}: a timer's seconds from 0 to a year")));
            }
            keys.push((format!("{}{who}/{}", crate::TIMERS, key_part(what, &name)?), Some(serde_json::json!({ "due": real + seconds }).to_string())));
        }
    }
    let c = ctx(lua)?;
    let s = c.store.borrow();
    let rows = keys.into_iter().map(|(key, now)| Row { was: s.get(&key).cloned(), key, now }).collect();
    Ok((Share { session: p.session, take: lines(what, t.get("take")?)?, give, xp: n("xp")?, perks }, rows))
}

/// Ask for `a`; `on(ok, why)` hears what came of it.
fn act_then(lua: &Lua, a: Action, on: Option<Function>) -> mlua::Result<u64> {
    let id = act(lua, a)?;
    if let Some(f) = on {
        ctx(lua)?.answers.insert(id, f);
    }
    Ok(id)
}

impl UserData for PlayerRef {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("name", |_, p| Ok(p.name.clone()));
        fields.add_field_method_get("character_id", |_, p| Ok(p.character.clone()));
        // Its character's number: what its account, its faction and a gift go by. nil before
        // its character is loaded.
        fields.add_field_method_get("id", |_, p| Ok(Some(p.id).filter(|n| *n != 0)));
        fields.add_field_method_get("session", |_, p| Ok(p.session));
        fields.add_field_method_get("valid", |lua, p| Ok(p.get(lua, |_| ()).is_some()));
        fields.add_field_method_get("account", |lua, p| Ok(p.get(lua, |v| v.account.clone())));
        fields.add_field_method_get("slot", |lua, p| Ok(p.get(lua, |v| v.slot)));
        fields.add_field_method_get("is_admin", |lua, p| Ok(p.get(lua, |v| v.admin)));
        fields.add_field_method_get("ready", |lua, p| Ok(p.get(lua, |v| v.ready)));
        fields.add_field_method_get("level", |lua, p| Ok(p.get(lua, |v| v.level)));
        fields.add_field_method_get("xp", |lua, p| Ok(p.get(lua, |v| v.xp)));
        fields.add_field_method_get("hp", |lua, p| Ok(p.get(lua, |v| v.health)));
        fields.add_field_method_get("hp_max", |lua, p| Ok(p.get(lua, |v| v.health_max)));
        // Its party's number (nil in none), whether it leads it.
        fields.add_field_method_get("party", |lua, p| Ok(p.get(lua, |v| v.party).filter(|n| *n != 0)));
        fields.add_field_method_get("party_leader", |lua, p| Ok(p.get(lua, |v| v.party_leader).unwrap_or(false)));
        // The players' faction it is of, by name (nil in none).
        fields.add_field_method_get("faction", |lua, p| Ok(p.get(lua, |v| v.faction.clone()).filter(|f| !f.is_empty())));
        fields.add_field_method_get("faction_rank", |lua, p| Ok(p.get(lua, |v| v.faction_rank.clone()).filter(|f| !f.is_empty())));
        fields.add_field_method_get("dead", |lua, p| Ok(p.get(lua, |v| v.dead)));
        fields.add_field_method_get("cell", |lua, p| Ok(p.get(lua, |v| v.cell.clone())));
        // The interior's Editor ID, or the worldspace's outdoors: as a spot names its cell.
        fields.add_field_method_get("place", |lua, p| Ok(p.get(lua, |v| v.place.clone())));
        fields.add_field_method_get("cell_name", |lua, p| Ok(p.get(lua, |v| v.cell_name.clone())));
        fields.add_field_method_get("interior", |lua, p| Ok(p.get(lua, |v| v.interior)));
        fields.add_field_method_get("pos", |lua, p| match p.get(lua, |v| v.pos) {
            Some([x, y, z]) => {
                let t = lua.create_table()?;
                t.set("x", x)?;
                t.set("y", y)?;
                t.set("z", z)?;
                Ok(Value::Table(t))
            }
            None => Ok(Value::Nil),
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method("__tostring", |_, p, ()| Ok(format!("player {}", p.name)));
        methods.add_meta_method("__eq", |_, p, o: AnyUserData| Ok(o.borrow::<PlayerRef>().is_ok_and(|o| o.session == p.session && (p.session != 0 || o.id == p.id))));
        methods.add_method("inventory", |lua, p, ()| {
            let Some(items) = p.get(lua, |v| v.items.clone()) else { return Ok(Value::Nil) };
            let t = lua.create_table()?;
            for (k, n) in items {
                t.set(k, n)?;
            }
            Ok(Value::Table(t))
        });
        // Its character's variables: its own (`p:vars()`), or its with an NPC or any other
        // thing named (`p:vars("MPTraderBuster")`). Kept by character, so they outlast its
        // leaving and the server's restart, and a handle of a player who left still reads them.
        methods.add_method("vars", |lua, p, with: Option<String>| {
            if p.character.is_empty() {
                return Err(mlua::Error::runtime("p:vars: this player has no character yet"));
            }
            let who = key_part("p:vars", &p.character)?;
            let prefix = match with {
                None => format!("{}p/{who}/", crate::VARS_MARK),
                Some(n) => format!("{}n/{who}/{}/", crate::VARS_MARK, key_part("p:vars", &n)?),
            };
            lua.create_userdata(Vars { prefix })
        });
        // A kept timer of its character (`p:timer("name", seconds, data)`; `seconds` nil takes
        // it away): the package hears `timer(p, name, data)` once it is due and the
        // character plays; it outlasts a leave and a restart.
        methods.add_method("timer", |lua, p, (name, seconds, data): (String, Option<f64>, Value)| {
            if p.character.is_empty() {
                return Err(mlua::Error::runtime("p:timer: this player has no character yet"));
            }
            kept_timer(lua, "p:timer", &key_part("p:timer", &p.character)?, &name, seconds, data)
        });
        methods.add_method("timer_left", |lua, p, name: String| kept_timer_left(lua, "p:timer_left", &key_part("p:timer_left", &p.character)?, &name));
        // Its party's variables, shared by the members (in no party: its own, apart from
        // `p:vars()`). They last while the server runs: a party is not kept across a restart.
        methods.add_method("party_vars", |lua, p, ()| {
            let Some(party) = p.get(lua, |v| v.party) else {
                ctx(lua)?.log(true, format!("party_vars on {} who has left: nil", p.name));
                return Ok(Value::Nil);
            };
            let prefix = match party {
                0 => format!("{}c:{}/", crate::PARTY_VARS, key_part("p:party_vars", &p.character)?),
                n => format!("{}{n}/", crate::PARTY_VARS),
            };
            Ok(Value::UserData(lua.create_userdata(Vars { prefix })?))
        });
        // The players of its party, itself among them (empty in none).
        methods.add_method("party_members", |lua, p, ()| {
            let v = view(lua);
            let t = lua.create_table()?;
            for m in v.player(p.session).map_or(&[][..], |me| me.party_members.as_slice()).iter().filter_map(|s| v.player(*s)) {
                t.push(player_of(lua, m)?)?;
            }
            Ok(t)
        });
        methods.add_method("count", |lua, p, item: String| Ok(p.get(lua, |v| v.items.iter().filter(|(k, _)| k.eq_ignore_ascii_case(&item)).map(|(_, n)| *n).sum::<i32>())));
        // A skill or an attribute ("Speech", "Strength"), perks and effects counted: nil
        // while the player talks with nobody, and for a name that is none of them.
        methods.add_method("av", |lua, p, name: String| Ok(p.get(lua, |v| v.values.get(&name.to_ascii_lowercase()).copied()).flatten()));
        // How far the player stands from a placed reference or a spot (game units): nil when that is in
        // another place, is not in the world, or has not been looked up yet.
        methods.add_method("distance", |lua, p, to: Value| {
            let far = |pos: [f32; 3], to: [f32; 3]| f64::from((0..3).map(|i| (pos[i] - to[i]).powi(2)).sum::<f32>().sqrt());
            let r = match to {
                Value::String(s) => s.to_str()?.to_string(),
                Value::Table(_) => {
                    let Target::Spot { cell, pos: to, .. } = target(to)? else { return Ok(None) };
                    return Ok(p.get(lua, |v| (v.place.clone(), v.pos)).filter(|(place, _)| !place.is_empty() && place.eq_ignore_ascii_case(&cell)).map(|(_, pos)| far(pos, to)));
                }
                _ => return Err(mlua::Error::runtime("p:distance: a reference's Editor ID or a spot {cell =, x =, y =, z =}")),
            };
            let r = watch(lua, "p:distance", &r)?;
            let v = view(lua);
            let Some(Some(w)) = v.refs.get(&r) else { return Ok(None) };
            Ok(p.get(lua, |v| (v.space, v.pos)).filter(|(space, _)| w.there && *space != 0 && *space == w.space).map(|(_, pos)| far(pos, w.pos)))
        });
        // Whether it stands in one of the package's zones (`nvf.zones.add`).
        methods.add_method("in_zone", |lua, p, id: String| {
            let id = key_part("p:in_zone", &id)?;
            let c = ctx(lua)?;
            Ok(c.view.zones.get(&(c.package.clone(), id)).is_some_and(|z| z.contains(&p.session)))
        });
        methods.add_method("tell", |lua, p, t: String| {
            if !p.live(lua, "tell")? {
                return Ok(None);
            }
            act(lua, Action::Tell { session: p.session, text: text(t) }).map(Some)
        });
        methods.add_method("notify", |lua, p, t: String| {
            if !p.live(lua, "notify")? {
                return Ok(None);
            }
            act(lua, Action::Notify { session: p.session, text: text(t) }).map(Some)
        });
        methods.add_method("kick", |lua, p, why: Option<String>| {
            if !p.live(lua, "kick")? {
                return Ok(None);
            }
            act(lua, Action::Kick { session: p.session, why: why.unwrap_or_else(|| "by a script".into()) }).map(Some)
        });
        methods.add_method("give", |lua, p, (item, count, why): (String, Option<i32>, Option<String>)| {
            if !p.live(lua, "give")? {
                return Ok(None);
            }
            let count = count.unwrap_or(1);
            if count <= 0 {
                return Err(mlua::Error::runtime("give: a count above 0"));
            }
            act(lua, Action::Give { session: p.session, item, count, why: why.unwrap_or_default() }).map(Some)
        });
        methods.add_method("take", |lua, p, (item, count, why): (String, Option<i32>, Option<String>)| {
            if !p.live(lua, "take")? {
                return Ok(None);
            }
            let count = count.unwrap_or(1);
            if count <= 0 {
                return Err(mlua::Error::runtime("take: a count above 0"));
            }
            act(lua, Action::Take { session: p.session, item, count, why: why.unwrap_or_default() }).map(Some)
        });
        // Items out and in, caps, XP, perks and its variables, all or nothing (`nvf.exchange`
        // for more than one player): `on(ok, why)` hears what came of it.
        methods.add_method("exchange", |lua, p, (t, on): (Table, Option<Function>)| {
            if !p.live(lua, "exchange")? {
                return Ok(None);
            }
            let (share, mut rows) = share(lua, "p:exchange", p, &t)?;
            rows.extend(own_rows(lua, "p:exchange", &t)?);
            let money = account_part(lua, "p:exchange", Some(p.id), &t)?.into_iter().collect();
            act_then(lua, Action::Exchange { shares: vec![share], money, rows, why: t.get::<Option<String>>("why")?.unwrap_or_default() }, on).map(Some)
        });
        // Its game puts the item on (a weapon, armour), once it holds it.
        methods.add_method("equip", |lua, p, item: String| {
            if !p.live(lua, "equip")? {
                return Ok(None);
            }
            act(lua, Action::Equip { session: p.session, item }).map(Some)
        });
        methods.add_method("teleport", |lua, p, to: Value| {
            if !p.live(lua, "teleport")? {
                return Ok(None);
            }
            act(lua, Action::Teleport { session: p.session, to: target(to)? }).map(Some)
        });
        // Its next deaths go by this rule (nil: the server's own again).
        methods.add_method("respawn_rule", |lua, p, rule: Option<Table>| {
            if !p.live(lua, "respawn_rule")? {
                return Ok(None);
            }
            let rule = rule.as_ref().map(respawn_rule).transpose()?;
            act(lua, Action::RespawnRule { session: p.session, rule }).map(Some)
        });
        // XP and caps as an event's reward gives them (the caps one operation, the XP on the
        // character and the player's screen).
        methods.add_method("reward", |lua, p, (xp, caps): (Option<f64>, Option<f64>)| {
            if !p.live(lua, "reward")? {
                return Ok(None);
            }
            let n = |v: Option<f64>| v.filter(|v| v.is_finite()).map_or(0, |v| v.clamp(0.0, 1.0e6).round() as u32);
            act(lua, Action::Reward { session: p.session, xp: n(xp), caps: n(caps) }).map(Some)
        });
        // One rank more of a perk or a trait (its Editor ID), kept with the character; refused
        // to who has every rank of it (`action_done`).
        methods.add_method("perk", |lua, p, perk: String| {
            if !p.live(lua, "perk")? {
                return Ok(None);
            }
            act(lua, Action::Perk { session: p.session, perk }).map(Some)
        });
        methods.add_method("heal", |lua, p, amount: Option<f32>| {
            if !p.live(lua, "heal")? {
                return Ok(None);
            }
            act(lua, Action::Heal { session: p.session, amount }).map(Some)
        });
        methods.add_method("kill", |lua, p, ()| {
            if !p.live(lua, "kill")? {
                return Ok(None);
            }
            act(lua, Action::Kill { session: p.session }).map(Some)
        });
        methods.add_method("set_av", |lua, p, (av, value): (String, f32)| {
            if !p.live(lua, "set_av")? {
                return Ok(None);
            }
            act(lua, Action::SetAv { session: p.session, av, value }).map(Some)
        });
        methods.add_method("window", |lua, p, spec: Table| {
            if !p.live(lua, "window")? {
                return Ok(None);
            }
            let w = window(&spec)?;
            let on: Option<Function> = spec.get("on")?;
            {
                let mut c = ctx(lua)?;
                c.windows.insert((p.session, w.id.clone()));
                match on {
                    Some(f) => c.window_fns.insert((p.session, w.id.clone()), f),
                    None => c.window_fns.remove(&(p.session, w.id.clone())),
                };
            }
            act(lua, Action::Window { session: p.session, window: w }).map(Some)
        });
        // The player's quests in its Pip-Boy's list (§26.218): the whole list each time, as
        // `{ {id=, name=, text=, state = "running"|"completed"|"failed", objectives = {
        // {text=, done=}, ... }}, ... }`; an empty table takes them away.
        methods.add_method("journal", |lua, p, list: Table| {
            if !p.live(lua, "journal")? {
                return Ok(None);
            }
            let quests = journal(lua, &list)?;
            act(lua, Action::Journal { session: p.session, quests }).map(Some)
        });
        methods.add_method("close_window", |lua, p, id: String| {
            {
                let mut c = ctx(lua)?;
                c.windows.remove(&(p.session, id.clone()));
                c.window_fns.remove(&(p.session, id.clone()));
            }
            act(lua, Action::CloseWindow { session: p.session, id }).map(Some)
        });
    }
}

/// A window from a script's table (`p:window{...}`).
fn window(t: &Table) -> mlua::Result<Window> {
    let id: String = t.get::<Option<String>>("id")?.unwrap_or_else(|| "main".into());
    if id.is_empty() || id.len() > 64 {
        return Err(mlua::Error::runtime("window: an id of 1 to 64 characters"));
    }
    let mut buttons = Vec::new();
    if let Some(bs) = t.get::<Option<Table>>("buttons")? {
        for b in bs.sequence_values::<Value>() {
            match b? {
                Value::String(s) => {
                    let s = s.to_str()?.to_string();
                    buttons.push((s.clone(), s));
                }
                Value::Table(b) => {
                    let id: String = b.get("id")?;
                    let label: Option<String> = b.get("label")?;
                    buttons.push((id.clone(), label.unwrap_or(id)));
                }
                _ => return Err(mlua::Error::runtime("window: a button is a word or {id=..., label=...}")),
            }
        }
    }
    let list: Vec<String> = match t.get::<Option<Table>>("list")? {
        Some(l) => l.sequence_values::<String>().collect::<mlua::Result<_>>()?,
        None => Vec::new(),
    };
    if buttons.len() > 8 || list.len() > 64 {
        return Err(mlua::Error::runtime("window: at most 8 buttons and 64 lines"));
    }
    if buttons.is_empty() {
        buttons.push(("close".into(), "Close".into()));
    }
    Ok(Window {
        id,
        title: text(t.get::<Option<String>>("title")?.unwrap_or_default()),
        text: text(t.get::<Option<String>>("text")?.unwrap_or_default()),
        list: list.into_iter().map(text).collect(),
        buttons,
        input: t.get::<Option<String>>("input")?,
    })
}

/// The most quests a journal holds, objectives a quest (what the Pip-Boy is sent; nvf-net
/// `repl::JOURNAL_QUESTS_MAX` and the like).
const JOURNAL_QUESTS: usize = 48;
const JOURNAL_OBJECTIVES: usize = 8;

/// `p:journal`'s list read ([`JournalQuest`]).
fn journal(lua: &Lua, t: &Table) -> mlua::Result<Vec<JournalQuest>> {
    let mut out = Vec::new();
    for q in t.sequence_values::<Table>() {
        let q = q?;
        let id: String = q.get::<Option<String>>("id")?.ok_or_else(|| mlua::Error::runtime("journal: each quest has an id"))?;
        if id.is_empty() || id.len() > 64 {
            return Err(mlua::Error::runtime("journal: an id of 1 to 64 characters"));
        }
        let state = match q.get::<Option<String>>("state")?.as_deref() {
            None | Some("running") => JournalState::Running,
            Some("completed") => JournalState::Completed,
            Some("failed") => JournalState::Failed,
            Some(other) => return Err(mlua::Error::runtime(format!("journal: {id}: a state is running, completed or failed, not {other:?}"))),
        };
        let (mut objectives, mut marks) = (Vec::new(), Vec::new());
        if let Some(os) = q.get::<Option<Table>>("objectives")? {
            for o in os.sequence_values::<Value>() {
                match o? {
                    Value::String(s) => objectives.push((text(s.to_str()?.to_string()), false)),
                    Value::Table(o) => {
                        let done = o.get::<Option<bool>>("done")?.unwrap_or(false);
                        objectives.push((text(o.get::<Option<String>>("text")?.unwrap_or_default()), done));
                        let at: Value = o.get("at")?;
                        if !done && !at.is_nil() {
                            marks.push(journal_at(lua, at)?);
                        }
                    }
                    _ => return Err(mlua::Error::runtime(format!("journal: {id}: an objective is words or {{text=, done=}}"))),
                }
            }
        }
        if objectives.len() > JOURNAL_OBJECTIVES {
            return Err(mlua::Error::runtime(format!("journal: {id}: at most {JOURNAL_OBJECTIVES} objectives")));
        }
        let name = text(q.get::<Option<String>>("name")?.unwrap_or_else(|| id.clone()));
        out.push(JournalQuest { id, name, text: text(q.get::<Option<String>>("text")?.unwrap_or_default()), state, objectives, marks });
    }
    if out.len() > JOURNAL_QUESTS {
        return Err(mlua::Error::runtime(format!("journal: at most {JOURNAL_QUESTS} quests")));
    }
    Ok(out)
}

/// An objective's `at`: a place as a spawn's, `{npc = its Editor ID}`, or a spot with the
/// `tag` of the package's spawn that stands there.
fn journal_at(lua: &Lua, at: Value) -> mlua::Result<JournalAt> {
    let Value::Table(t) = &at else { return target(at).map(JournalAt::Place) };
    if let Some(npc) = t.get::<Option<String>>("npc")? {
        return Ok(JournalAt::Npc(npc));
    }
    let tag: Option<String> = t.get("tag")?;
    let place = target(at)?;
    let Some(tag) = tag else { return Ok(JournalAt::Place(place)) };
    let key = format!("{}{}", crate::SPAWNS, spawn_tag("journal", &tag)?);
    let refs: Vec<u32> = ctx(lua)?.store.borrow().get(&key).and_then(|v| serde_json::from_str(v).ok()).unwrap_or_default();
    // The newest: those before it are the bodies of its earlier lives.
    Ok(refs.last().map_or(JournalAt::Place(place.clone()), |r| JournalAt::Spawned(*r, place)))
}

/// An actor as a script reads it (a kill's victim, the actor spoken with): `reference`,
/// `base`, `edid`, `name`.
pub(crate) fn actor(lua: &Lua, a: &Victim) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("reference", a.reference)?;
    t.set("base", a.base)?;
    t.set("edid", a.edid.clone())?;
    t.set("name", a.name.clone())?;
    Ok(t)
}

/// A spawn's tag as its key is made of it: 1 to 64 bytes, nothing below a space.
fn spawn_tag(what: &str, t: &str) -> mlua::Result<String> {
    if t.is_empty() || t.len() > 64 || t.chars().any(|c| c.is_control()) {
        return Err(mlua::Error::runtime(format!("{what}: a tag of 1 to 64 bytes")));
    }
    Ok(t.to_string())
}

/// The most things whose use one package hears of (`nvf.world.use`).
const USES_MAX: usize = 1024;

/// A topic's Editor ID as the gates and listeners are kept by it.
fn topic_name(what: &str, t: &str) -> mlua::Result<String> {
    let t = t.trim();
    if t.is_empty() || t.len() > 64 {
        return Err(mlua::Error::runtime(format!("{what}: a topic's Editor ID")));
    }
    Ok(t.to_ascii_lowercase())
}

/// The most topics one package gates, and hears.
const TOPICS_MAX: usize = 1024;

/// A players' faction as a script reads it.
fn faction(lua: &Lua, f: &FactionView) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    t.set("name", f.name.clone())?;
    t.set("founded", f.founded)?;
    t.set("treasury", f.treasury)?;
    t.set("strength", f.strength)?;
    t.set("captures", f.captures)?;
    t.set("rivals_killed", f.rivals)?;
    t.set("loners_killed", f.loners)?;
    t.set("points", f.points.clone())?;
    let v = view(lua);
    let members = lua.create_table()?;
    for m in &f.members {
        let of = lua.create_table()?;
        of.set("id", m.id)?;
        of.set("name", m.name.clone())?;
        of.set("rank", m.rank.clone())?;
        if let Some(p) = v.players.iter().find(|p| p.id == m.id) {
            of.set("player", player_of(lua, p)?)?;
        }
        members.push(of)?;
    }
    t.set("members", members)?;
    Ok(t)
}

/// A value for the console.
pub(crate) fn show(v: &Value) -> String {
    match v {
        Value::Nil => "nil".into(),
        Value::Boolean(b) => b.to_string(),
        Value::Integer(n) => n.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => s.to_string_lossy(),
        Value::UserData(u) => u.borrow::<PlayerRef>().map(|p| format!("player {}", p.name)).unwrap_or_else(|_| "userdata".into()),
        Value::Table(t) => {
            let mut parts = Vec::new();
            for (k, v) in t.pairs::<Value, Value>().flatten().take(20) {
                parts.push(format!("{}={}", show(&k), show(&v)));
            }
            format!("{{{}}}", parts.join(", "))
        }
        other => other.type_name().to_string(),
    }
}

/// An event's arguments for its listeners (`nvf.on`).
pub(crate) fn event_args(lua: &Lua, e: &Event) -> mlua::Result<Vec<Value>> {
    let p = |w: &Who| -> mlua::Result<Value> { Ok(Value::UserData(player(lua, w)?)) };
    let s = |t: &str| -> mlua::Result<Value> { Ok(Value::String(lua.create_string(t)?)) };
    let opt = |w: &Option<Who>| -> mlua::Result<Value> { w.as_ref().map_or(Ok(Value::Nil), p) };
    let words = |t: &Option<String>| -> mlua::Result<Value> { t.as_deref().map_or(Ok(Value::Nil), s) };
    Ok(match e {
        Event::ServerStart | Event::ServerStop { .. } => vec![],
        Event::PlayerJoin { who } | Event::PlayerReady { who } | Event::Respawn { who } => vec![p(who)?],
        Event::PlayerLeave { who, why } => vec![p(who)?, s(why)?],
        Event::Chat { who, channel, text } => vec![p(who)?, s(text)?, s(channel)?],
        Event::Command { .. } | Event::Ui { .. } => vec![],
        Event::Kill { killer, victim } => {
            let t = lua.create_table()?;
            t.set("reference", victim.reference)?;
            t.set("base", victim.base)?;
            t.set("edid", victim.edid.clone())?;
            t.set("name", victim.name.clone())?;
            // The package's own tag it was spawned under (`nvf.world.spawn`), if any.
            let tag = ctx(lua)?.store.borrow().range(crate::SPAWNS.to_string()..).take_while(|(k, _)| k.starts_with(crate::SPAWNS)).find(|(_, v)| serde_json::from_str::<Vec<u32>>(v).is_ok_and(|r| r.contains(&victim.reference))).map(|(k, _)| k[crate::SPAWNS.len()..].to_string());
            if let Some(tag) = tag {
                t.set("tag", tag)?;
            }
            vec![opt(killer)?, Value::Table(t)]
        }
        Event::Death { who, killer } => vec![p(who)?, opt(killer)?],
        Event::CellEnter { who, cell, from } => vec![p(who)?, s(cell)?, s(from)?],
        Event::LevelUp { who, level } => vec![p(who)?, Value::Integer(i64::from(*level))],
        Event::PartyJoin { who, party } | Event::PartyLeave { who, party } => vec![p(who)?, Value::Integer(i64::from(*party))],
        Event::Xp { who, amount } => vec![p(who)?, Value::Number(*amount)],
        Event::ItemOp { who, kind, lines } => {
            let t = lua.create_table()?;
            for (i, (item, n)) in lines.iter().enumerate() {
                let l = lua.create_table()?;
                l.set("item", item.clone())?;
                l.set("count", *n)?;
                t.set(i + 1, l)?;
            }
            vec![p(who)?, s(kind)?, Value::Table(t)]
        }
        Event::EventOpen { name } | Event::EventClose { name } => vec![s(name)?],
        Event::ObjectRespawn { reference } => vec![s(reference)?],
        Event::QuestStart { who, quest } => vec![opt(who)?, s(quest)?],
        Event::QuestRefused { who, quest, why } => vec![opt(who)?, s(quest)?, s(why)?],
        Event::ActionDone { id, ok, why, .. } => vec![Value::Integer(*id as i64), Value::Boolean(*ok), s(why)?],
        Event::Activate { who, reference, .. } => vec![p(who)?, s(reference)?],
        Event::Use { who, reference, name, tag, .. } => {
            let t = lua.create_table()?;
            t.set("reference", *reference)?;
            for (k, v) in [("name", name), ("tag", tag)].into_iter().filter(|(_, v)| !v.is_empty()) {
                t.set(k, v.as_str())?;
            }
            vec![p(who)?, Value::Table(t)]
        }
        Event::Timer { who, name, data, .. } => {
            let v: serde_json::Value = serde_json::from_str(data).map_err(mlua::Error::external)?;
            vec![opt(who)?, s(name)?, lua.to_value_with(&v, mlua::serde::SerializeOptions::new().serialize_none_to_null(false).serialize_unit_to_null(false))?]
        }
        Event::Dialogue { who, topic, speaker } => vec![p(who)?, s(topic)?, Value::Table(actor(lua, speaker)?)],
        Event::CaptureStart { who, point, faction } => vec![p(who)?, s(point)?, s(faction)?],
        Event::CaptureBroken { point, faction } => vec![s(point)?, s(faction)?],
        Event::CaptureDone { point, faction, from } => vec![s(point)?, s(faction)?, words(from)?],
        Event::House { who, house, why, .. } => vec![p(who)?, s(house)?, s(why)?],
        Event::Casino { who, bet, won } => {
            let t = lua.create_table()?;
            t.set("game", bet.game.clone())?;
            t.set("against", bet.against.clone())?;
            t.set("item", bet.item.clone())?;
            t.set("stake", bet.stake)?;
            t.set("won", *won)?;
            if !bet.place.is_empty() {
                t.set("place", bet.place.clone())?;
            }
            vec![p(who)?, Value::Table(t)]
        }
        Event::Travel { who, from, to } => vec![p(who)?, s(from)?, s(to)?],
        Event::Zone { who, zone, .. } => vec![p(who)?, s(zone)?],
        Event::FactionChange { who, faction, from } => vec![p(who)?, words(faction)?, words(from)?],
    })
}

/// Ask hook function `f` about `h`, the value so far `before` (module notes of
/// [`crate::Host::hook`]).
pub(crate) fn ask_hook(lua: &Lua, f: &Function, h: &Hook, before: Option<&Answer>) -> mlua::Result<Answer> {
    let num = |v: Value, was: f64| -> mlua::Result<Answer> {
        Ok(Answer::Number(match v {
            Value::Nil => was,
            Value::Integer(n) => n as f64,
            Value::Number(n) if n.is_finite() => n,
            _ => return Err(mlua::Error::runtime("this hook answers a number or nil")),
        }))
    };
    let allow = |r: MultiValue| -> mlua::Result<Answer> {
        let mut it = r.into_iter();
        Ok(match it.next() {
            Some(Value::Boolean(false)) => {
                let why = match it.next() {
                    Some(Value::String(s)) => s.to_str()?.to_string(),
                    _ => "refused by a script".into(),
                };
                Answer::Allow(Err(why))
            }
            _ => Answer::Allow(Ok(())),
        })
    };
    let was_num = |d: f64| match before {
        Some(Answer::Number(n)) => *n,
        _ => d,
    };
    match h {
        Hook::ChatFilter { who, channel, text } => {
            let now = match before {
                Some(Answer::Text(Some(t))) => t.clone(),
                _ => text.clone(),
            };
            let r: Value = f.call((player(lua, who)?, now.clone(), channel.clone()))?;
            Ok(Answer::Text(match r {
                Value::Nil | Value::Boolean(true) => Some(now),
                Value::Boolean(false) => None,
                Value::String(s) => Some(self::text(s.to_str()?.to_string())),
                _ => return Err(mlua::Error::runtime("chat_filter answers a text, false or nil")),
            }))
        }
        Hook::CanLogin { account, address } => allow(f.call((account.clone(), address.clone()))?),
        Hook::CanDamage { attacker, victim } => allow(f.call((player(lua, attacker)?, player(lua, victim)?))?),
        Hook::CanTake { who, container, item } => allow(f.call((player(lua, who)?, container.clone(), item.clone()))?),
        Hook::CanCapture { who, point, faction } => allow(f.call((player(lua, who)?, point.clone(), faction.clone()))?),
        Hook::CanTravel { who, from, to } => allow(f.call((player(lua, who)?, from.clone(), to.clone()))?),
        Hook::TravelPrice { who, from, to, price } => {
            let was = was_num(*price);
            num(f.call((player(lua, who)?, from.clone(), to.clone(), was))?, was)
        }
        Hook::Damage { attacker, victim, amount } => {
            let was = was_num(*amount);
            num(f.call((player(lua, attacker)?, player(lua, victim)?, was))?, was)
        }
        Hook::XpReward { who, amount, why } => {
            let was = was_num(*amount);
            num(f.call((player(lua, who)?, was, why.clone()))?, was)
        }
        Hook::BarterPrice { who, merchant, price, buying } => {
            let was = was_num(*price);
            num(f.call((player(lua, who)?, merchant.clone(), was, *buying))?, was)
        }
    }
}

/// A command's name as kept: lower case, without its `/`, letters, digits, `_` and `-`.
fn command_name(n: &str) -> mlua::Result<String> {
    let n = n.trim().trim_start_matches('/').to_ascii_lowercase();
    if n.is_empty() || n.len() > 32 || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err(mlua::Error::runtime("a command's name: letters, digits, _ and -, at most 32"));
    }
    Ok(n)
}

/// A module's name for `require`: letters, digits, `_`, `-` and `/` between them.
fn module_path(dir: &Path, name: &str) -> mlua::Result<PathBuf> {
    let ok = !name.is_empty() && name.split('/').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'));
    if !ok {
        return Err(mlua::Error::runtime(format!("require {name:?}: a module of the package's own folder (letters, digits, _, - and /)")));
    }
    let base = name.strip_prefix("./").unwrap_or(name);
    for ext in ["luau", "lua"] {
        let p = dir.join(format!("{base}.{ext}"));
        if p.is_file() {
            return Ok(p);
        }
    }
    Err(mlua::Error::runtime(format!("require {name:?}: no {name}.luau in the package's folder")))
}

/// A path in the package's own folder, given with `/` and without an extension: letters,
/// digits, `_` and `-` only, so nothing outside the folder can be named.
fn own_path(dir: &Path, what: &str, name: &str) -> mlua::Result<PathBuf> {
    let ok = !name.is_empty() && name.split('/').all(plain_name);
    if !ok {
        return Err(mlua::Error::runtime(format!("{what} {name:?}: a path in the package's own folder (letters, digits, _, - and /), without its extension")));
    }
    Ok(dir.join(name))
}

fn plain_name(part: &str) -> bool {
    !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Folders below the one asked that [`own_files`] looks into.
const FILES_DEPTH: usize = 3;

/// The files with `ext` in `dir` and the folders below it, as `sub/name` without the
/// extension, in name order. A name that begins with `_` or `.` is passed over, and so is
/// one [`own_path`] would refuse (`skipped`).
fn own_files(dir: &Path, ext: &str, depth: usize, under: &str, out: &mut Vec<String>, skipped: &mut Vec<String>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let is_dir = p.is_dir();
        let Some(name) = (if is_dir { p.file_name() } else { p.file_stem() }).and_then(|n| n.to_str()) else { continue };
        if name.starts_with(['_', '.']) || (!is_dir && p.extension().is_none_or(|e| !e.eq_ignore_ascii_case(ext))) {
            continue;
        }
        let path = format!("{under}{name}");
        if !plain_name(name) {
            skipped.push(path);
        } else if !is_dir {
            out.push(path);
        } else if depth > 0 {
            own_files(&p, ext, depth - 1, &format!("{path}/"), out, skipped);
        }
    }
}

/// Put the `nvf` table and the package's `require` in `lua`'s globals (before its sandbox).
pub(crate) fn install(lua: &Lua) -> mlua::Result<()> {
    let g = lua.globals();
    g.raw_set("loadstring", Value::Nil)?;
    g.raw_set("getfenv", Value::Nil)?;
    g.raw_set("setfenv", Value::Nil)?;
    g.raw_set(
        "require",
        lua.create_function(|lua, name: String| {
            if let Some(v) = ctx(lua)?.modules.get(&name).cloned() {
                return Ok(v);
            }
            let (path, pkg) = {
                let c = ctx(lua)?;
                (module_path(&c.dir, &name)?, c.package.clone())
            };
            let source = std::fs::read_to_string(&path).map_err(|e| mlua::Error::runtime(format!("require {name:?}: {e}")))?;
            let v: Value = lua.load(source).set_name(format!("@{pkg}/{name}")).call(())?;
            let v = if v.is_nil() { Value::Boolean(true) } else { v };
            ctx(lua)?.modules.insert(name, v.clone());
            Ok(v)
        })?,
    )?;
    // `print` goes to the server's log.
    g.raw_set(
        "print",
        lua.create_function(|lua, args: MultiValue| {
            let line = args.iter().map(show).collect::<Vec<_>>().join("\t");
            ctx(lua)?.log(false, line);
            Ok(())
        })?,
    )?;
    let nvf = lua.create_table()?;
    nvf.set("version", "1")?;
    nvf.set(
        "on",
        lua.create_function(|lua, (name, f): (String, Function)| {
            let name = name.to_ascii_lowercase();
            if !EVENTS.contains(&name.as_str()) && name != "ui" {
                return Err(mlua::Error::runtime(format!("nvf.on: no event {name:?} (there are {}, ui)", EVENTS.join(", "))));
            }
            ctx(lua)?.listeners.entry(name).or_default().push(f);
            Ok(())
        })?,
    )?;
    nvf.set(
        "hook",
        lua.create_function(|lua, (name, f): (String, Function)| {
            need(lua, "hooks")?;
            let name = name.to_ascii_lowercase();
            if !HOOKS.contains(&name.as_str()) {
                return Err(mlua::Error::runtime(format!("nvf.hook: no hook {name:?} (there are {})", HOOKS.join(", "))));
            }
            ctx(lua)?.hooks.insert(name, f);
            Ok(())
        })?,
    )?;
    nvf.set(
        "command",
        lua.create_function(|lua, (name, a, b): (String, Value, Option<Function>)| {
            let name = command_name(&name)?;
            let (opts, f) = match (a, b) {
                (Value::Function(f), None) => (None, f),
                (Value::Table(t), Some(f)) => (Some(t), f),
                (Value::Nil, Some(f)) => (None, f),
                _ => return Err(mlua::Error::runtime("nvf.command(name, [options], function)")),
            };
            let admin = opts.as_ref().map(|o| o.get::<Option<bool>>("admin")).transpose()?.flatten().unwrap_or(false);
            let help = opts.as_ref().map(|o| o.get::<Option<String>>("help")).transpose()?.flatten().unwrap_or_default();
            ctx(lua)?.commands.insert(name, Command { admin, help, f });
            Ok(())
        })?,
    )?;
    let timer = |lua: &Lua, due: f64, every: Option<f64>, at_hour: Option<f32>, f: Function| -> mlua::Result<u64> {
        let mut c = ctx(lua)?;
        let id = c.next_id();
        let due = c.clock.uptime + due;
        c.timers.push(Timer { id, due, every, at_hour, f });
        Ok(id)
    };
    nvf.set(
        "after",
        lua.create_function(move |lua, (secs, f): (f64, Function)| {
            if !secs.is_finite() || secs < 0.0 {
                return Err(mlua::Error::runtime("nvf.after: seconds, 0 or more"));
            }
            timer(lua, secs, None, None, f)
        })?,
    )?;
    nvf.set(
        "every",
        lua.create_function(move |lua, (secs, f): (f64, Function)| {
            if !secs.is_finite() || secs < EVERY_MIN {
                return Err(mlua::Error::runtime(format!("nvf.every: seconds, at least {EVERY_MIN}")));
            }
            timer(lua, secs, Some(secs), None, f)
        })?,
    )?;
    nvf.set(
        "at",
        lua.create_function(move |lua, (hour, f): (f32, Function)| {
            if !(0.0..24.0).contains(&hour) {
                return Err(mlua::Error::runtime("nvf.at: a game hour, 0 to 24"));
            }
            timer(lua, 0.0, None, Some(hour), f)
        })?,
    )?;
    nvf.set(
        "cancel",
        lua.create_function(|lua, id: u64| {
            let mut c = ctx(lua)?;
            let before = c.timers.len();
            c.timers.retain(|t| t.id != id);
            Ok(c.timers.len() != before)
        })?,
    )?;
    nvf.set(
        "log",
        lua.create_function(|lua, args: MultiValue| {
            let line = args.iter().map(show).collect::<Vec<_>>().join(" ");
            ctx(lua)?.log(false, line);
            Ok(())
        })?,
    )?;
    nvf.set(
        "warn",
        lua.create_function(|lua, args: MultiValue| {
            let line = args.iter().map(show).collect::<Vec<_>>().join(" ");
            ctx(lua)?.log(true, line);
            Ok(())
        })?,
    )?;
    let config = {
        let c = ctx(lua)?;
        lua.to_value(&c.config)?
    };
    nvf.set("config", config)?;
    nvf.set("package", ctx(lua)?.package.clone())?;
    // The package's own data, a file for each thing (the `quests` package's folders).
    nvf.set(
        "toml",
        lua.create_function(|lua, name: String| {
            let path = own_path(&ctx(lua)?.dir, "nvf.toml", &name)?.with_extension("toml");
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Value::Nil),
                Err(e) => return Err(mlua::Error::runtime(format!("{name}.toml: {e}"))),
            };
            let table: toml::Table = text.trim_start_matches('\u{feff}').parse().map_err(|e| mlua::Error::runtime(format!("{name}.toml: {e}")))?;
            lua.to_value(&table)
        })?,
    )?;
    nvf.set(
        "files",
        lua.create_function(|lua, (folder, ext): (String, Option<String>)| {
            let dir = own_path(&ctx(lua)?.dir, "nvf.files", &folder)?;
            let (mut out, mut skipped) = (Vec::new(), Vec::new());
            own_files(&dir, ext.as_deref().unwrap_or("toml"), FILES_DEPTH, "", &mut out, &mut skipped);
            for s in skipped {
                ctx(lua)?.log(true, format!("{folder}/{s} is passed over: a name of letters, digits, _ and - is read"));
            }
            Ok(out)
        })?,
    )?;

    // An exchange of several players' (`p:exchange`): a list of `{player = p, take =, give =,
    // ...}`, why, and who hears of it.
    nvf.set(
        "exchange",
        lua.create_function(|lua, (list, why, on): (Table, Option<String>, Option<Function>)| {
            let what = "nvf.exchange";
            let (mut shares, mut money, mut rows) = (Vec::new(), Vec::new(), Vec::new());
            for t in list.sequence_values::<Table>() {
                let t = t?;
                rows.extend(own_rows(lua, what, &t)?);
                if let Some(p) = t.get::<Option<AnyUserData>>("player")? {
                    let p = p.borrow::<PlayerRef>()?;
                    let (s, r) = share(lua, what, &p, &t)?;
                    shares.push(s);
                    rows.extend(r);
                    money.extend(account_part(lua, what, Some(p.id), &t)?);
                } else if let Some(name) = t.get::<Option<String>>("faction")? {
                    let n = caps_of(what, t.get("treasury")?)?;
                    if n != 0 {
                        need(lua, "bank")?;
                        money.push((Purse::Faction(name), n));
                    }
                } else {
                    let id = match t.get::<Value>("account")? {
                        Value::Nil => None,
                        v => Some(number_of(what, v)?),
                    };
                    money.extend(account_part(lua, what, id, &t)?);
                }
            }
            if shares.len() + money.len() + rows.len() == 0 || shares.len() + money.len() > SHARES_MAX {
                return Err(mlua::Error::runtime(format!("nvf.exchange: 1 to {SHARES_MAX} parts, {{player = p, ...}}, {{account = id, bank = caps}}, {{faction = name, treasury = caps}} or {{store = {{...}}}}")));
            }
            act_then(lua, Action::Exchange { shares, money, rows, why: why.unwrap_or_default() }, on)
        })?,
    )?;

    // Something kept for a character until it plays, then given as an exchange gives it:
    // items, caps, XP and perks, once. For one who plays it comes about a second later.
    nvf.set(
        "gift",
        lua.create_function(|lua, (who, t): (Value, Table)| {
            let what = "nvf.gift";
            let id = number_of(what, who)?;
            need(lua, "items")?;
            if !ctx(lua)?.acting {
                return Err(mlua::Error::runtime("a hook only answers: give in an event, a timer or a command"));
            }
            // Only what comes to a player: a share's own part, for nobody yet.
            let nobody = PlayerRef { session: 0, id, character: String::new(), name: String::new() };
            let part = lua.create_table()?;
            for k in ["give", "caps", "xp", "perks"] {
                part.set(k, t.get::<Value>(k)?)?;
            }
            let (s, _) = share(lua, what, &nobody, &part)?;
            if s.give.is_empty() && s.xp == 0 && s.perks.is_empty() {
                return Err(mlua::Error::runtime("nvf.gift: give, caps, xp or perks"));
            }
            let words = |k: &str| -> mlua::Result<String> { Ok(text(t.get::<Option<String>>(k)?.unwrap_or_default())) };
            let gift = Gift { give: s.give, xp: s.xp, perks: s.perks, note: words("note")?, why: words("why")? };
            let prefix = format!("{}{id}/", crate::GIFTS);
            let c = ctx(lua)?;
            if c.store.borrow().range(prefix.clone()..).take_while(|(k, _)| k.starts_with(&prefix)).count() >= crate::GIFTS_MAX {
                return Err(mlua::Error::runtime(format!("nvf.gift: {} at most wait for one character", crate::GIFTS_MAX)));
            }
            // In the order given, and never a key that a run before this one used.
            let key = format!("{prefix}{:015.0}-{}", c.clock.real * 1000.0, c.next_id());
            let json = serde_json::to_string(&gift).map_err(mlua::Error::external)?;
            c.store.borrow_mut().insert(key.clone(), json);
            c.dirty.borrow_mut().insert(key);
            Ok(())
        })?,
    )?;

    // nvf.characters: every character the server keeps, here or away.
    let characters = lua.create_table()?;
    characters.set(
        "get",
        lua.create_function(|lua, who: Value| {
            let v = view(lua);
            let id = match &who {
                Value::String(s) => {
                    let low = s.to_str()?.trim().to_lowercase();
                    let mut whole = v.characters.iter().filter(|(_, n)| n.to_lowercase() == low);
                    let mut starts = v.characters.iter().filter(|(_, n)| !low.is_empty() && n.to_lowercase().starts_with(&low));
                    match (whole.next(), starts.next(), starts.next()) {
                        (Some((id, _)), ..) => Some(*id),
                        (None, Some((id, _)), None) => Some(*id),
                        _ => None,
                    }
                }
                _ => Some(number_of("nvf.characters.get", who)?),
            };
            let Some((id, name)) = id.and_then(|id| Some((id, v.characters.get(&id)?))) else { return Ok(None) };
            let t = lua.create_table()?;
            t.set("id", id)?;
            t.set("name", name.clone())?;
            t.set("faction", v.factions.iter().find(|f| f.members.iter().any(|m| m.id == id)).map(|f| f.name.clone()))?;
            if let Some(p) = v.players.iter().find(|p| p.id == id) {
                t.set("player", player_of(lua, p)?)?;
            }
            Ok(Some(t))
        })?,
    )?;
    nvf.set("characters", characters)?;

    // nvf.bank: the accounts by character's number, here or away (the permission "bank").
    let bank = lua.create_table()?;
    bank.set(
        "balance",
        lua.create_function(|lua, who: Value| {
            need(lua, "bank")?;
            Ok(view(lua).balances.get(&number_of("nvf.bank.balance", who)?).copied().unwrap_or(0))
        })?,
    )?;
    bank.set(
        "add",
        lua.create_function(|lua, (who, caps, why, on): (Value, f64, Option<String>, Option<Function>)| {
            let what = "nvf.bank.add";
            let (id, n) = (number_of(what, who)?, caps_of(what, Some(caps))?);
            if n == 0 {
                return Err(mlua::Error::runtime("nvf.bank.add: caps, below 0 out of the account"));
            }
            act_then(lua, Action::Exchange { shares: Vec::new(), money: vec![(Purse::Account(id), n)], rows: Vec::new(), why: why.unwrap_or_default() }, on)
        })?,
    )?;
    bank.set(
        "transfer",
        lua.create_function(|lua, (from, to, caps, why, on): (Value, Value, f64, Option<String>, Option<Function>)| {
            let what = "nvf.bank.transfer";
            let (from, to, n) = (number_of(what, from)?, number_of(what, to)?, caps_of(what, Some(caps))?);
            if n <= 0 || from == to {
                return Err(mlua::Error::runtime("nvf.bank.transfer: caps above 0, from one account to another"));
            }
            act_then(lua, Action::Exchange { shares: Vec::new(), money: vec![(Purse::Account(from), -n), (Purse::Account(to), n)], rows: Vec::new(), why: why.unwrap_or_default() }, on)
        })?,
    )?;
    nvf.set("bank", bank)?;

    // nvf.factions: the players' factions.
    let factions = lua.create_table()?;
    factions.set("list", lua.create_function(|lua, ()| view(lua).factions.iter().map(|f| faction(lua, f)).collect::<mlua::Result<Vec<_>>>())?)?;
    factions.set("get", lua.create_function(|lua, name: String| view(lua).factions.iter().find(|f| f.name.eq_ignore_ascii_case(name.trim())).map(|f| faction(lua, f)).transpose())?)?;
    factions.set(
        "of",
        lua.create_function(|lua, who: Value| {
            let id = number_of("nvf.factions.of", who)?;
            view(lua).factions.iter().find(|f| f.members.iter().any(|m| m.id == id)).map(|f| faction(lua, f)).transpose()
        })?,
    )?;
    factions.set("tell", lua.create_function(|lua, (faction, t): (String, String)| act(lua, Action::FactionTell { faction, text: text(t) }))?)?;
    factions.set(
        "treasury",
        lua.create_function(|lua, (name, caps, why, on): (String, f64, Option<String>, Option<Function>)| {
            let n = caps_of("nvf.factions.treasury", Some(caps))?;
            if n == 0 {
                return Err(mlua::Error::runtime("nvf.factions.treasury: caps, below 0 out of the treasury"));
            }
            act_then(lua, Action::Exchange { shares: Vec::new(), money: vec![(Purse::Faction(name), n)], rows: Vec::new(), why: why.unwrap_or_default() }, on)
        })?,
    )?;
    nvf.set("factions", factions)?;

    // nvf.captures: the points the factions capture.
    let captures = lua.create_table()?;
    captures.set(
        "list",
        lua.create_function(|lua, ()| {
            view(lua)
                .points
                .iter()
                .map(|p| {
                    let t = lua.create_table()?;
                    t.set("id", p.id.clone())?;
                    t.set("name", p.title.clone())?;
                    t.set("owner", p.owner.clone())?;
                    t.set("capturing", p.capturing.clone())?;
                    Ok(t)
                })
                .collect::<mlua::Result<Vec<_>>>()
        })?,
    )?;
    nvf.set("captures", captures)?;

    // nvf.zones: areas of the package's own; it hears `zone_enter` and `zone_leave`.
    let zones = lua.create_table()?;
    zones.set(
        "add",
        lua.create_function(|lua, (id, at): (String, Value)| {
            let what = "nvf.zones.add";
            let id = key_part(what, &id)?;
            let at = match at {
                Value::String(s) if !s.to_str()?.trim().is_empty() => ZoneAt::Named(s.to_str()?.trim().to_string()),
                Value::Table(t) => {
                    let radius: f64 = t.get::<Option<f64>>("radius")?.unwrap_or(0.0);
                    let Target::Spot { cell, pos, .. } = target(Value::Table(t))? else { return Err(mlua::Error::runtime("nvf.zones.add: a spot")) };
                    if !(1.0..=1.0e6).contains(&radius) {
                        return Err(mlua::Error::runtime("nvf.zones.add: a spot's radius, 1 to 1000000 game units"));
                    }
                    ZoneAt::Sphere { cell, pos, radius: radius as f32 }
                }
                _ => return Err(mlua::Error::runtime("nvf.zones.add: \"cell:<Editor ID>\", \"<reference> [radius]\", \"point:<id> [radius]\" or {cell =, x =, y =, z =, radius =}")),
            };
            let mut c = ctx(lua)?;
            if c.zones.len() >= crate::ZONES_MAX && !c.zones.contains_key(&id) {
                return Err(mlua::Error::runtime(format!("nvf.zones.add: {} zones at most", crate::ZONES_MAX)));
            }
            c.zones.insert(id, at);
            Ok(())
        })?,
    )?;
    zones.set("remove", lua.create_function(|lua, id: String| Ok(ctx(lua)?.zones.remove(&key_part("nvf.zones.remove", &id)?).is_some()))?)?;
    zones.set(
        "players",
        lua.create_function(|lua, id: String| {
            let key = (ctx(lua)?.package.clone(), key_part("nvf.zones.players", &id)?);
            let v = view(lua);
            // nil until the server has found the zone.
            v.zones.get(&key).map(|z| z.iter().filter_map(|s| v.player(*s)).map(|p| player_of(lua, p)).collect::<mlua::Result<Vec<_>>>()).transpose()
        })?,
    )?;
    nvf.set("zones", zones)?;

    // nvf.players
    let players = lua.create_table()?;
    players.set(
        "all",
        lua.create_function(|lua, ()| {
            let v = view(lua);
            let t = lua.create_table()?;
            for (i, p) in v.players.iter().enumerate() {
                t.set(i + 1, player_of(lua, p)?)?;
            }
            Ok(t)
        })?,
    )?;
    players.set("count", lua.create_function(|lua, ()| Ok(view(lua).players.len()))?)?;
    players.set("max", lua.create_function(|lua, ()| Ok(view(lua).max_players))?)?;
    players.set(
        "get",
        lua.create_function(|lua, name: String| {
            let v = view(lua);
            let low = name.to_lowercase();
            if let Some(p) = v.players.iter().find(|p| p.name.to_lowercase() == low) {
                return Ok(Some(player_of(lua, p)?));
            }
            let starts: Vec<&PlayerView> = v.players.iter().filter(|p| p.name.to_lowercase().starts_with(&low)).collect();
            match starts.as_slice() {
                [p] => Ok(Some(player_of(lua, p)?)),
                _ => Ok(None),
            }
        })?,
    )?;
    players.set(
        "by_character",
        lua.create_function(|lua, id: String| {
            let v = view(lua);
            v.players.iter().find(|p| p.character == id).map(|p| player_of(lua, p)).transpose()
        })?,
    )?;
    nvf.set("players", players)?;

    // nvf.world
    let world = lua.create_table()?;
    // A terminal of the world whose use the package hears (`activate`) in place of its own
    // screen: by Editor ID or hex id.
    world.set(
        "terminal",
        lua.create_function(|lua, reference: Value| {
            let r = match reference {
                Value::String(s) => s.to_str()?.trim().to_string(),
                Value::Integer(n) => format!("{n:08X}"),
                _ => return Err(mlua::Error::runtime("nvf.world.terminal: a reference's Editor ID")),
            };
            if r.is_empty() || r.len() > 64 {
                return Err(mlua::Error::runtime("nvf.world.terminal: a reference's Editor ID"));
            }
            let mut c = ctx(lua)?;
            if c.terminals.len() >= 32 && !c.terminals.contains(&r) {
                return Err(mlua::Error::runtime("nvf.world.terminal: 32 terminals at most"));
            }
            c.terminals.insert(r);
            Ok(())
        })?,
    )?;
    // A thing of the world whose use by hand the package hears (`use`), beside what it does
    // on its own: by Editor ID, hex id or `Plugin.esm:HEX`. The package's own tagged spawns
    // need no naming.
    world.set(
        "use",
        lua.create_function(|lua, name: String| {
            let r = name.trim().to_lowercase();
            if r.is_empty() || r.len() > 128 {
                return Err(mlua::Error::runtime("nvf.world.use: a placed reference's Editor ID, or its plugin and number"));
            }
            let mut c = ctx(lua)?;
            if c.uses.len() >= USES_MAX && !c.uses.contains(&r) {
                return Err(mlua::Error::runtime(format!("nvf.world.use: {USES_MAX} things at most")));
            }
            c.uses.insert(r);
            Ok(())
        })?,
    )?;
    // Whether the server's data have an item of this Editor ID: nil while the server has not
    // said which it has. One an author made in the editor is there from the server's next
    // start on (online-server.md §26.310).
    world.set(
        "has_item",
        lua.create_function(|lua, edid: String| {
            let v = view(lua);
            Ok((!v.items.is_empty()).then(|| v.items.contains(&edid.trim().to_lowercase())))
        })?,
    )?;
    world.set(
        "spawn",
        lua.create_function(|lua, (form, count, at, tag): (String, Option<u32>, Value, Option<String>)| {
            let count = count.unwrap_or(1).clamp(1, 50);
            let tag = tag.map(|t| spawn_tag("nvf.world.spawn", &t)).transpose()?;
            act(lua, Action::Spawn { form, count, at: target(at)?, tag })
        })?,
    )?;
    world.set("despawn", lua.create_function(|lua, tag: String| act(lua, Action::Despawn { tag: spawn_tag("nvf.world.despawn", &tag)? }))?)?;
    world.set(
        "manner",
        lua.create_function(|lua, (tag, t): (String, Table)| act(lua, Action::Manner { tag: spawn_tag("nvf.world.manner", &tag)?, manner: manner(&t)? }))?,
    )?;
    world.set(
        "stock",
        lua.create_function(|lua, (tag, preset, minutes, fresh): (String, String, Option<f64>, Option<bool>)| {
            let (tag, preset, minutes) = (spawn_tag("nvf.world.stock", &tag)?, preset.trim().to_string(), minutes.unwrap_or(0.0));
            if preset.is_empty() || preset.len() > 200 || !(0.0..=525_600.0).contains(&minutes) {
                return Err(mlua::Error::runtime("nvf.world.stock: a tag, a loot preset's name and minutes from 0 to a year"));
            }
            act(lua, Action::Stock { tag, preset, minutes: minutes as u32, fresh: fresh.unwrap_or(false) })
        })?,
    )?;
    // How many of a tag's spawns live: nil for a tag that holds none (never spawned, taken
    // away, or spawned so lately that the server has not counted them yet).
    world.set(
        "alive",
        lua.create_function(|lua, tag: String| {
            let tag = spawn_tag("nvf.world.alive", &tag)?;
            let c = ctx(lua)?;
            if !c.store.borrow().contains_key(&format!("{}{tag}", crate::SPAWNS)) {
                return Ok(None);
            }
            Ok(c.view.tagged.get(&(c.package.clone(), tag)).copied())
        })?,
    )?;
    // A placed reference as it stands now: nil until the server has looked it up (about a
    // second after it is first asked for), false for a name that is no placed reference.
    world.set(
        "where",
        lua.create_function(|lua, r: String| {
            let r = watch(lua, "nvf.world.where", &r)?;
            let v = view(lua);
            Ok(match v.refs.get(&r) {
                None => Value::Nil,
                Some(None) => Value::Boolean(false),
                Some(Some(w)) => {
                    let t = lua.create_table()?;
                    t.set("name", w.name.clone())?;
                    t.set("cell", w.cell.clone())?;
                    t.set("cell_name", w.cell_name.clone())?;
                    t.set("interior", w.interior)?;
                    t.set("there", w.there)?;
                    let pos = lua.create_table()?;
                    for (k, x) in ["x", "y", "z"].iter().zip(w.pos) {
                        pos.set(*k, x)?;
                    }
                    t.set("pos", pos)?;
                    Value::Table(t)
                }
            })
        })?,
    )?;
    // How far one placed reference is from another as the crow flies: to the load door that
    // starts the way there when it is in another place. nil until looked up; false when no
    // way leads there (or a name is no placed reference).
    world.set(
        "way",
        lua.create_function(|lua, (from, to): (String, String)| {
            let key = (watch(lua, "nvf.world.way", &from)?, watch(lua, "nvf.world.way", &to)?);
            let found = view(lua).ways.get(&key).copied();
            ctx(lua)?.ways.insert(key);
            Ok(match found {
                None => Value::Nil,
                Some(None) => Value::Boolean(false),
                Some(Some(d)) => Value::Number(f64::from(d)),
            })
        })?,
    )?;
    world.set(
        "fill",
        lua.create_function(|lua, (containers, preset, cell): (String, String, Option<String>)| {
            let (containers, preset) = (containers.trim().to_string(), preset.trim().to_string());
            let cell = cell.map(|c| c.trim().to_string());
            if cell.as_ref().is_some_and(|c| c.is_empty() || c.len() > 64) {
                return Err(mlua::Error::runtime("nvf.world.fill: a cell's or a worldspace's Editor ID"));
            }
            // A short beginning would name half the world's containers; in one cell any does.
            let least = if cell.is_some() { 0 } else { 6 };
            if !(least..=64).contains(&containers.len()) || preset.is_empty() || preset.len() > 64 {
                return Err(mlua::Error::runtime("nvf.world.fill: the beginning of the containers' Editor IDs (6 letters at least, or a cell) and a loot preset's name"));
            }
            act(lua, Action::Fill { containers, preset, cell })
        })?,
    )?;
    world.set(
        "reset_cell",
        lua.create_function(|lua, cell: String| {
            if cell.trim().is_empty() || cell.len() > 64 {
                return Err(mlua::Error::runtime("nvf.world.reset_cell: a cell's or a worldspace's Editor ID"));
            }
            act(lua, Action::ResetCell { cell: cell.trim().to_string() })
        })?,
    )?;
    world.set("lock", lua.create_function(|lua, (r, level): (String, Option<u32>)| act(lua, Action::Lock { reference: r, level: level.unwrap_or(0).min(100) }))?)?;
    world.set("unlock", lua.create_function(|lua, r: String| act(lua, Action::Unlock { reference: r }))?)?;
    world.set("respawn", lua.create_function(|lua, r: String| act(lua, Action::Respawn { reference: r }))?)?;
    world.set(
        "run",
        lua.create_function(|lua, (line, on): (String, Option<AnyUserData>)| {
            let on = on.map(|u| u.borrow::<PlayerRef>().map(|p| p.session)).transpose()?;
            act(lua, Action::Run { line, on })
        })?,
    )?;
    world.set("hour", lua.create_function(|lua, ()| Ok(view(lua).game_hour))?)?;
    world.set("days", lua.create_function(|lua, ()| Ok(view(lua).game_days))?)?;
    nvf.set("world", world)?;

    // nvf.chat
    let chat = lua.create_table()?;
    chat.set(
        "broadcast",
        lua.create_function(|lua, (t, from): (String, Option<String>)| act(lua, Action::Broadcast { from: from.unwrap_or_else(|| "Server".into()), text: text(t) }))?,
    )?;
    chat.set("notify_all", lua.create_function(|lua, t: String| act(lua, Action::NotifyAll { text: text(t) }))?)?;
    chat.set("admins", lua.create_function(|lua, t: String| act(lua, Action::AdminNotice { text: text(t) }))?)?;
    nvf.set("chat", chat)?;

    // nvf.events
    let events = lua.create_table()?;
    events.set("open", lua.create_function(|lua, name: String| act(lua, Action::EventOpen { name }))?)?;
    events.set("close", lua.create_function(|lua, name: String| act(lua, Action::EventClose { name }))?)?;
    events.set(
        "list",
        lua.create_function(|lua, ()| {
            let t = lua.create_table()?;
            for e in &view(lua).events {
                t.set(e.name.clone(), e.open)?;
            }
            Ok(t)
        })?,
    )?;
    // An event's status (`never`, `running`, `passed`, `finished`; nil: no such event) and
    // how many times it has run to its end.
    events.set("status", lua.create_function(|lua, name: String| Ok(view(lua).events.iter().find(|e| e.name.eq_ignore_ascii_case(&name)).map(|e| e.status)))?)?;
    events.set("count", lua.create_function(|lua, name: String| Ok(view(lua).events.iter().find(|e| e.name.eq_ignore_ascii_case(&name)).map(|e| e.count)))?)?;
    nvf.set("events", events)?;

    // nvf.store
    let store = lua.create_table()?;
    store.set(
        "get",
        lua.create_function(|lua, key: String| if key.starts_with(crate::VARS_MARK) { Ok(Value::Nil) } else { store_get(lua, &key) })?,
    )?;
    store.set(
        "set",
        lua.create_function(|lua, (key, v): (String, Value)| {
            if key.is_empty() || key.len() > STORE_KEY_MAX || key.starts_with(crate::VARS_MARK) {
                return Err(mlua::Error::runtime(format!("nvf.store.set: a key of 1 to {STORE_KEY_MAX} bytes")));
            }
            store_set(lua, "nvf.store.set", key, v)
        })?,
    )?;
    store.set(
        "keys",
        lua.create_function(|lua, prefix: Option<String>| {
            let keys: Vec<String> = ctx(lua)?.store.borrow().keys().filter(|k| !k.starts_with(crate::VARS_MARK) && prefix.as_ref().is_none_or(|p| k.starts_with(p.as_str()))).cloned().collect();
            lua.create_sequence_from(keys)
        })?,
    )?;
    nvf.set("store", store)?;

    // The server's own kept timers (`nvf.timer("name", seconds, data)`; a player's:
    // `p:timer`): the package hears `timer(nil, name, data)`.
    nvf.set("timer", lua.create_function(|lua, (name, seconds, data): (String, Option<f64>, Value)| kept_timer(lua, "nvf.timer", "-", &name, seconds, data))?)?;
    nvf.set("timer_left", lua.create_function(|lua, name: String| kept_timer_left(lua, "nvf.timer_left", "-", &name))?)?;

    // nvf.time
    let time = lua.create_table()?;
    time.set("real", lua.create_function(|lua, ()| Ok(ctx(lua)?.clock.real))?)?;
    time.set("uptime", lua.create_function(|lua, ()| Ok(ctx(lua)?.clock.uptime))?)?;
    time.set("frame", lua.create_function(|lua, ()| Ok(ctx(lua)?.clock.frame))?)?;
    time.set("game_hour", lua.create_function(|lua, ()| Ok(view(lua).game_hour))?)?;
    time.set("game_days", lua.create_function(|lua, ()| Ok(view(lua).game_days))?)?;
    nvf.set("time", time)?;

    // nvf.quests
    let quests = lua.create_table()?;
    quests.set(
        "rule",
        lua.create_function(|lua, (quest, opts): (String, Option<Table>)| {
            need(lua, "quests")?;
            let mut r = QuestRule { quest: quest.clone(), per_player: true, ..Default::default() };
            if let Some(o) = opts {
                r.cooldown = o.get::<Option<f64>>("cooldown")?.filter(|c| c.is_finite() && *c > 0.0);
                r.per_player = match o.get::<Option<String>>("per")?.as_deref() {
                    None | Some("player") => true,
                    Some("server") => false,
                    Some(other) => return Err(mlua::Error::runtime(format!("nvf.quests.rule: per = \"player\" or \"server\", not {other:?}"))),
                };
                r.min_players = o.get::<Option<u32>>("min_players")?.unwrap_or(0);
                r.message = o.get::<Option<String>>("message")?;
            }
            let mut c = ctx(lua)?;
            r.package = c.package.clone();
            c.rules.retain(|q| !q.quest.eq_ignore_ascii_case(&quest));
            c.rules.push(r);
            Ok(())
        })?,
    )?;
    quests.set("start", lua.create_function(|lua, quest: String| act(lua, Action::QuestStart { quest }))?)?;
    quests.set("stage", lua.create_function(|lua, (quest, stage): (String, u32)| act(lua, Action::QuestStage { quest, stage }))?)?;
    quests.set(
        "participant",
        lua.create_function(|lua, (quest, p): (String, AnyUserData)| {
            let session = p.borrow::<PlayerRef>()?.session;
            act(lua, Action::QuestParticipant { quest, session })
        })?,
    )?;
    nvf.set("quests", quests)?;

    // nvf.dialogue: a topic of the server's plugin, by Editor ID, asks a script whether a
    // player is offered it and tells a script it was chosen (online-server.md §26.203).
    let dialogue = lua.create_table()?;
    dialogue.set(
        "gate",
        lua.create_function(|lua, (topic, f): (String, Function)| {
            need(lua, "quests")?;
            let t = topic_name("nvf.dialogue.gate", &topic)?;
            let mut c = ctx(lua)?;
            if c.gates.len() >= TOPICS_MAX && !c.gates.contains_key(&t) {
                return Err(mlua::Error::runtime(format!("nvf.dialogue.gate: {TOPICS_MAX} topics at most")));
            }
            c.gates.insert(t, f);
            Ok(())
        })?,
    )?;
    dialogue.set(
        "on",
        lua.create_function(|lua, (topic, f): (String, Function)| {
            let t = topic_name("nvf.dialogue.on", &topic)?;
            let mut c = ctx(lua)?;
            if c.topics.len() >= TOPICS_MAX && !c.topics.contains_key(&t) {
                return Err(mlua::Error::runtime(format!("nvf.dialogue.on: {TOPICS_MAX} topics at most")));
            }
            c.topics.entry(t).or_default().push(f);
            Ok(())
        })?,
    )?;
    nvf.set("dialogue", dialogue)?;

    g.raw_set("nvf", nvf)?;
    Ok(())
}
