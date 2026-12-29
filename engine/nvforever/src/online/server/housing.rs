//! Houses the players own (private fork, docs/design/online-server.md §26.104; the owner,
//! 2026-12-08: "property for the players: houses on the map, the door bought, only the
//! owner and its party or guests come in", and 2026-12-11: one house a character, upkeep
//! each week, seven days' grace, then its things to a lost and found for thirty days,
//! guests take nothing out of its containers). Stages H1 (the property itself) and H2 (the
//! houses on the map) of the housing design; the hotel's rooms are a later stage.
//!
//! **The houses** are named in a file of their own (server.toml's `housing`, `--housing
//! <file>`; the template `tools/online/server/housing/housing.toml`), TOML, one `[name]` table a house:
//!
//! - `door`: the door outside (an Editor ID, a load-order FormID, or `plugin.esp:<its
//!   FormID in the plugin>`); it must lead somewhere (a teleport door). `doors`: the other
//!   doors into the same cell, so no back door stays open. `cell`: the house (an interior
//!   cell; empty: where the door leads). `name`: what the players read (empty: the cell's
//!   name in the data files).
//! - `price` (caps, once) and `upkeep` (caps for each period).
//! - The table `[housing]` is the rules: `max-houses` a character (1), `upkeep-days` a
//!   period lasts (7), `prepay-periods` paid ahead at most (4), `grace-days` after the
//!   paid time before the house is lost (7), `lost-days` the lost and found is kept (30),
//!   `sell-refund` percent of the price given back for a house sold (50), `max-guests`
//!   (16), `guests-take` (off: only the owner takes things out of its containers).
//!
//! **A property** is a house's row in the database while it has an owner (`property`: the
//! owner by its character's public id, since when, paid until when), its guests
//! (`property_access`) and what happened to it (`property_log`); `nvf_store`, schema 14.
//! All of it is read at the server's start and held here; each change is written at once.
//!
//! **The door** outside is shut by the server's seal (`fnv_sim::World::seal`), as an
//! event's dungeon (`events`, §26.32); the door inside gets a lock of its own, open, so
//! the way out is never shut. No key is an item: the server tells each player which of
//! those doors it lets it through (`repl::House::Doors`; the player's game passes such a
//! door though its lock stays shut, `fnv_sim::World::set_granted_doors`), and judges each
//! passage itself ([`door_rule`], asked by the change of place's check and the door's).
//! Who comes in ([`may_enter`]): the owner; a guest of its list or a member of its party
//! while the owner is in the house or at its door ([`OWNER_NEAR`]); an admin. Anyone
//! inside who may not be there is put outside by the door: at once, or [`GUEST_LEAVE`]
//! seconds after the owner left for one who came in rightly.
//!
//! **At the door** a player reads the house on a panel under its crosshair (nvf-play
//! `online::houses`, §26.119; the owner, 2026-12-13): the server tells each player of
//! each house as it reads it ([`card_of`], `repl::House::Card`: its name, price, upkeep,
//! its owner's name, what the reader is to it), and the panel's Buy asks for it
//! (`repl::House::Buy`).
//!
//! **Bought** at the door (within [`DOOR_REACH`] of it): the price is taken
//! from the character as one operation (`ops`), the house's containers are emptied of
//! what the plugins put in them, and the cell never resets while it has an owner
//! (`fnv_sim::World::set_kept_cells`: neither the cell's own reset nor the per-object
//! respawn touches it), so what the owner keeps there stays. What lies on the floor is
//! left as it is [design: a start].
//!
//! **Everything else is done at a bank** (§26.290; the owner, 2026-12-28: "a house sold
//! only at a bank, or caps put on an account the upkeep is taken from", and no commands
//! for it in the chat): the bank's screen, a terminal's or a banker's (`terminals`), has
//! a page of the player's property ([`Housing::property`], [`Housing::at_bank`]).
//!
//! **Upkeep** runs on real time and is taken from the house's own account
//! ([`HOUSE_ACCOUNT`]: a vault of the bank's kind that holds caps alone, so it is kept and
//! read as the bank's are). The owner puts caps on it at a bank, `prepay-periods` of
//! upkeep at most; the moment the paid time ends the next period is taken from it
//! ([`charge_plan`]), the owner in the world or not. With too little on it the house is
//! unpaid, and after `grace-days` it is free again: what its containers held goes, one
//! operation a container, and what its account held, to the owner's lost and found: a
//! vault too ([`LOST_BANK`]), given back whole at a bank within `lost-days`. A house sold
//! gives back a part of the price and all of its account, and its things the same way.
//!
//! The operator's: `houses`, `house info|evict|log <name>`, `house give <name> <player>`,
//! `house paid <name> <days>` (its paid time set to that many days from now, for a check).
//!
//! Not done yet [design]: the containers' and beds' authored ownership (a container of an
//! NPC's still reads as stolen from in a player's game), trusted guests and co-owners, the
//! server's window and status line, Lua's events and hooks, the hotel.
//!
//! Log: `housing: ...`.

use super::ops::{Command, Holder, Live, Outcome};
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::online::ops::Plan;
use fnv_sim::FormId;
use nvf_net::net::Place;
use nvf_net::repl;
use nvf_net::sessions::{Phase, SessionId};
use nvf_store::{PropertyOp, PropertyRow};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;
use std::sync::{Mutex, OnceLock, RwLock};

/// Seconds between the houses' rounds.
const EVERY: f32 = 1.0;
/// Seconds in a day.
const DAY: i64 = 86_400;
/// How far from a house's door a player buys it, and is told of it (units, height aside)
/// [design].
pub const DOOR_REACH: f32 = 600.0;
/// How far from its door the owner still lets its guests and party in (units) [design].
pub const OWNER_NEAR: f32 = 1500.0;
/// Seconds a guest who came in rightly stays once it may not be there (the owner left)
/// [design].
pub const GUEST_LEAVE: f32 = 60.0;
/// Seconds between two tries to put the same player outside.
const PUT_OUT_EVERY: f32 = 5.0;
/// Days of paid time left at which the owner is reminded as it comes in.
const REMIND_DAYS: i64 = 2;
/// Bottle caps [observed: FalloutNV.esm Caps001].
const CAPS: u32 = 0x0F;
/// The bank a character's lost and found is a vault of (`bank::Banks::bank_no`).
pub const LOST_BANK: &str = "NVFLostAndFound";
/// The bank a house's account is its owner's vault of, the house's name after it.
pub const HOUSE_ACCOUNT: &str = "NVFHouseAccount-";
/// The property kind of a house.
const KIND_HOUSE: &str = "house";

/// `[housing]` of the houses' file.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub max_houses: usize,
    pub upkeep_days: i64,
    pub prepay_periods: i64,
    pub grace_days: i64,
    pub lost_days: i64,
    /// Percent of the price given back for a house sold.
    pub sell_refund: i64,
    pub max_guests: usize,
    pub guests_take: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { max_houses: 1, upkeep_days: 7, prepay_periods: 4, grace_days: 7, lost_days: 30, sell_refund: 50, max_guests: 16, guests_take: false }
    }
}

/// One house as the file gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Def {
    pub name: String,
    pub door: String,
    pub doors: Vec<String>,
    pub cell: Option<String>,
    pub title: Option<String>,
    pub price: i64,
    pub upkeep: i64,
}

/// The houses' file read (module notes; TOML: `crate::server_config::read_toml`); an
/// error names its house and key.
pub fn parse(text: &str) -> Result<(Settings, Vec<Def>), String> {
    use crate::server_config::Val;
    let mut set = Settings::default();
    let mut defs: Vec<Def> = Vec::new();
    for s in crate::server_config::read_toml(text)? {
        let name = s.name.trim();
        if name.is_empty() {
            return Err("a key before the first [house]".into());
        }
        if name.eq_ignore_ascii_case("housing") {
            for (key, val) in &s.keys {
                let key = key.replace('_', "-");
                let v = val.one(&key).map_err(|e| format!("[housing] {key}: {e}"))?.trim();
                let whole = |least: i64, most: i64| v.parse::<i64>().ok().filter(|n| (least..=most).contains(n)).ok_or_else(|| format!("[housing] {key} is a whole number from {least} to {most}, not {v:?}"));
                match key.as_str() {
                    "max-houses" => set.max_houses = whole(1, 16)? as usize,
                    "upkeep-days" => set.upkeep_days = whole(1, 365)?,
                    "prepay-periods" => set.prepay_periods = whole(1, 52)?,
                    "grace-days" => set.grace_days = whole(0, 365)?,
                    "lost-days" => set.lost_days = whole(1, 3650)?,
                    "sell-refund" => set.sell_refund = whole(0, 100)?,
                    "max-guests" => set.max_guests = whole(0, 64)? as usize,
                    "guests-take" => {
                        set.guests_take = match v.to_ascii_lowercase().as_str() {
                            "on" | "true" | "yes" | "1" => true,
                            "off" | "false" | "no" | "0" => false,
                            _ => return Err(format!("[housing] guests-take is on or off, not {v:?}")),
                        }
                    }
                    _ => return Err(format!("[housing]: unknown key {key:?}")),
                }
            }
            continue;
        }
        if defs.iter().any(|d| d.name.eq_ignore_ascii_case(name)) {
            return Err(format!("a house needs a name of its own: [{name}]"));
        }
        let mut d = Def { name: name.to_string(), door: String::new(), doors: Vec::new(), cell: None, title: None, price: 0, upkeep: 0 };
        for (key, val) in &s.keys {
            let at = |e: String| format!("[{name}] {key}: {e}");
            if key == "doors" {
                d.doors = match val {
                    Val::One(v) => v.split(',').map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect(),
                    Val::Many(v) => v.iter().map(|w| w.trim().to_string()).filter(|w| !w.is_empty()).collect(),
                };
                continue;
            }
            let v = val.one(key).map_err(at)?.trim();
            let caps = || v.parse::<i64>().ok().filter(|n| (0..=i64::from(i32::MAX)).contains(n)).ok_or_else(|| at(format!("caps, a whole number of 0 or more, not {v:?}")));
            match key.as_str() {
                "door" => d.door = v.to_string(),
                "cell" => d.cell = (!v.is_empty()).then(|| v.to_string()),
                "name" => d.title = (!v.is_empty()).then(|| v.to_string()),
                "price" => d.price = caps()?,
                "upkeep" => d.upkeep = caps()?,
                _ => return Err(format!("[{name}]: unknown key {key:?}")),
            }
        }
        if d.door.is_empty() {
            return Err(format!("house [{name}]: no door"));
        }
        defs.push(d);
    }
    Ok((set, defs))
}

static FILE: OnceLock<(Settings, Vec<Def>)> = OnceLock::new();

/// Read the houses' file (main, at start). No file: no houses.
pub fn set_file(path: Option<&std::path::Path>) -> Result<usize, String> {
    let read = match path {
        Some(p) => parse(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| format!("{}: {e}", p.display()))?,
        None => (Settings::default(), Vec::new()),
    };
    let n = read.1.len();
    let _ = FILE.set(read);
    Ok(n)
}

/// What the database kept of the properties, read at the server's start
/// (`characters`), taken by the houses' first round.
#[derive(Default)]
pub(in crate::online) struct Rows {
    properties: Vec<PropertyRow>,
    access: Vec<(String, u32, String)>,
    lost: Vec<(u32, i64)>,
}

impl Rows {
    pub(in crate::online) fn read(s: &nvf_store::Store) -> Result<Rows, nvf_store::Error> {
        Ok(Rows { properties: s.properties()?, access: s.property_access()?, lost: s.property_lost()? })
    }

    /// How many properties have an owner.
    pub(in crate::online) fn len(&self) -> usize {
        self.properties.len()
    }
}

/// Who asks to come in or to take, as a house sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Visitor {
    pub owner: bool,
    pub admin: bool,
    /// On the owner's list.
    pub guest: bool,
    /// In the owner's party.
    pub party: bool,
}

/// Whether `v` may be in a house (module notes): `owned` whether it has an owner,
/// `owner_home` whether its owner is in it or at its door now.
pub fn may_enter(v: Visitor, owned: bool, owner_home: bool) -> bool {
    v.admin || (owned && (v.owner || ((v.guest || v.party) && owner_home)))
}

/// Whether `v` may take things out of a house's containers (`guests_take`: the rule that
/// lets its guests and party).
pub fn may_take(v: Visitor, guests_take: bool) -> bool {
    v.owner || v.admin || (guests_take && (v.guest || v.party))
}

/// Where a house's upkeep stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Due {
    /// Paid: whole days left (rounded up).
    Paid(i64),
    /// Not paid: whole days left (rounded up) before the house is lost.
    Grace(i64),
    /// Lost.
    Over,
}

/// [`Due`] at `now` of a house paid until `paid_until` (seconds since 1970).
pub fn due(now: i64, paid_until: i64, grace_days: i64) -> Due {
    let days = |secs: i64| (secs + DAY - 1).div_euclid(DAY);
    if now <= paid_until {
        Due::Paid(days(paid_until - now))
    } else if now <= paid_until + grace_days * DAY {
        Due::Grace(days(paid_until + grace_days * DAY - now))
    } else {
        Due::Over
    }
}

/// What a house's account (`balance` caps) pays of its upkeep (`upkeep` caps for each
/// `period` seconds) at `now`, paid until `paid_until`: the periods and the new paid time.
/// `None`: nothing is due, or the account has less than one period's upkeep. It pays as
/// many of the periods behind as it can.
pub fn charge_plan(now: i64, paid_until: i64, period: i64, upkeep: i64, balance: i64) -> Option<(i64, i64)> {
    let behind = (now - paid_until + period - 1).div_euclid(period);
    let n = if upkeep > 0 { behind.min(balance.max(0) / upkeep) } else { behind };
    (n > 0).then_some((n, paid_until + n * period))
}

/// How a house stands with `account` caps on its account: whether its upkeep is behind,
/// and the days it is paid for, those its account pays with them (behind: the days before
/// it is lost).
fn standing(now: i64, paid_until: i64, set: &Settings, upkeep: i64, account: i64) -> (bool, i64) {
    match due(now, paid_until, set.grace_days) {
        Due::Paid(n) => (false, n + if upkeep > 0 { account.max(0) / upkeep * set.upkeep_days } else { 0 }),
        Due::Grace(n) => (true, n),
        Due::Over => (true, 0),
    }
}

/// The caps on the account of house `def`, `owner`'s.
fn account_of(banks: &super::bank::Banks, owner: u32, def: &str) -> i64 {
    banks.bank_known(&format!("{HOUSE_ACCOUNT}{def}")).and_then(|b| banks.vault(owner, b)).map_or(0, |i| i64::from(i.count(FormId(CAPS))))
}

/// A house as its owner reads it at a bank ([`Housing::property`]).
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) struct Home {
    /// Its number ([`Housing::at_bank`] takes it).
    pub id: u16,
    pub title: String,
    pub upkeep: i64,
    /// Its upkeep is behind; the days it is paid for, or has left ([`standing`]).
    pub behind: bool,
    pub days: i64,
    /// The caps on its account, and the most it holds.
    pub account: i64,
    pub most: i64,
    pub guests: Vec<(u32, String)>,
    /// Things of the house's own its owner hid (`building`).
    pub hidden: usize,
    /// What is given back for it, its account aside.
    pub refund: i64,
}

/// A kind of house for sale, as a bank lists it: its name, price and upkeep, and how many
/// of the kind there are.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::online) struct Offer {
    pub title: String,
    pub price: i64,
    pub upkeep: i64,
    pub count: usize,
}

/// A player's property as a bank shows it (module notes).
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::online) struct Property {
    pub homes: Vec<Home>,
    pub for_sale: Vec<Offer>,
    /// Days a period of upkeep lasts, and days the lost and found is kept.
    pub period: i64,
    pub lost_days: i64,
    /// Items waiting in the player's lost and found.
    pub waiting: i64,
}

impl Property {
    pub fn home(&self, id: u16) -> Option<&Home> {
        self.homes.iter().find(|h| h.id == id)
    }
}

/// What a player asks of its property at a bank ([`Housing::at_bank`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::online) enum HomeAsk {
    /// Caps it carries onto the house's account.
    PutIn(i64),
    Sell,
    /// This character is a guest from now; its session, when it is on the server.
    Invite(u32, Option<SessionId>),
    Remove(u32),
    /// What its owner hid of the house's own shown again.
    Restore,
    /// The lost and found given back.
    Claim,
}

/// The player who asks at a bank.
pub(in crate::online) struct By<'a> {
    pub s: SessionId,
    pub account: u32,
    pub who: &'a str,
    /// Its language.
    pub lang: &'a str,
}

/// A house's doors and cell found in the load order.
#[derive(Clone, Debug)]
struct Found {
    /// The doors outside (the first the house's own), and those inside they lead to.
    doors: Vec<FormId>,
    inner: Vec<FormId>,
    /// Where each door outside is.
    spots: Vec<(Place, [f32; 3])>,
    cell: FormId,
    title: String,
    /// Where a player put outside stands: the worldspace (or 0 and an interior), feet, yaw.
    out: (u32, u32, [f32; 3], f32),
}

/// A house's owner as kept.
#[derive(Clone, Debug, PartialEq)]
struct Owned {
    owner: u32,
    since: i64,
    paid_until: i64,
    guests: BTreeSet<u32>,
}

struct House {
    def: Def,
    found: Option<Found>,
    owned: Option<Owned>,
    /// Its owner went (sold, lost): whoever is inside is put outside at once.
    flush: bool,
}

/// The houses' state (each frame on a server).
#[derive(Resource, Default)]
pub struct Housing {
    houses: Option<Vec<House>>,
    last: f32,
    /// The houses asked to buy at their doors, by who asks.
    buys: Vec<(SessionId, u16)>,
    /// The doors each player was told it passes.
    told: BTreeMap<SessionId, Vec<u32>>,
    /// The players inside a house rightly, as last seen.
    welcome: BTreeSet<SessionId>,
    /// Those of them who may no longer be there: since when.
    leaving: BTreeMap<SessionId, f32>,
    /// When each player was last put outside.
    put_out: BTreeMap<SessionId, f32>,
    /// Each house as each player was last told of it ([`repl::House::Card`]: the panel
    /// at its door, §26.119).
    cards: BTreeMap<(SessionId, usize), repl::HouseCard>,
    /// The doors each player stands by, told of once an approach.
    near: BTreeSet<(SessionId, usize)>,
    /// The players told what is due as they came in.
    greeted: BTreeSet<SessionId>,
    /// Until when each character's lost and found is kept.
    lost: BTreeMap<u32, i64>,
}

impl Housing {
    /// A stream started again (`server::retell`): the doors `s` passes and the houses'
    /// cards are told again.
    pub(super) fn tell_again(&mut self, s: SessionId) {
        self.told.remove(&s);
        self.cards.retain(|(o, _), _| *o != s);
    }

    /// The property of character `account` as a bank shows it (module notes); `None` while
    /// this server has no houses.
    pub(in crate::online) fn property(&self, banks: &super::bank::Banks, world: &fnv_sim::World<'_>, account: u32) -> Option<Property> {
        let (set, wall) = (&FILE.get()?.0, now_secs());
        let houses = self.houses.as_ref()?;
        let mut p = Property { period: set.upkeep_days, lost_days: set.lost_days, ..Default::default() };
        for (i, h) in houses.iter().enumerate() {
            let Some(f) = &h.found else { continue };
            match &h.owned {
                Some(o) if o.owner == account => {
                    let held = account_of(banks, account, &h.def.name);
                    let (behind, days) = standing(wall, o.paid_until, set, h.def.upkeep, held);
                    p.homes.push(Home {
                        id: i as u16,
                        title: f.title.clone(),
                        upkeep: h.def.upkeep,
                        behind,
                        days,
                        account: held,
                        most: h.def.upkeep * set.prepay_periods,
                        guests: o.guests.iter().map(|g| (*g, banks.name_of(*g))).collect(),
                        hidden: super::building::hidden_in(world, f.cell).len(),
                        refund: h.def.price * set.sell_refund / 100,
                    });
                }
                Some(_) => {}
                None => match p.for_sale.iter_mut().find(|o| (o.title.as_str(), o.price, o.upkeep) == (f.title.as_str(), h.def.price, h.def.upkeep)) {
                    Some(o) => o.count += 1,
                    None => p.for_sale.push(Offer { title: f.title.clone(), price: h.def.price, upkeep: h.def.upkeep, count: 1 }),
                },
            }
        }
        p.waiting = banks.bank_known(LOST_BANK).and_then(|b| banks.vault(account, b)).map_or(0, |inv| inv.iter().filter(|(_, n)| *n > 0).map(|(_, n)| i64::from(n)).sum());
        (!houses.is_empty()).then_some(p)
    }

    /// What player `by` asks of its house `id` at a bank (its page's checks made:
    /// `terminals`): the words for the page's last line, done or refused.
    pub(super) fn at_bank(&mut self, round: &mut Round<'_, '_>, by: &By<'_>, id: u16, ask: HomeAsk) -> Result<String, String> {
        let t = |key: &str, with: &[(&str, &dyn Display)]| super::lang::text(by.lang, &format!("property.{key}"), with);
        let (s, account, set) = (by.s, by.account, round.set);
        if ask == HomeAsk::Claim {
            let given = round.claim(s, account);
            if given == 0 {
                return Err(t("not-done", &[]));
            }
            self.lost.remove(&account);
            round.store(PropertyOp::Lost { character: account, until: None });
            info!("housing: {} took {given} items from its lost and found", by.who);
            return Ok(t("claimed", &[("count", &given)]));
        }
        let Housing { houses, lost, .. } = self;
        let Some(house) = houses.as_mut().and_then(|h| h.get_mut(usize::from(id))).filter(|h| h.owned.as_ref().is_some_and(|o| o.owner == account)) else {
            return Err(t("gone", &[]));
        };
        let name = house.def.name.clone();
        let held = round.balance(account, &name);
        match ask {
            HomeAsk::PutIn(caps) => {
                let room = (house.def.upkeep * set.prepay_periods - held).max(0);
                if caps < 1 || caps > room {
                    return Err(t("not-put", &[("max", &room)]));
                }
                let mut plan = Plan::new();
                plan.take(Holder::Player(s), CAPS, caps).give(round.account(account, &name), CAPS, caps);
                if !round.run("house-account", by.who, format!("{name}: {caps} caps onto its account"), plan) {
                    return Err(t("not-done", &[]));
                }
                round.chars.characters.recount(s, CAPS);
                round.log(&name, account, "put-in", format!("{caps} caps onto its account"));
                info!("housing: {} put {caps} caps on the account of {name}", by.who);
                // A house behind with its upkeep pays at once.
                round.charge(house);
                let (behind, days) = standing(round.wall, house.owned.as_ref().map_or(0, |o| o.paid_until), set, house.def.upkeep, round.balance(account, &name));
                Ok(t(if behind { "put-in-behind" } else { "put-in" }, &[("caps", &caps), ("days", &days)]))
            }
            HomeAsk::Sell => {
                // The caps first (a part of its price and all of its account), as one
                // operation: a house whose caps are refused is not sold.
                let caps = house.def.price * set.sell_refund / 100 + held;
                if caps > 0 {
                    let mut plan = Plan::new();
                    if held > 0 {
                        plan.take(round.account(account, &name), CAPS, held);
                    }
                    plan.give(Holder::Player(s), CAPS, caps);
                    if !round.run("house-sell", by.who, format!("{name}: {caps} caps, {held} of them its account's"), plan) {
                        return Err(t("not-done", &[]));
                    }
                    round.chars.characters.recount(s, CAPS);
                }
                round.free(house, lost, "sell");
                Ok(t("sold", &[("caps", &caps)]))
            }
            HomeAsk::Restore => {
                let Some(f) = &house.found else { return Err(t("not-done", &[])) };
                let back = super::building::restore(round.world, round.chars, by.who, f.cell, &f.title);
                Ok(t("restored", &[("count", &back)]))
            }
            HomeAsk::Invite(guest, session) => {
                let title = house.found.as_ref().map_or(name.clone(), |f| f.title.clone());
                let Some(o) = house.owned.as_mut().filter(|_| guest != account) else { return Err(t("not-done", &[])) };
                if o.guests.len() >= set.max_guests && !o.guests.contains(&guest) {
                    return Err(t("guests-full", &[("max", &set.max_guests)]));
                }
                let shown = round.chars.characters.banks.name_of(guest);
                if o.guests.insert(guest) {
                    round.store(PropertyOp::Access { def: name.clone(), character: guest, role: Some("guest".into()), by: account });
                    round.log(&name, account, "invite", format!("{shown} (character {guest})"));
                    if let Some(g) = session {
                        round.say(g, "you-invited", &[("player", &by.who), ("name", &title)]);
                    }
                }
                Ok(t("invited", &[("player", &shown)]))
            }
            HomeAsk::Remove(guest) => {
                let shown = round.chars.characters.banks.name_of(guest);
                if house.owned.as_mut().is_some_and(|o| o.guests.remove(&guest)) {
                    round.store(PropertyOp::Access { def: name.clone(), character: guest, role: None, by: account });
                    round.log(&name, account, "remove", format!("{shown} (character {guest})"));
                }
                Ok(t("removed", &[("player", &shown)]))
            }
            HomeAsk::Claim => Err(t("not-done", &[])),
        }
    }
}

/// What the other systems ask of the houses, as the last round left it.
#[derive(Default)]
struct Shared {
    /// Each door outside → its house.
    doors: BTreeMap<FormId, usize>,
    /// Each house's cell → its house.
    cells: BTreeMap<FormId, usize>,
    /// Who may come into each house now.
    enter: BTreeMap<usize, BTreeSet<SessionId>>,
    /// Who may take out of each house's containers now.
    take: BTreeMap<usize, BTreeSet<SessionId>>,
    /// Each owned house's cell → its owner (a character's public id), where its doors
    /// inside stand, and its name (`building`, §26.130).
    homes: BTreeMap<FormId, (u32, Vec<[f32; 3]>, String)>,
}

static SHARED: RwLock<Option<Shared>> = RwLock::new(None);
/// The operator's `house ...` lines, taken by the next round.
static ASKED: Mutex<Vec<String>> = Mutex::new(Vec::new());
/// Each house's state in words, for `houses`.
static SHOWN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Whether the server lets session `s` through door `door`: `None` when the door is no
/// house's door outside (the lock's own rules decide).
pub(in crate::online) fn door_rule(door: FormId, s: SessionId) -> Option<bool> {
    let g = SHARED.read().unwrap_or_else(|e| e.into_inner());
    let sh = g.as_ref()?;
    let i = sh.doors.get(&door)?;
    Some(sh.enter.get(i).is_some_and(|e| e.contains(&s)))
}

/// Whether session `s` may take out of a container in `cell`: `None` when the cell is no
/// house with an owner.
pub(in crate::online) fn take_rule(cell: Option<FormId>, s: SessionId) -> Option<bool> {
    let g = SHARED.read().unwrap_or_else(|e| e.into_inner());
    let sh = g.as_ref()?;
    let i = sh.cells.get(&cell?)?;
    sh.take.get(i).map(|t| t.contains(&s))
}

/// Whether the houses' first round has said which cells are kept as they are, or there are
/// no houses. Until then nothing may be reset by its clock (`respawn`, §26.233): a clock
/// due at the server's start would empty a player's house.
pub(in crate::online) fn cells_known() -> bool {
    FILE.get().is_none_or(|f| f.1.is_empty()) || SHARED.read().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// The house whose cell is `cell`, if it has an owner: the owner (a character's public
/// id), where its doors inside stand, and its name (`building`, §26.130).
pub(in crate::online) fn home(cell: FormId) -> Option<(u32, Vec<[f32; 3]>, String)> {
    let g = SHARED.read().unwrap_or_else(|e| e.into_inner());
    g.as_ref()?.homes.get(&cell).cloned()
}

/// The houses' cells a player builds in (`building`, §26.136): those whose owner is
/// character `public`, or every owned one for an admin.
pub(in crate::online) fn homes_of(public: u32, admin: bool) -> Vec<u32> {
    let g = SHARED.read().unwrap_or_else(|e| e.into_inner());
    g.as_ref().map(|sh| sh.homes.iter().filter(|(_, h)| admin || h.0 == public).map(|(c, _)| c.0).collect()).unwrap_or_default()
}

/// The operator's `house <words>`: run by the next round, answered then.
pub(in crate::online) fn ask(words: &str) -> Result<(), String> {
    if FILE.get().is_none_or(|f| f.1.is_empty()) {
        return Err("no houses (server.toml's housing names none)".into());
    }
    ASKED.lock().map_err(|_| "busy")?.push(words.to_string());
    Ok(())
}

/// `houses` (admin).
pub(in crate::online) fn shown() -> Vec<String> {
    let s = SHOWN.lock().map(|s| s.clone()).unwrap_or_default();
    if s.is_empty() {
        let n = FILE.get().map_or(0, |f| f.1.len());
        return vec![if n == 0 { "no houses (server.toml's housing names none)".into() } else { format!("{n} houses, not started yet (the world loads)") }];
    }
    s
}

/// The operator's usage.
pub(in crate::online) const USAGE: &str = "houses | house info <name> | house give <name> <player> | house evict <name> | house paid <name> <days> | house log <name> [N]";

/// An answer to the operator (`admin::reply`).
fn reply(text: impl AsRef<str>) {
    super::admin::reply(text);
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The house's doors and cell found (module notes).
fn find(game: &fnv_game::Game<'_>, def: &Def) -> Result<Found, String> {
    let placed = game.world.placed;
    let (mut doors, mut inner, mut spots) = (Vec::new(), Vec::new(), Vec::new());
    for name in std::iter::once(&def.door).chain(&def.doors) {
        let door = super::events::form(game, name)?;
        let p = placed.get(door).ok_or_else(|| format!("door {door} is no placed reference"))?;
        let tp = p.teleport.ok_or_else(|| format!("door {door} leads nowhere (no teleport)"))?;
        let place = match p.cell.and_then(|c| placed.world_of(c)) {
            Some(w) => Place::Exterior(w.0),
            None => Place::Interior(p.cell.map_or(0, |c| c.0)),
        };
        doors.push(door);
        inner.push(tp.door);
        spots.push((place, p.pos));
    }
    let (door, first_inner) = (doors[0], inner[0]);
    let p = placed.get(door).ok_or("no door")?;
    let ip = placed.get(first_inner).ok_or_else(|| format!("the door {door} leads to ({first_inner}) is not placed"))?;
    let cell = match &def.cell {
        Some(c) => super::events::form(game, c)?,
        None => ip.cell.ok_or_else(|| format!("the door {first_inner} has no cell"))?,
    };
    if placed.world_of(cell).is_some() {
        return Err(format!("{} is not an interior cell", game.data.name(cell)));
    }
    // Out by the door inside: where its own teleport puts a player (by the door outside).
    let (pos, yaw) = ip.teleport.map_or((p.pos, p.rot[2]), |t| (t.pos, t.rot[2]));
    let out = match p.cell.and_then(|c| placed.world_of(c)) {
        Some(w) => (w.0, 0, pos, yaw),
        None => (0, p.cell.map_or(0, |c| c.0), pos, yaw),
    };
    let title = def.title.clone().unwrap_or_else(|| {
        let n = game.data.name(cell);
        if n == cell.to_string() { def.name.clone() } else { n.to_string() }
    });
    Ok(Found { doors, inner, spots, cell, title, out })
}

/// The doors outside sealed (`fnv_sim::World::seal`), the doors inside each a lock of its
/// own, open; their respawn clocks do not run (module notes). Whether a lock was set.
fn shut(world: &mut fnv_sim::World<'_>, f: &Found) -> bool {
    use fnv_sim::respawn_clocks::ClockKind;
    use fnv_sim::world::SEALED_LEVEL;
    let mut set = false;
    for &d in &f.inner {
        if world.peek(d).and_then(|s| s.lock).is_none_or(|l| l.locked) {
            // A lock of its own (so it no longer reads the outside one), then open.
            let _ = world.lock(d, Some(0));
            let _ = world.unlock(d);
            set = true;
        }
        world.stop_respawn_clock(d, ClockKind::Unlocked);
    }
    for &d in &f.doors {
        if world.peek(d).and_then(|s| s.lock).is_none_or(|l| !l.locked || l.level != SEALED_LEVEL || l.key.is_some()) {
            let _ = world.seal(d);
            set = true;
        }
        world.stop_respawn_clock(d, ClockKind::Unlocked);
    }
    set
}

/// The containers the plugins placed in `cell`.
fn containers(world: &fnv_sim::World<'_>, cell: FormId) -> Vec<FormId> {
    let placed = world.placed;
    let mut list: Vec<FormId> = placed.by_cell.get(&cell).into_iter().flatten().copied().filter(|r| placed.get(*r).is_some_and(|p| world.forms.sig(p.base).as_ref() == Some(b"CONT"))).collect();
    // The containers its owner built there (`building`, §26.130).
    list.extend(super::building::built_in(world, cell).into_iter().filter(|r| world.peek(*r).is_some_and(|s| world.forms.sig(s.base).as_ref() == Some(b"CONT"))));
    list
}

/// A player in the world, as a round sees it.
#[derive(Clone, Debug)]
struct Seen {
    s: SessionId,
    public: u32,
    name: String,
    place: Place,
    feet: [f32; 3],
    admin: bool,
}

/// The player among `players` named `name`: the whole name first, else the one whose
/// name starts so.
fn named<'p>(name: &str, players: &'p [Seen]) -> Option<&'p Seen> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    if let Some(p) = players.iter().find(|p| p.name.eq_ignore_ascii_case(name)) {
        return Some(p);
    }
    let lower = name.to_lowercase();
    let mut starts = players.iter().filter(|p| p.name.to_lowercase().starts_with(&lower));
    match (starts.next(), starts.next()) {
        (Some(p), None) => Some(p),
        _ => None,
    }
}

/// What a round (or a bank's page) works with besides the houses themselves.
pub(super) struct Round<'a, 'w> {
    pub link: &'a nvf_net::net::Link,
    pub langs: &'a BTreeMap<SessionId, String>,
    /// The players' stand-ins ([`Live::actors_of`]).
    pub actors: BTreeMap<SessionId, Option<FormId>>,
    pub chars: &'a mut crate::online::ServerCharacters,
    pub persist: &'a mut crate::online::PersistenceQueue,
    pub world: &'a mut fnv_sim::World<'w>,
    set: &'a Settings,
    /// Seconds since 1970.
    wall: i64,
}

impl<'a, 'w> Round<'a, 'w> {
    pub fn new(link: &'a nvf_net::net::Link, langs: &'a BTreeMap<SessionId, String>, actors: BTreeMap<SessionId, Option<FormId>>, chars: &'a mut crate::online::ServerCharacters, persist: &'a mut crate::online::PersistenceQueue, world: &'a mut fnv_sim::World<'w>) -> Option<Self> {
        Some(Round { link, langs, actors, chars, persist, world, set: &FILE.get()?.0, wall: now_secs() })
    }

    /// Words to player `to`, in its language (`house.<key>`, `lang`).
    fn say(&self, to: SessionId, key: &str, with: &[(&str, &dyn Display)]) {
        let l = self.langs.get(&to).map_or(super::lang::ENGLISH, String::as_str);
        self.link.send_to(to, repl::pack_notice(&super::lang::text(l, &format!("house.{key}"), with)));
    }

    /// `plan` made as one operation; whether it was.
    fn run(&mut self, kind: &'static str, who: &str, detail: String, plan: Plan<Holder>) -> bool {
        let mut live = Live { world: &mut *self.world, kept: &mut self.chars.characters, actors: self.actors.clone() };
        match self.persist.ops.execute(&mut live, Command::new(kind, who, detail, plan)) {
            Outcome::Done(_) => true,
            other => {
                info!("housing: {who}'s {kind} not made: {other:?}");
                false
            }
        }
    }

    /// The holder of the account of house `def`, `owner`'s.
    fn account(&mut self, owner: u32, def: &str) -> Holder {
        Holder::Vault(owner, self.chars.characters.banks.bank_no(&format!("{HOUSE_ACCOUNT}{def}")))
    }

    fn balance(&self, owner: u32, def: &str) -> i64 {
        account_of(&self.chars.characters.banks, owner, def)
    }

    /// The upkeep now due taken from the house's account ([`charge_plan`]); the caps taken.
    fn charge(&mut self, house: &mut House) -> i64 {
        let Some((owner, paid_until)) = house.owned.as_ref().map(|o| (o.owner, o.paid_until)) else { return 0 };
        let name = house.def.name.clone();
        let Some((n, until)) = charge_plan(self.wall, paid_until, self.set.upkeep_days * DAY, house.def.upkeep, self.balance(owner, &name)) else { return 0 };
        let caps = n * house.def.upkeep;
        if caps > 0 {
            let mut plan = Plan::new();
            plan.take(self.account(owner, &name), CAPS, caps);
            if !self.run("house-upkeep", "server", format!("{name}: {caps} caps of upkeep from its account, {n} periods"), plan) {
                return 0;
            }
        }
        if let Some(o) = house.owned.as_mut() {
            o.paid_until = until;
            let o = o.clone();
            self.put(&name, &o);
        }
        self.log(&name, owner, "upkeep", format!("{caps} caps from its account for {n} periods"));
        info!("housing: {name}: {caps} caps of upkeep taken from its account ({n} periods); {} left", self.balance(owner, &name));
        caps
    }

    fn store(&self, op: PropertyOp) {
        if let Some(s) = self.chars.characters.store() {
            s.property(op);
        }
    }

    fn log(&self, def: &str, character: u32, action: &str, detail: String) {
        self.store(PropertyOp::Log { def: def.to_string(), character, action: action.to_string(), detail });
    }

    /// The name of the character `public` (a player here first, else as the bank knows it).
    fn name_of(&self, public: u32, players: &[Seen]) -> String {
        players.iter().find(|p| p.public == public).map_or_else(|| self.chars.characters.banks.name_of(public), |p| p.name.clone())
    }

    /// `caps` taken from player `s` as one operation; whether it held them.
    fn take_caps(&mut self, s: SessionId, caps: i64, kind: &'static str) -> bool {
        if caps <= 0 {
            return true;
        }
        let Ok(n) = i32::try_from(caps) else { return false };
        let done = matches!(super::ops::take_player(&mut self.persist.ops, &mut self.chars.characters, self.actors.clone(), self.world, s, kind, &[(CAPS, n)]), Outcome::Done(_));
        if done {
            self.chars.characters.recount(s, CAPS);
        }
        done
    }

    /// The house's containers emptied of what they hold (a house bought), their rows kept.
    fn clear(&mut self, f: &Found) -> usize {
        let list = containers(self.world, f.cell);
        let mut cleared = Vec::new();
        for &c in &list {
            if self.world.remove_all_items(c).is_ok_and(|gone| !gone.is_empty()) {
                cleared.push(c);
            }
        }
        if !cleared.is_empty() {
            let mut cmd = Command::new("house-clear", "server", format!("{}: {} containers emptied for its buyer", f.title, cleared.len()), Plan::new());
            for c in &cleared {
                cmd = cmd.rows_of(Holder::Container(*c));
            }
            let actors = self.actors.clone();
            let mut live = Live { world: &mut *self.world, kept: &mut self.chars.characters, actors };
            self.persist.ops.keep(&mut live, cmd);
        }
        cleared.len()
    }

    /// What the house's containers hold moved to `owner`'s lost and found, one operation a
    /// container; the items moved. A container whose move is refused keeps its things.
    fn move_to_lost(&mut self, f: &Found, owner: u32) -> i64 {
        let bank = self.chars.characters.banks.bank_no(LOST_BANK);
        let mut moved = 0;
        for c in containers(self.world, f.cell) {
            let totals: BTreeMap<u32, i64> = match self.world.inventory_mut(c) {
                Ok(inv) => inv.iter().filter(|(_, n)| *n > 0).map(|(form, n)| (form.0, i64::from(n))).collect(),
                Err(_) => continue,
            };
            if totals.is_empty() {
                continue;
            }
            let mut plan = Plan::new();
            plan.moving(Holder::Container(c), Holder::Vault(owner, bank), &totals);
            let actors = self.actors.clone();
            let mut live = Live { world: &mut *self.world, kept: &mut self.chars.characters, actors };
            let count: i64 = totals.values().sum();
            match self.persist.ops.execute(&mut live, Command::new("house-lost", "server", format!("{}: {count} items of container {c} to the lost and found of character {owner}", f.title), plan)) {
                Outcome::Done(_) => moved += count,
                other => warn!("housing: {}: container {c} was not moved to the lost and found of character {owner}: {other:?}; its things stay in it", f.title),
            }
        }
        moved
    }

    /// The house has no owner any more (`why`: the log's word): its things to the lost and
    /// found, its row gone. The owner it had and the items moved.
    fn free(&mut self, house: &mut House, lost: &mut BTreeMap<u32, i64>, why: &str) -> Option<(u32, i64)> {
        let owned = house.owned.take()?;
        let mut moved = house.found.clone().map_or(0, |f| self.move_to_lost(&f, owned.owner));
        // What is left on its account waits with them.
        let left = self.balance(owned.owner, &house.def.name);
        if left > 0 {
            let (account, lost_no) = (self.account(owned.owner, &house.def.name), self.chars.characters.banks.bank_no(LOST_BANK));
            let mut plan = Plan::new();
            plan.take(account, CAPS, left).give(Holder::Vault(owned.owner, lost_no), CAPS, left);
            if self.run("house-lost", "server", format!("{}: {left} caps of its account to the lost and found of character {}", house.def.name, owned.owner), plan) {
                moved += left;
            }
        }
        // What its owner built there goes with the owner (`building`, §26.130), after the
        // containers among it gave their things to the lost and found.
        if let Some(f) = &house.found {
            let gone = super::building::strip(self.world, f.cell);
            if gone > 0 {
                if let Some(s) = self.chars.characters.store() {
                    s.set_meta(super::building::META_BUILT, super::building::meta());
                }
                info!("housing: {}: {gone} objects its owner built taken away", house.def.name);
            }
            // And what the owner hid of the house's own is there again (§26.140).
            let back = super::building::unhide(self.world, f.cell);
            if back > 0 {
                if let Some(s) = self.chars.characters.store() {
                    s.set_meta(super::building::META_HIDDEN, super::building::hidden_meta());
                }
                info!("housing: {}: {back} of its own things its owner hid shown again", house.def.name);
            }
        }
        if moved > 0 {
            let until = lost.get(&owned.owner).copied().unwrap_or(0).max(self.wall + self.set.lost_days * DAY);
            lost.insert(owned.owner, until);
            self.store(PropertyOp::Lost { character: owned.owner, until: Some(until) });
        }
        self.store(PropertyOp::Free { def: house.def.name.clone() });
        self.log(&house.def.name, owned.owner, why, format!("{moved} items to the lost and found"));
        super::scripting::house(if why == "sell" { nvf_lua::HouseChange::Sold } else { nvf_lua::HouseChange::Lost }, owned.owner, &house.def.name, why);
        house.flush = true;
        info!("housing: {} is free again ({why}): it was character {}'s; {moved} items to its lost and found", house.def.name, owned.owner);
        Some((owned.owner, moved))
    }

    /// The house is `owner`'s from now, paid for one period; its containers emptied.
    fn own(&mut self, house: &mut House, owner: u32, why: &str, detail: String) {
        let owned = Owned { owner, since: self.wall, paid_until: self.wall + self.set.upkeep_days * DAY, guests: BTreeSet::new() };
        self.put(&house.def.name, &owned);
        self.log(&house.def.name, owner, why, detail);
        super::scripting::house(nvf_lua::HouseChange::Bought, owner, &house.def.name, why);
        let cleared = house.found.clone().map_or(0, |f| self.clear(&f));
        info!("housing: {} is character {owner}'s ({why}), paid for {} days; {cleared} containers emptied", house.def.name, self.set.upkeep_days);
        house.owned = Some(owned);
        house.flush = false;
    }

    fn put(&self, def: &str, o: &Owned) {
        self.store(PropertyOp::Put(PropertyRow { def: def.to_string(), kind: KIND_HOUSE.into(), owner: o.owner, since: o.since, paid_until: o.paid_until, state: "owned".into() }));
    }

    /// Character `account`'s lost and found given to player `s` whole; the items given.
    fn claim(&mut self, s: SessionId, account: u32) -> i64 {
        let bank = self.chars.characters.banks.bank_no(LOST_BANK);
        let totals: BTreeMap<u32, i64> = self.chars.characters.banks.vault(account, bank).map(|inv| inv.iter().filter(|(_, n)| *n > 0).map(|(form, n)| (form.0, i64::from(n))).collect()).unwrap_or_default();
        if totals.is_empty() {
            return 0;
        }
        let mut plan = Plan::new();
        plan.moving(Holder::Vault(account, bank), Holder::Player(s), &totals);
        let count: i64 = totals.values().sum();
        let who = self.chars.characters.name_of(s);
        let actors = self.actors.clone();
        let mut live = Live { world: &mut *self.world, kept: &mut self.chars.characters, actors };
        match self.persist.ops.execute(&mut live, Command::new("house-claim", &who, format!("{count} items from the lost and found"), plan)) {
            Outcome::Done(_) => {
                for form in totals.keys() {
                    self.chars.characters.recount(s, *form);
                }
                count
            }
            other => {
                warn!("housing: {who}'s lost and found was not given: {other:?}");
                0
            }
        }
    }

    /// A lost and found whose time ran out: what it holds goes.
    fn expire(&mut self, account: u32) {
        let bank = self.chars.characters.banks.bank_no(LOST_BANK);
        let totals: Vec<(u32, i64)> = self.chars.characters.banks.vault(account, bank).map(|inv| inv.iter().filter(|(_, n)| *n > 0).map(|(form, n)| (form.0, i64::from(n))).collect()).unwrap_or_default();
        if !totals.is_empty() {
            let mut plan = Plan::new();
            for (form, n) in &totals {
                plan.take(Holder::Vault(account, bank), *form, *n);
            }
            let actors = self.actors.clone();
            let mut live = Live { world: &mut *self.world, kept: &mut self.chars.characters, actors };
            let out = self.persist.ops.execute(&mut live, Command::new("house-lost-expired", "server", format!("the lost and found of character {account}: {} stacks gone, not claimed in time", totals.len()), plan));
            info!("housing: the lost and found of character {account} ran out: {} stacks gone ({})", totals.len(), if matches!(out, Outcome::Done(_)) { "done" } else { "refused" });
        }
        self.store(PropertyOp::Lost { character: account, until: None });
    }
}

/// A house in words, for the operator.
fn line_of(h: &House, wall: i64, set: &Settings, banks: &super::bank::Banks, name: &dyn Fn(u32) -> String) -> String {
    let Some(f) = &h.found else { return format!("{}: not running (its door or cell was not found; see the log)", h.def.name) };
    match &h.owned {
        None => format!("{} ({}): for sale, {} caps, upkeep {} caps every {} days", h.def.name, f.title, h.def.price, h.def.upkeep, set.upkeep_days),
        Some(o) => {
            let d = match due(wall, o.paid_until, set.grace_days) {
                Due::Paid(n) => format!("paid for {n} more days"),
                Due::Grace(n) => format!("NOT PAID, lost in {n} days"),
                Due::Over => "lost at the next round".to_string(),
            };
            format!("{} ({}): {} (character {}), {d}, {} caps on its account, {} guests", h.def.name, f.title, name(o.owner), o.owner, account_of(banks, o.owner, &h.def.name), o.guests.len())
        }
    }
}

/// House `i` as the character `public` reads it at its door ([`repl::HouseCard`]):
/// `owner` its owner's name, `party` whether the reader is in the owner's party, `account`
/// the caps on its account.
#[allow(clippy::too_many_arguments)]
fn card_of(i: usize, hs: &House, f: &Found, set: &Settings, wall: i64, public: u32, owner: Option<&str>, party: bool, account: i64) -> repl::HouseCard {
    let caps = |n: i64| u32::try_from(n).unwrap_or(u32::MAX);
    let (role, left) = match &hs.owned {
        Some(o) if o.owner == public => (
            repl::HOUSE_OWNER,
            match standing(wall, o.paid_until, set, hs.def.upkeep, account) {
                (false, n) => n.clamp(0, i64::from(i16::MAX)) as i16,
                (true, n) => -(n.clamp(0, i64::from(i16::MAX)) as i16),
            },
        ),
        Some(o) if party || o.guests.contains(&public) => (repl::HOUSE_GUEST, 0),
        _ => (repl::HOUSE_STRANGER, 0),
    };
    repl::HouseCard {
        id: i as u16,
        doors: f.doors.iter().take(repl::HOUSE_CARD_DOORS_MAX).map(|d| d.0).collect(),
        title: f.title.clone(),
        price: caps(hs.def.price),
        upkeep: caps(hs.def.upkeep),
        days: set.upkeep_days.clamp(0, i64::from(u16::MAX)) as u16,
        // A house with an owner always names one (the panel reads "for sale" from none).
        owner: hs.owned.as_ref().map_or(String::new(), |o| owner.filter(|n| !n.is_empty()).map_or_else(|| format!("#{}", o.owner), str::to_string)),
        role,
        left,
    }
}

/// Each frame on a server (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn housing_server(
    time: Res<Time<Real>>,
    mut online_state: ResMut<OnlineState>,
    mut vet: ResMut<crate::online::ServerChecks>,
    mut chars: ResMut<crate::online::ServerCharacters>,
    mut persist: ResMut<crate::online::PersistenceQueue>,
    sessions: Res<crate::online::Sessions>,
    parties: Res<crate::online::server::party::Parties>,
    mut housing: ResMut<Housing>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
) {
    let now = time.elapsed_secs();
    let h = &mut *housing;
    if now - h.last < EVERY {
        return;
    }
    h.last = now;
    // A purchase asked on a door's panel (`repl::House::Buy`, §26.119): one a player a round.
    for (s, m) in std::mem::take(&mut online_state.repl.house_in) {
        if let repl::House::Buy { id } = m {
            if h.buys.iter().all(|b| b.0 != s) {
                h.buys.push((s, id));
            }
        }
    }
    let online_state = &*online_state;
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let Some((set, defs)) = FILE.get().filter(|f| !f.1.is_empty()) else {
        h.buys.clear();
        return;
    };
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let chars = &mut *chars;
    // The database's rows first (`characters` reads them as it opens the database).
    if !chars.characters.store_opened() {
        return;
    }
    let wall = now_secs();
    // Started once the world is there: each house found, its doors shut, its owner as kept.
    if h.houses.is_none() {
        let rows = chars.characters.housing_rows.take().unwrap_or_default();
        let mut list = Vec::new();
        for def in defs {
            let found = match nvf_play::script::with_world(rt, sim, |rt| find(&rt.game, def)) {
                Ok(f) => {
                    shut(&mut sim.world, &f);
                    Some(f)
                }
                Err(e) => {
                    error!("housing: {}: {e}; the house is not there", def.name);
                    None
                }
            };
            let owned = rows.properties.iter().find(|r| r.def.eq_ignore_ascii_case(&def.name)).map(|r| Owned {
                owner: r.owner,
                since: r.since,
                paid_until: r.paid_until,
                guests: rows.access.iter().filter(|a| a.0.eq_ignore_ascii_case(&def.name)).map(|a| a.1).collect(),
            });
            if let Some(f) = &found {
                info!(
                    "housing: {} ({}): door {} into {} ({}), {} doors in all, {} caps then {} every {} days; {}",
                    def.name,
                    f.title,
                    f.doors[0],
                    rt.game.data.name(f.cell),
                    f.cell,
                    f.doors.len(),
                    def.price,
                    def.upkeep,
                    set.upkeep_days,
                    owned.as_ref().map_or("for sale".to_string(), |o| format!("character {}'s, {} guests", o.owner, o.guests.len()))
                );
            }
            list.push(House { def: def.clone(), found, owned, flush: false });
        }
        for r in rows.properties.iter().filter(|r| !defs.iter().any(|d| d.name.eq_ignore_ascii_case(&r.def))) {
            warn!("housing: the database keeps {} as character {}'s, but the houses' file names no such house: left as it is", r.def, r.owner);
        }
        h.lost = rows.lost.into_iter().collect();
        h.houses = Some(list);
    }
    let buys = std::mem::take(&mut h.buys);
    let Housing { houses, told, welcome, leaving, put_out, near, greeted, lost, cards, .. } = h;
    let Some(houses) = houses.as_mut() else { return };
    // The players in the world.
    let players: Vec<Seen> = sessions
        .iter()
        .filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing))
        .filter_map(|e| {
            let p = online_state.peers.of(e.id)?;
            let &(_, st) = p.samples.back()?;
            Some(Seen { s: e.id, public: chars.characters.public_of(e.id)?, name: p.name.clone(), place: st.place, feet: st.feet, admin: super::roles::is_admin(&sessions, e.id) })
        })
        .collect();
    let actors = Live::actors_of(&online_state.peers, &sessions);
    let mut round = Round { link, langs: &online_state.langs, actors, chars, persist: &mut persist, world: &mut sim.world, set, wall };
    let at_door = |f: &Found, p: &Seen, far: f32| f.spots.iter().any(|d| super::passages::near(*d, (p.place, p.feet), far));
    let inside = |f: &Found, p: &Seen| p.place == Place::Interior(f.cell.0);

    // The operator's asks.
    let asked: Vec<String> = ASKED.lock().map(|mut a| std::mem::take(&mut *a)).unwrap_or_default();
    for words in asked {
        let args: Vec<&str> = words.split_whitespace().collect();
        let Some(i) = args.get(1).and_then(|n| houses.iter().position(|h| h.def.name.eq_ignore_ascii_case(n))) else {
            reply(format!("no house {:?} (houses lists them); {USAGE}", args.get(1).copied().unwrap_or("")));
            continue;
        };
        let name = houses[i].def.name.clone();
        match (args[0].to_ascii_lowercase().as_str(), args.len()) {
            ("info", 2) => {
                reply(line_of(&houses[i], wall, set, &round.chars.characters.banks, &|a| round.name_of(a, &players)));
                if let Some(o) = &houses[i].owned {
                    reply(format!("  guests: {}", if o.guests.is_empty() { "none".to_string() } else { o.guests.iter().map(|g| round.name_of(*g, &players)).collect::<Vec<_>>().join(", ") }));
                }
            }
            ("give", 3) => match (named(args[2], &players), houses[i].owned.is_some()) {
                (_, true) => reply(format!("{name} has an owner: house evict {name} first")),
                (None, _) => reply(format!("no player {:?} in the world", args[2])),
                (Some(p), _) => {
                    round.own(&mut houses[i], p.public, "give", "given by the operator".into());
                    round.say(p.s, "given-bank", &[("name", &houses[i].found.as_ref().map_or(name.clone(), |f| f.title.clone())), ("days", &set.upkeep_days)]);
                    reply(format!("{name} is {}'s", p.name));
                }
            },
            ("evict", 2) => match round.free(&mut houses[i], lost, "evict") {
                Some((owner, moved)) => {
                    if let Some(p) = players.iter().find(|p| p.public == owner) {
                        round.say(p.s, "lost-server", &[("name", &houses[i].found.as_ref().map_or(name.clone(), |f| f.title.clone())), ("days", &set.lost_days)]);
                    }
                    reply(format!("{name} is free again; {moved} items to the lost and found of character {owner}"));
                }
                None => reply(format!("{name} has no owner")),
            },
            ("paid", 3) => match (args[2].parse::<i64>().ok().filter(|d| (-3650..=3650).contains(d)), houses[i].owned.as_mut()) {
                (Some(days), Some(o)) => {
                    o.paid_until = wall + days * DAY;
                    let o = o.clone();
                    round.put(&name, &o);
                    round.log(&name, 0, "paid-set", format!("{days} days from now, by the operator"));
                    reply(format!("{name} is paid until {days} days from now"));
                }
                (None, _) => reply("house paid <name> <days>, a whole number (negative: that long ago)"),
                (_, None) => reply(format!("{name} has no owner")),
            },
            ("log", 2 | 3) => {
                let n = args.get(2).and_then(|n| n.parse::<usize>().ok()).unwrap_or(20).clamp(1, 200);
                match round.chars.characters.store() {
                    Some(s) => {
                        let def = name.clone();
                        s.read(move |db| match nvf_store::property_log_in(db, &def, n) {
                            Ok(rows) if rows.is_empty() => super::admin::reply(format!("{def}: nothing in its log")),
                            Ok(rows) => {
                                for r in rows.iter().rev() {
                                    super::admin::reply(format!("{def}: {} s ago, character {}: {} ({})", (now_secs() - r.at).max(0), r.character, r.action, r.detail));
                                }
                            }
                            Err(e) => super::admin::reply(format!("{def}: its log could not be read: {e}")),
                        });
                    }
                    None => reply("no database"),
                }
            }
            _ => reply(USAGE),
        }
    }

    // The houses asked to buy at their doors.
    for (s, id) in buys {
        let Some(p) = players.iter().find(|p| p.s == s) else { continue };
        let title = |h: &House| h.found.as_ref().map_or(h.def.name.clone(), |f| f.title.clone());
        let Some(i) = Some(usize::from(id)).filter(|i| houses.get(*i).and_then(|h| h.found.as_ref()).is_some_and(|f| at_door(f, p, DOOR_REACH))) else {
            round.say(s, "not-at-door", &[]);
            continue;
        };
        if let Some(o) = &houses[i].owned {
            round.say(s, "locked", &[("name", &title(&houses[i])), ("owner", &round.name_of(o.owner, &players))]);
            continue;
        }
        if houses.iter().filter(|h| h.owned.as_ref().is_some_and(|o| o.owner == p.public)).count() >= set.max_houses {
            round.say(s, "limit", &[("max", &set.max_houses)]);
            continue;
        }
        let price = houses[i].def.price;
        if !round.take_caps(s, price, "house-buy") {
            round.say(s, "no-caps", &[("caps", &price)]);
            continue;
        }
        round.own(&mut houses[i], p.public, "buy", format!("{price} caps, by {}", p.name));
        round.say(s, "bought-bank", &[("name", &title(&houses[i])), ("caps", &price), ("days", &set.upkeep_days)]);
    }

    // Upkeep: what is due from the house's account; a house not paid past its grace is free
    // again.
    for hs in houses.iter_mut() {
        let caps = round.charge(hs);
        if let Some(p) = hs.owned.as_ref().filter(|_| caps > 0).and_then(|o| players.iter().find(|p| p.public == o.owner)) {
            round.say(p.s, "charged", &[("name", &hs.found.as_ref().map_or(hs.def.name.clone(), |f| f.title.clone())), ("caps", &caps), ("left", &round.balance(p.public, &hs.def.name))]);
        }
        let over = hs.owned.as_ref().is_some_and(|o| due(wall, o.paid_until, set.grace_days) == Due::Over);
        if !over {
            continue;
        }
        if let Some((owner, _)) = round.free(hs, lost, "unpaid") {
            if let Some(p) = players.iter().find(|p| p.public == owner) {
                round.say(p.s, "lost-unpaid", &[("name", &hs.found.as_ref().map_or(hs.def.name.clone(), |f| f.title.clone())), ("days", &set.lost_days)]);
            }
        }
    }
    // A lost and found not claimed in time goes.
    let late: Vec<u32> = lost.iter().filter(|(_, until)| **until < wall).map(|(a, _)| *a).collect();
    for account in late {
        lost.remove(&account);
        round.expire(account);
    }
    // A player just come in is told what is due and what waits for it.
    greeted.retain(|s| sessions.live(*s));
    for p in &players {
        if !greeted.insert(p.s) {
            continue;
        }
        for hs in houses.iter().filter(|h| h.owned.as_ref().is_some_and(|o| o.owner == p.public)) {
            let (Some(o), Some(f)) = (&hs.owned, &hs.found) else { continue };
            match standing(wall, o.paid_until, set, hs.def.upkeep, round.balance(p.public, &hs.def.name)) {
                (true, n) => round.say(p.s, "unpaid", &[("name", &f.title), ("days", &n)]),
                (false, n) if n <= REMIND_DAYS && hs.def.upkeep > 0 => round.say(p.s, "due-soon", &[("name", &f.title), ("days", &n)]),
                _ => {}
            }
        }
        if let Some(until) = lost.get(&p.public) {
            round.say(p.s, "things-wait", &[("days", &((until - wall + DAY - 1).div_euclid(DAY)).max(0))]);
        }
    }

    // Who may come in and who may take, each house; the doors kept shut.
    let mut shared = Shared::default();
    for (i, hs) in houses.iter().enumerate() {
        let Some(f) = &hs.found else { continue };
        if shut(round.world, f) {
            info!("housing: {}: its doors' locks were not as the houses keep them: set again", hs.def.name);
        }
        for d in &f.doors {
            shared.doors.insert(*d, i);
        }
        let owner = hs.owned.as_ref().and_then(|o| players.iter().find(|p| p.public == o.owner));
        let owner_home = owner.is_some_and(|o| inside(f, o) || at_door(f, o, OWNER_NEAR));
        let (enter, take) = (shared.enter.entry(i).or_default(), shared.take.entry(i).or_default());
        for p in &players {
            let v = Visitor {
                owner: hs.owned.as_ref().is_some_and(|o| o.owner == p.public),
                admin: p.admin,
                guest: hs.owned.as_ref().is_some_and(|o| o.guests.contains(&p.public)),
                party: owner.is_some_and(|o| o.s != p.s && parties.together(o.s, p.s)),
            };
            if may_enter(v, hs.owned.is_some(), owner_home) {
                enter.insert(p.s);
            }
            if may_take(v, set.guests_take) {
                take.insert(p.s);
            }
        }
        if let Some(o) = &hs.owned {
            shared.cells.insert(f.cell, i);
            let exits = f.inner.iter().filter_map(|d| round.world.placed.get(*d).map(|p| p.pos)).collect();
            shared.homes.insert(f.cell, (o.owner, exits, f.title.clone()));
        }
    }
    // A house with an owner never resets (module notes).
    round.world.set_kept_cells(shared.cells.keys().copied());

    // The doors each player passes, told when they change (and once to a new session).
    told.retain(|s, _| sessions.live(*s));
    for p in &players {
        let doors: Vec<u32> = houses.iter().enumerate().filter(|(i, _)| shared.enter.get(i).is_some_and(|e| e.contains(&p.s))).filter_map(|(_, h)| h.found.as_ref()).flat_map(|f| f.doors.iter().map(|d| d.0)).take(repl::HOUSE_DOORS_MAX).collect();
        if told.get(&p.s) != Some(&doors) {
            link.send_to(p.s, repl::pack_house(&repl::House::Doors { doors: doors.clone() }));
            told.insert(p.s, doors);
        }
    }

    // Each house as each player reads it at its door, told when it changes.
    cards.retain(|(s, _), _| sessions.live(*s));
    for (i, hs) in houses.iter().enumerate() {
        let Some(f) = &hs.found else { continue };
        let owner_name = hs.owned.as_ref().map(|o| round.name_of(o.owner, &players));
        let account = hs.owned.as_ref().map_or(0, |o| round.balance(o.owner, &hs.def.name));
        for p in &players {
            let card = card_of(i, hs, f, set, wall, p.public, owner_name.as_deref(), hs.owned.as_ref().and_then(|o| players.iter().find(|q| q.public == o.owner)).is_some_and(|o| o.s != p.s && parties.together(o.s, p.s)), account);
            if cards.get(&(p.s, i)) != Some(&card) {
                link.send_to(p.s, repl::pack_house(&repl::House::Card(card.clone())));
                cards.insert((p.s, i), card);
            }
        }
    }

    // Whoever is inside and may not be: outside by the door (module notes).
    put_out.retain(|s, _| sessions.live(*s));
    let mut still = BTreeSet::new();
    for (i, hs) in houses.iter_mut().enumerate() {
        let Some(f) = hs.found.clone() else { continue };
        let flush = std::mem::take(&mut hs.flush);
        for p in players.iter().filter(|p| inside(&f, p)) {
            if shared.enter.get(&i).is_some_and(|e| e.contains(&p.s)) {
                welcome.insert(p.s);
                leaving.remove(&p.s);
                still.insert(p.s);
                continue;
            }
            if welcome.contains(&p.s) && !flush {
                still.insert(p.s);
                let since = *leaving.entry(p.s).or_insert_with(|| {
                    round.say(p.s, "leave-soon", &[("name", &f.title), ("seconds", &(GUEST_LEAVE as i64))]);
                    now
                });
                if now - since < GUEST_LEAVE {
                    continue;
                }
            }
            if put_out.get(&p.s).is_some_and(|at| now - at < PUT_OUT_EVERY) {
                continue;
            }
            put_out.insert(p.s, now);
            welcome.remove(&p.s);
            leaving.remove(&p.s);
            let (world, interior, pos, yaw) = f.out;
            let place = if interior != 0 { Place::Interior(interior) } else { Place::Exterior(world) };
            vet.authority.expect(p.s, place, pos, now);
            link.send_to(p.s, repl::pack_life(&repl::Life::SpawnAt { world, interior, pos, yaw, kit: Vec::new() }));
            round.say(p.s, "out", &[("name", &f.title)]);
            info!("housing: {} put outside {} (it may not be there)", p.name, hs.def.name);
        }
    }
    welcome.retain(|s| still.contains(s));
    leaving.retain(|s, _| still.contains(s));

    // The owner come to its house's door is told what is due, once an approach.
    near.retain(|(s, _)| sessions.live(*s));
    for (i, hs) in houses.iter().enumerate() {
        let Some(f) = &hs.found else { continue };
        for p in &players {
            if !at_door(f, p, DOOR_REACH) {
                near.remove(&(p.s, i));
                continue;
            }
            if !near.insert((p.s, i)) {
                continue;
            }
            // Whose it is and what it costs is the door's panel (§26.119), no line of
            // words; only the owner behind with its upkeep is told so.
            if let Some(o) = hs.owned.as_ref().filter(|o| o.owner == p.public) {
                if let Due::Grace(n) = due(wall, o.paid_until, set.grace_days) {
                    round.say(p.s, "unpaid", &[("name", &f.title), ("days", &n)]);
                }
            }
        }
    }

    let lines: Vec<String> = houses.iter().map(|hs| line_of(hs, wall, set, &round.chars.characters.banks, &|a| round.name_of(a, &players))).collect();
    if let Ok(mut s) = SHOWN.lock() {
        *s = lines;
    }
    *SHARED.write().unwrap_or_else(|e| e.into_inner()) = Some(shared);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_houses_file_reads_its_rules_and_houses() {
        let (set, defs) = parse("[housing]\ngrace-days = 3\nguests_take = 'on'\n\n[shack]\ndoor = 'GSShackDoor'\ndoors = ['BackDoor', 'FalloutNV.esm:0010ABCD']\nname = 'The Shack'\nprice = 5000\nupkeep = 250\n\n[hut]\ndoor = '0010AAAA'\n").unwrap();
        assert_eq!(set, Settings { grace_days: 3, guests_take: true, ..Settings::default() });
        assert_eq!(defs.len(), 2);
        assert_eq!(defs[0], Def { name: "shack".into(), door: "GSShackDoor".into(), doors: vec!["BackDoor".into(), "FalloutNV.esm:0010ABCD".into()], cell: None, title: Some("The Shack".into()), price: 5000, upkeep: 250 });
        assert_eq!((defs[1].price, defs[1].upkeep, defs[1].title.clone()), (0, 0, None));
        assert_eq!(parse("").unwrap(), (Settings::default(), Vec::new()));
    }

    /// The template names the rules at their defaults and the three houses to try.
    #[test]
    fn the_template_is_the_defaults() {
        let (rules, houses) = parse(include_str!("../../../../../tools/online/server/housing/housing.toml")).expect("the template is read");
        assert_eq!(rules, Settings::default());
        let named: Vec<(&str, &str, i64, i64)> = houses.iter().map(|d| (d.name.as_str(), d.door.as_str(), d.price, d.upkeep)).collect();
        assert_eq!(
            named,
            [
                ("gs-shack", "FalloutNV.esm:00125BB1", 2000, 100),
                ("windfarm-shack", "FalloutNV.esm:00155951", 3000, 150),
                ("harper-shack", "FalloutNV.esm:00154AB8", 5000, 250),
            ]
        );
    }

    #[test]
    fn a_houses_file_refuses_what_cannot_run() {
        assert!(parse("[shack]\nprice = 5\n").unwrap_err().contains("no door"));
        assert!(parse("[shack]\ndoor = 'A'\n[Shack]\ndoor = 'B'\n").unwrap_err().contains("name of its own"));
        assert!(parse("[shack]\ndoor = 'A'\nprice = -1\n").unwrap_err().contains("caps"));
        assert!(parse("[shack]\ndoor = 'A'\nrent = 1\n").unwrap_err().contains("unknown key"));
        assert!(parse("[housing]\nmax-houses = 0\n").unwrap_err().contains("max-houses"));
        assert!(parse("[housing]\nweeks = 1\n").unwrap_err().contains("unknown key"));
    }

    /// The owner always; a guest or a party member only with the owner at home; nobody
    /// into a house for sale but an admin; only the owner takes, unless the rule lets
    /// the guests.
    #[test]
    fn who_comes_in_and_who_takes() {
        let (owner, guest, party, admin, other) = (Visitor { owner: true, ..Default::default() }, Visitor { guest: true, ..Default::default() }, Visitor { party: true, ..Default::default() }, Visitor { admin: true, ..Default::default() }, Visitor::default());
        assert!(may_enter(owner, true, false) && may_enter(owner, true, true));
        assert!(may_enter(guest, true, true) && !may_enter(guest, true, false));
        assert!(may_enter(party, true, true) && !may_enter(party, true, false));
        assert!(!may_enter(other, true, true));
        assert!(may_enter(admin, false, false) && !may_enter(guest, false, true) && !may_enter(other, false, false));
        assert!(may_take(owner, false) && may_take(admin, false));
        assert!(!may_take(guest, false) && !may_take(party, false) && !may_take(other, true));
        assert!(may_take(guest, true) && may_take(party, true));
    }

    #[test]
    fn upkeep_is_paid_in_grace_or_over() {
        let paid = 100 * DAY;
        assert_eq!(due(paid - 3 * DAY, paid, 7), Due::Paid(3));
        assert_eq!(due(paid - 1, paid, 7), Due::Paid(1));
        assert_eq!(due(paid, paid, 7), Due::Paid(0));
        assert_eq!(due(paid + 1, paid, 7), Due::Grace(7));
        assert_eq!(due(paid + 6 * DAY + 1, paid, 7), Due::Grace(1));
        assert_eq!(due(paid + 7 * DAY + 1, paid, 7), Due::Over);
        assert_eq!(due(paid + 1, paid, 0), Due::Over);
    }

    /// The account pays nothing before its time, then what is behind, as far as it goes; a
    /// house with no upkeep never falls behind.
    #[test]
    fn the_account_pays_what_is_due_as_far_as_it_goes() {
        let (week, now) = (7 * DAY, 1000 * DAY);
        assert_eq!(charge_plan(now, now + 1, week, 250, 5000), None);
        assert_eq!(charge_plan(now, now, week, 250, 5000), None);
        assert_eq!(charge_plan(now, now - 1, week, 250, 5000), Some((1, now - 1 + week)));
        // Ten days behind: two periods, or the one it has caps for.
        assert_eq!(charge_plan(now, now - 10 * DAY, week, 250, 5000), Some((2, now + 4 * DAY)));
        assert_eq!(charge_plan(now, now - 10 * DAY, week, 250, 499), Some((1, now - 3 * DAY)));
        assert_eq!(charge_plan(now, now - 10 * DAY, week, 250, 249), None);
        assert_eq!(charge_plan(now, now - 10 * DAY, week, 0, 0), Some((2, now + 4 * DAY)));
        // Whole periods behind to the second: that many.
        assert_eq!(charge_plan(now, now - week, week, 250, 5000), Some((1, now)));
    }

    /// The days a house is paid for count what its account pays; one behind has its grace.
    #[test]
    fn a_house_stands_paid_with_its_account_counted() {
        let (set, now) = (Settings::default(), 1000 * DAY);
        assert_eq!(standing(now, now + 3 * DAY, &set, 250, 0), (false, 3));
        assert_eq!(standing(now, now + 3 * DAY, &set, 250, 749), (false, 17));
        assert_eq!(standing(now, now + 3 * DAY, &set, 0, 0), (false, 3));
        assert_eq!(standing(now, now - DAY, &set, 250, 100), (true, 6));
        assert_eq!(standing(now, now - 8 * DAY, &set, 250, 0), (true, 0));
    }

    #[test]
    fn a_player_is_named_whole_or_by_its_start() {
        let seen = |n: u8, name: &str| Seen { s: SessionId::new(n, 1), public: u32::from(n), name: name.into(), place: Place::Exterior(1), feet: [0.0; 3], admin: false };
        let players = vec![seen(1, "Ann"), seen(2, "Annabel"), seen(3, "Bob")];
        assert_eq!(named("ann", &players).map(|p| p.public), Some(1));
        assert_eq!(named("anna", &players).map(|p| p.public), Some(2));
        assert_eq!(named("an", &players).map(|p| p.public), None);
        assert_eq!(named("", &players).map(|p| p.public), None);
    }
}
