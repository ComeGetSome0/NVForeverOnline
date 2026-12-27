//! Merchants' presets (private fork, docs/design/online-server.md §26.35): what each
//! merchant sells, the caps it holds, how often it restocks and its prices, set by the
//! server's operator (owner, 2026-12-06: "trade presets for the merchants").
//!
//! The file (server.toml's `vendors`, `--vendors <file>`; the template
//! `tools/online/server/economy/vendors.toml`), TOML, one `[name]` table a rule:
//!
//! - `merchant`: who the rule is for: a placed merchant (an Editor ID, a load-order FormID
//!   or `plugin.esp:<FormID>`), an NPC or creature base (every placed merchant of it), or
//!   the merchant container itself; several as a list. The block `[default]`
//!   names none: it is for every merchant no other rule names.
//! - `goods`: loot presets (the loot file, §26.33) rolled into the merchant's container at
//!   each restock, a list. `keep`: `yes` (the default) puts them beside the
//!   game's own goods (the container rolled anew from its base), `no` makes them the only
//!   goods.
//! - `caps`: the caps the merchant holds after each restock (a number or `a-b`); none: as
//!   the game gives them.
//! - `restock`: real minutes from one restock to the next (0, the default: the game's own
//!   twice a game week, `fnv_sim::world::is_merchant_restock_day`). A merchant the server
//!   restocks on its own clock is no longer restocked by the game's (its container's
//!   Respawns flag is taken off on the server), so a restock is always seen by every player
//!   and kept in the database.
//! - `buy`, `sell`: multipliers on the game's prices (by the player's Barter skill, the
//!   game's settings): what the player pays and what it is paid (1: as the game has them).
//!   Selling never fetches more than buying costs (`online::trade`).
//! - `present`: `yes` puts a merchant that starts disabled in the world (§26.237): the game's
//!   scripts bring it with a quest or a scene the server does not run. `no` (the default) leaves
//!   it to them. Looked at once a minute, so one a script takes away comes back.
//!
//! The next restock of each merchant is kept in the database by the wall clock
//! ([`META_NEXT`], §26.230): a server stopped and started again restocks when it was due, at
//! once when that passed while it was off, never later than `restock` minutes from its start.
//!
//! **Read again** (`rules`, §26.278): a merchant whose rule is the same keeps its next restock;
//! one whose rule is new or changed starts under it as at the server's start. A preset that
//! changed is what the next restock rolls.
//!
//! A rule that has `goods` or `caps` restocks once when the server starts, so its goods
//! are there from the first barter. A merchant named by two rules takes the first.
//! Commands: `vendors` (each rule, the merchants it found, the next restock), `restock
//! <name>|all` (now). Random source: the server's own. Log: `vendor: ...`.

use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// The database's meta: each merchant's next restock, `merchant=unix seconds` by commas.
const META_NEXT: &str = "vendor-restocks";

/// The next restocks the database kept, by merchant.
static KEPT_NEXT: Mutex<BTreeMap<u32, u64>> = Mutex::new(BTreeMap::new());

/// Read the next restocks (`characters`, as it opens the database); how many.
pub(in crate::online) fn load(s: &nvf_store::Store) -> Result<usize, nvf_store::Error> {
    let next = s.meta(META_NEXT)?.map(|v| parse_next(&v)).unwrap_or_default();
    let n = next.len();
    *KEPT_NEXT.lock().unwrap_or_else(|e| e.into_inner()) = next;
    Ok(n)
}

/// [`META_NEXT`]'s value read; an entry that is none is left out.
fn parse_next(v: &str) -> BTreeMap<u32, u64> {
    v.split(',').filter_map(|e| e.split_once('=')).filter_map(|(m, t)| Some((u32::from_str_radix(m.trim(), 16).ok()?, t.trim().parse().ok()?))).collect()
}

/// [`META_NEXT`]'s value of `kept`, the server's clock at `clock` and the wall's at `unix`.
fn next_text(kept: &[Kept], clock: f64, unix: u64) -> String {
    let at = |t: f64| unix.saturating_add((t - clock).max(0.0).round() as u64);
    kept.iter().filter_map(|k| Some(format!("{:08X}={}", k.merchant.0, at(k.next?)))).collect::<Vec<_>>().join(",")
}

/// A merchant's first restock on the server's clock (seconds): `kept` (unix seconds, from
/// the database) as it was due, at most `every` seconds away; none kept, `every` from now.
fn first_restock(clock: f64, unix: u64, every: f64, kept: Option<u64>) -> f64 {
    clock + kept.map_or(every, |t| (t.saturating_sub(unix) as f64).min(every))
}

/// The wall clock, unix seconds.
fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Seconds between the rounds.
const EVERY: f32 = 1.0;
/// Seconds between looks at the merchants that are to be present.
const LOOK_EVERY: f64 = 60.0;

/// One rule of the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub name: String,
    pub merchants: Vec<String>,
    pub goods: Vec<String>,
    pub keep: bool,
    pub caps: Option<super::loot::Span>,
    /// Real minutes; 0: the game's own restock.
    pub restock: f32,
    pub buy: f32,
    pub sell: f32,
    /// A merchant that starts disabled stands in the world.
    pub present: bool,
}

impl Rule {
    fn new(name: &str) -> Rule {
        Rule { name: name.to_string(), merchants: Vec::new(), goods: Vec::new(), keep: true, caps: None, restock: 0.0, buy: 1.0, sell: 1.0, present: false }
    }

    /// The `[default]` block: for every merchant no other rule names.
    fn is_default(&self) -> bool {
        self.name.eq_ignore_ascii_case("default")
    }

    /// Whether it changes the goods or caps (and so restocks at the server's start).
    fn fills(&self) -> bool {
        !self.goods.is_empty() || self.caps.is_some()
    }
}

fn list(v: &str) -> Vec<String> {
    v.split(',').map(str::trim).filter(|w| !w.is_empty()).map(str::to_string).collect()
}

fn yes_or_no(key: &str, v: &str) -> Result<bool, String> {
    match v.to_ascii_lowercase().as_str() {
        "yes" | "on" | "true" | "1" => Ok(true),
        "no" | "off" | "false" | "0" => Ok(false),
        _ => Err(format!("{key} is yes or no, not {v:?}")),
    }
}

fn mult(v: &str) -> Result<f32, String> {
    v.parse::<f32>().ok().filter(|m| m.is_finite() && (0.0..=100.0).contains(m)).ok_or_else(|| format!("not a multiplier (0 to 100): {v:?}"))
}

/// The vendors file read (module notes, TOML), its goods among `presets`; an error names its
/// rule and key.
pub fn parse(text: &str, presets: &[super::loot::Preset]) -> Result<Vec<Rule>, String> {
    let mut rules: Vec<Rule> = Vec::new();
    for s in crate::server_config::read_toml(text)? {
        let name = s.name.trim();
        if name.is_empty() {
            return Err("a key before the first [rule]".into());
        }
        if name.contains(char::is_whitespace) || rules.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
            return Err(format!("a rule needs a name of its own, one word: [{name}]"));
        }
        let mut r = Rule::new(name);
        for (key, val) in &s.keys {
            let at = |e: String| format!("[{name}] {key}: {e}");
            match key.as_str() {
                "merchant" | "merchants" => r.merchants.extend(val.items(|v| Ok(list(v))).map_err(at)?),
                "goods" => r.goods.extend(val.items(|v| Ok(list(v))).map_err(at)?),
                _ => {
                    let value = val.one(key).map_err(at)?.trim();
                    match key.as_str() {
                        "keep" => r.keep = yes_or_no(key, value).map_err(at)?,
                        "present" => r.present = yes_or_no(key, value).map_err(at)?,
                        "caps" => r.caps = if value.is_empty() { None } else { Some(super::loot::Span::parse(value).ok_or_else(|| at(format!("caps is a number or a-b, not {value:?}")))?) },
                        "restock" => r.restock = value.parse::<f32>().ok().filter(|m| m.is_finite() && (*m == 0.0 || (0.5..=60.0 * 24.0 * 30.0).contains(m))).ok_or_else(|| at(format!("restock is real minutes (0: the game's own, else 0.5 or more), not {value:?}")))?,
                        "buy" => r.buy = mult(value).map_err(at)?,
                        "sell" => r.sell = mult(value).map_err(at)?,
                        _ => return Err(format!("[{name}]: unknown key {key:?}")),
                    }
                }
            }
        }
        rules.push(r);
    }
    for r in &rules {
        if r.is_default() && !r.merchants.is_empty() {
            return Err("[default] is for every merchant no other rule names: it names none".into());
        }
        if !r.is_default() && r.merchants.is_empty() {
            return Err(format!("[{}]: no merchant", r.name));
        }
        if let Some(g) = r.goods.iter().find(|g| super::loot::find(presets, g).is_none()) {
            return Err(format!("[{}]: goods preset {g:?} is not in the loot file (server.toml's loot)", r.name));
        }
    }
    Ok(rules)
}

static RULES: super::rules::Live<Rule> = super::rules::Live::new();

/// Read the vendors file (main, at start, after the loot file). No file: no rules.
pub fn set_file(path: Option<&std::path::Path>) -> Result<usize, String> {
    let rules = match path {
        Some(p) => {
            // A file of the builds before online stage 9 is converted first (§26.58).
            let p = &crate::config_migration::data_file(p, crate::config_migration::Kind::Vendors)?;
            parse(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?, super::loot::presets()).map_err(|e| format!("{}: {e}", p.display()))?
        }
        None => Vec::new(),
    };
    let n = rules.len();
    RULES.put(rules);
    Ok(n)
}

/// Each merchant's rule (an index into the rules), once the world is there.
static BY_MERCHANT: Mutex<BTreeMap<u32, usize>> = Mutex::new(BTreeMap::new());
/// What the operator asked for (`restock <name>|all`), taken by the next round.
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Each rule in words, for `vendors`.
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The price multipliers for barter with `merchant` (a placed reference), `[buy, sell]`:
/// its rule's, else `[default]`'s, else 1.
pub fn mults(merchant: u32) -> [f32; 2] {
    let rules = RULES.get();
    let i = BY_MERCHANT.lock().ok().and_then(|m| m.get(&merchant).copied());
    match i.and_then(|i| rules.get(i)).or_else(|| rules.iter().find(|r| r.is_default())) {
        Some(r) => [r.buy, r.sell],
        None => [1.0, 1.0],
    }
}

/// `restock <name>|all` (admin).
pub(in crate::online) fn ask(name: &str) -> Result<String, String> {
    let rules = Some(RULES.get()).filter(|r| !r.is_empty()).ok_or("no vendors file (server.toml's vendors names none)")?;
    if !name.eq_ignore_ascii_case("all") && !rules.iter().any(|r| r.name.eq_ignore_ascii_case(name)) {
        return Err(format!("no rule {name:?} (vendors lists them)"));
    }
    ASKED.lock().map_err(|_| "busy")?.push(name.to_string());
    Ok(format!("restock {name}: at the next round"))
}

/// `vendors` (admin).
pub(in crate::online) fn shown() -> Vec<String> {
    let s = SHOWN.lock().map(|s| s.clone()).unwrap_or_default();
    if s.is_empty() {
        let n = RULES.get().len();
        return vec![if n == 0 { "no vendors file (server.toml's vendors names none): the game's prices and restocks".into() } else { format!("{n} vendor rules, not started yet (the world loads)") }];
    }
    s
}

/// One merchant the server keeps: its goods' container and its next restock (seconds of
/// the server's clock; `None`: the game's own).
#[derive(Clone, Debug)]
struct Kept {
    merchant: FormId,
    stock: FormId,
    rule: usize,
    next: Option<f64>,
}

/// The server's merchants (module notes).
#[derive(Resource, Default)]
pub struct Vendors {
    last: f32,
    kept: Option<Vec<Kept>>,
    /// When the merchants that are to be present are looked at next (the server's clock).
    look: f64,
    rng: Option<super::loot::Rng>,
    /// Which reading of the file `kept` is of, and its rules.
    turn: u32,
    rules: &'static [Rule],
    /// The containers whose Respawns flag was taken off, and whether they had it.
    flags: BTreeMap<FormId, bool>,
}

/// The server, each second (module notes): merchants found once the world is there, then
/// restocked on their clocks.
pub(in crate::online) fn vendors_server(time: Res<Time>, mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, mut st: ResMut<Vendors>, mut sim: Option<ResMut<nvf_play::sim::SimState>>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let chars = &mut *chars;
    let now = time.elapsed_secs();
    if now - st.last < EVERY {
        return;
    }
    st.last = now;
    if !online_state.link.as_ref().is_some_and(|l| l.is_host()) {
        return;
    }
    // After the containers the database keeps are on the world: a restock is not undone.
    if !online_state.stash.kept_put() {
        return;
    }
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let online_state = &mut *online_state;
    let st = &mut *st;
    let clock = f64::from(now);
    let turn = RULES.turn();
    // Under which rule each merchant was, and when it is due, where the file is read again.
    let mut were: Vec<(FormId, &'static Rule, Option<f64>)> = Vec::new();
    if st.turn != turn {
        were = st.kept.take().into_iter().flatten().map(|k| (k.merchant, &st.rules[k.rule], k.next)).collect();
        (st.turn, st.rules) = (turn, RULES.get());
        for (b, had) in std::mem::take(&mut st.flags) {
            sim.world.set_container_respawns(b, had);
        }
        if st.rules.is_empty() {
            if let (Ok(mut b), Ok(mut s)) = (BY_MERCHANT.lock(), SHOWN.lock()) {
                b.clear();
                s.clear();
            }
        }
    }
    let rules = st.rules;
    if rules.is_empty() {
        return;
    }
    let mut found = false;
    if st.kept.is_none() {
        let flags = &mut st.flags;
        let mut kept = nvf_play::script::with_world(rt, sim, |rt| find(&mut rt.game, rules, clock, flags));
        for k in &mut kept {
            if let Some((.., next)) = were.iter().find(|(m, r, _)| *m == k.merchant && **r == rules[k.rule]) {
                k.next = *next;
            }
        }
        info!("vendor: {} merchants under the vendors file's {} rules", kept.len(), rules.len());
        st.kept = Some(kept);
        found = true;
    }
    let asked: Vec<String> = ASKED.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default();
    let rng = st.rng.get_or_insert_with(super::loot::Rng::new);
    let Some(kept) = st.kept.as_mut() else { return };
    if found || clock >= st.look {
        st.look = clock + LOOK_EVERY;
        for m in kept.iter().filter(|k| rules[k.rule].present).map(|k| k.merchant) {
            if nvf_play::script::with_world(rt, sim, |rt| rt.game.bring_merchant(m)) {
                info!("vendor: {} was not in the world (disabled): put there", sim.ref_name(None, m.0).unwrap_or("?"));
            }
        }
    }
    let mut done = 0;
    for k in kept.iter_mut() {
        let rule = &rules[k.rule];
        let now_asked = asked.iter().any(|a| a.eq_ignore_ascii_case("all") || a.eq_ignore_ascii_case(&rule.name));
        let due = k.next.is_some_and(|t| clock >= t);
        if !(due || now_asked) {
            continue;
        }
        let line = nvf_play::script::with_world(rt, sim, |rt| restock(&mut rt.game, k, rule, rng));
        info!("vendor: {} restocked ({}): {line}", sim.ref_name(None, k.merchant.0).unwrap_or("?"), rule.name);
        online_state.stash.restocked(k.stock.0);
        // Made by the game's rules (a container rolled anew, presets, caps): kept as one
        // operation, the container's rows as they are now and its line (§26.45).
        {
            use super::ops::{Command, Holder, Live};
            let mut live = Live { world: &mut sim.world, kept: &mut chars.characters, actors: Default::default() };
            let detail = format!("{:#010X} ({}): {line}", k.merchant.0, rule.name);
            persist.ops.keep(&mut live, Command::new("restock", "server", detail, fnv_game::online::ops::Plan::new()).rows_of(Holder::Container(k.stock)));
        }
        if rule.restock > 0.0 {
            k.next = Some(clock + f64::from(rule.restock) * 60.0);
        }
        done += 1;
    }
    if done > 0 || found {
        if let Some(store) = chars.characters.store() {
            store.set_meta(META_NEXT, next_text(kept, clock, unix_now()));
        }
    }
    if done > 0 || st.last as i64 % 30 == 0 {
        let mut lines = Vec::new();
        for (i, r) in rules.iter().enumerate() {
            let mine: Vec<&Kept> = kept.iter().filter(|k| k.rule == i).collect();
            let next = mine.iter().filter_map(|k| k.next).reduce(f64::min);
            let when = match next {
                Some(t) => format!("next restock in {:.1} min", ((t - clock) / 60.0).max(0.0)),
                None => "the game's own restocks".into(),
            };
            lines.push(format!(
                "[{}]: {} merchants, goods {}{}, caps {}, buy x{}, sell x{}; {when}",
                r.name,
                mine.len(),
                if r.goods.is_empty() { "the game's".into() } else { r.goods.join(", ") },
                if r.goods.is_empty() || !r.keep { "" } else { " beside the game's" },
                r.caps.map_or("the game's".into(), |c| if c.0 == c.1 { c.0.to_string() } else { format!("{}-{}", c.0, c.1) }),
                r.buy,
                r.sell
            ));
        }
        if let Ok(mut s) = SHOWN.lock() {
            *s = lines;
        }
    }
}

/// Every merchant of the load order (a placed actor naming a merchant container) under its
/// rule (module notes), the game's restock taken off those the server restocks.
fn find(game: &mut fnv_game::Game<'_>, rules: &[Rule], clock: f64, flags: &mut BTreeMap<FormId, bool>) -> Vec<Kept> {
    // Each rule's forms.
    let mut named: Vec<(FormId, usize)> = Vec::new();
    for (i, r) in rules.iter().enumerate() {
        for m in &r.merchants {
            match super::events::form(game, m) {
                Ok(f) => named.push((f, i)),
                Err(e) => error!("vendor: [{}]: merchant {m:?}: {e}; left out", r.name),
            }
        }
    }
    let default = rules.iter().position(Rule::is_default);
    let due = KEPT_NEXT.lock().map(|k| k.clone()).unwrap_or_default();
    let unix = unix_now();
    let placed = game.world.placed;
    let mut out = Vec::new();
    let mut by = BTreeMap::new();
    for (&stock, merchants) in &placed.merchant_containers {
        for &m in merchants {
            let base = placed.get(m).map(|p| p.base);
            let rule = named.iter().find(|(f, _)| *f == m || Some(*f) == base || *f == stock).map(|(_, i)| *i).or(default);
            let Some(rule) = rule else { continue };
            by.insert(m.0, rule);
            let r = &rules[rule];
            // The goods' container a script may have set since.
            let stock = game.merchant_container(m).unwrap_or(stock);
            let ours = r.restock > 0.0;
            if ours {
                if let Some(b) = placed.get(stock).map(|p| p.base) {
                    let had = game.world.container_respawns(b);
                    flags.entry(b).or_insert(had);
                    game.world.set_container_respawns(b, false);
                }
            }
            let next = if r.fills() { Some(clock) } else if ours { Some(first_restock(clock, unix, f64::from(r.restock) * 60.0, due.get(&m.0).copied())) } else { None };
            out.push(Kept { merchant: m, stock, rule, next });
        }
    }
    for (f, i) in &named {
        if !by.values().any(|r| r == i) {
            warn!("vendor: [{}]: {} names no merchant here (a merchant is an actor with a merchant container)", rules[*i].name, game.data.name(*f));
        }
    }
    if let Ok(mut b) = BY_MERCHANT.lock() {
        *b = by;
    }
    out
}

/// Merchant `k` restocked by `rule` (module notes): what it holds now, in words.
fn restock(game: &mut fnv_game::Game<'_>, k: &Kept, rule: &Rule, rng: &mut super::loot::Rng) -> String {
    let world = &mut game.world;
    let is_container = world.placed.get(k.stock).is_some_and(|p| world.forms.sig(p.base).as_ref() == Some(b"CONT"));
    if !is_container {
        return format!("its goods are on itself ({}), not restocked", k.stock);
    }
    let caps = nvf_play::menu::model::CAPS;
    if rule.keep {
        // The game's own goods rolled anew from its base.
        world.reset_container_any(k.stock);
    } else {
        let _ = world.get(k.stock);
        let _ = world.remove_all_items(k.stock);
    }
    let mut got = Vec::new();
    for g in &rule.goods {
        if let Some(p) = super::loot::preset(g) {
            got.extend(super::loot::give(game, k.stock, p, rng, "vendor"));
        }
    }
    let world = &mut game.world;
    if let Some(span) = rule.caps {
        let had = world.item_count(k.stock, caps).unwrap_or(0);
        if had > 0 {
            let _ = world.remove_item(k.stock, caps, had);
        }
        let n = span.roll(rng) as i32;
        if n > 0 {
            let _ = world.add_item(k.stock, caps, n);
        }
    }
    // The caps first: the count rolls a container reset above, which holds nothing before it.
    let held = world.item_count(k.stock, caps).unwrap_or(0);
    let stacks = world.peek(k.stock).and_then(|s| s.inventory.as_ref()).map_or(0, |i| i.groups().filter(|g| g.0 != caps).count());
    format!("{stacks} stacks, {held} caps{}", if got.is_empty() { String::new() } else { format!(" ({})", got.join(", ")) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vendors_file_reads_its_rules() {
        let r = parse("[default]\nrestock = 60\nbuy = 1.1 # dearer\n[chet]\nmerchant = ['GSChetREF', '0010C0A1']\nkeep = 'no'\ncaps = '300-600'\nsell = 0.8\npresent = 'yes'\n", &[]).unwrap();
        assert_eq!(r.len(), 2);
        assert!(r[0].is_default() && !r[0].fills());
        assert_eq!((r[0].restock, r[0].buy, r[0].sell), (60.0, 1.1, 1.0));
        assert_eq!(r[1].merchants, vec!["GSChetREF".to_string(), "0010C0A1".to_string()]);
        assert_eq!((r[1].keep, r[1].caps, r[1].sell), (false, Some(super::super::loot::Span(300, 600)), 0.8));
        assert!(r[1].fills() && r[1].present && !r[0].present);
    }

    /// The next restock outlives a restart: as it was due, at once when it passed, never
    /// later than the rule's own time.
    #[test]
    fn the_next_restock_outlives_a_restart() {
        let k = |m: u32, next| Kept { merchant: FormId(m), stock: FormId(1), rule: 0, next };
        let text = next_text(&[k(0x104C79, Some(700.0)), k(2, None), k(3, Some(50.0))], 100.0, 5_000);
        assert_eq!(text, "00104C79=5600,00000003=5000");
        let kept = parse_next(&text);
        assert_eq!(kept.get(&0x104C79), Some(&5_600));
        assert!(parse_next("").is_empty() && parse_next("x=1,2=y,3").is_empty());
        // Started again 200 s later, its own clock from 10 s.
        assert_eq!(first_restock(10.0, 5_200, 7_200.0, Some(5_600)), 410.0);
        assert_eq!(first_restock(10.0, 9_000, 7_200.0, Some(5_600)), 10.0);
        assert_eq!(first_restock(10.0, 5_200, 300.0, Some(5_600)), 310.0);
        assert_eq!(first_restock(10.0, 5_200, 7_200.0, None), 7_210.0);
    }

    #[test]
    fn a_vendors_file_refuses_what_cannot_run() {
        assert!(parse("restock = 5\n", &[]).is_err());
        assert!(parse("[a]\nrestock = 5\n", &[]).is_err());
        assert!(parse("[default]\nmerchant = 'x'\n", &[]).is_err());
        assert!(parse("[a]\nmerchant = 'x'\nkeep = 'maybe'\n", &[]).is_err());
        assert!(parse("[a]\nmerchant = 'x'\npresent = 'maybe'\n", &[]).is_err());
        assert!(parse("[a]\nmerchant = 'x'\nbuy = -1\n", &[]).is_err());
        assert!(parse("[a]\nmerchant = 'x'\nrestock = 0.1\n", &[]).is_err());
        assert!(parse("[a]\nmerchant = 'x'\ngoods = 'no-such-preset'\n", &[]).is_err());
        assert!(parse("[a]\nmerchant = 'x'\n[A]\nmerchant = 'y'\n", &[]).is_err());
    }
}
