//! Characters kept by an online server (private fork, docs/design/online-server.md §5.3,
//! §16, phase P7, D7).
//!
//! - **The server** opens its database (`nvf_store`, `server.sqlite3` in its home) at
//!   start, on a thread of its own (`nvf_store::StoreThread`: reads and writes queued,
//!   committed in batches, never on the frame). When a player asks (a part of `total` 0
//!   from it), it looks its character up by the player's name and, when the read comes
//!   back, sends it in parts (`net::Progress::CharacterPart`), or a part of `total` 0: none
//!   is kept. A character a player sends is checked (it reads back as a co-op player
//!   record) and kept, replacing the last: its level and XP as columns, its inventory as
//!   rows of `items` ([`split_items`]), the rest as JSON; each is logged in the database's
//!   audit.
//! - **The client** asks every [`ASK_EVERY`] until the server answers (a request sent
//!   when the player joins may come before its game takes it), puts the character it is
//!   sent on its own player (`fnv_game::coop::CoopPlayer::put_on_game`), or keeps the one
//!   it has when none is kept, and only then sends its own: [`SAVE_EVERY`] after, every
//!   [`SAVE_EVERY`] while it plays, and once more as it leaves (the game quits or goes to
//!   the main menu, [`send_on_leaving`]), so a new client's fresh character never replaces
//!   a kept one and a leaving player loses nothing of its last minute.
//! - **What is sent**: `CoopPlayer::copy_of_player` as JSON, in parts (`nvf_coop::parts`:
//!   compressed, limited in count, size and inflation).
//! - **Names**: none is kept under the default name ([`DEFAULT_NAME`]) or a name another
//!   player here has, and a client that cannot put its kept character on sends none that
//!   run (the review of 2026-11-27).
//!
//! - **No dupes through the server's own moves** (P6): the server keeps each player's item
//!   counts as last kept (or sent to it) and the moves it made of that player's items since
//!   (`Kept::moved`: a put in or a take from a shared container, `coop::stash`; an item it
//!   picked up from the ground, `replication`). A character sent with more of an item the
//!   server took from it than that leaves (`clamp_to_ledger`) is kept with the excess taken
//!   off, logged: a put in a container and the same item still in the inventory is one
//!   item, not two.
//!
//! - **Barter and crafting** are made by the server (`coop::trade`): their moves go in the
//!   ledger too.
//!
//! - **The server keeps the character on the player's stand-in** (server authority, stage
//!   0, online-server.md §25): a character read back or sent is put on the player's actor
//!   in the server's world (`CoopPlayer::put_on_actor`, once the actor exists), with each
//!   part from its owner (`coop::ownership`: stage 0, the position the server's, the rest
//!   the client's). The level, XP, perks and the rest of [`fnv_game::coop::Character`]
//!   have no place on an actor that is not the game's own player: the server keeps them
//!   beside it ([`Kept::last`]). The server saves each player itself from its stand-in
//!   every [`SAVE_EVERY`], as it leaves (before its stand-in goes) and when the server
//!   stops (audit "save-server"), each through the ledger as a client's.
//!
//! Not yet [design, P6's later steps]: the server's own inventories, from which every one
//! of a client's items would come (a body's loot and a quest's reward are still its own
//! game's: its copy decides what it gained there).

use super::Coop;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_coop::net;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often a client sends its character, and how long after it is ready.
pub const SAVE_EVERY: Duration = Duration::from_secs(60);
/// How often a client asks for its character until the server answers.
pub const ASK_EVERY: Duration = Duration::from_secs(3);

/// A read the server queued for a player's request: who asked, under which name, whether
/// it is the player's first this visit, and where the answer comes.
struct Lookup {
    id: u8,
    name: String,
    first: bool,
    answer: Mutex<Receiver<nvf_store::Loaded>>,
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Kept {
    /// The server's database, on its thread.
    store: Option<nvf_store::StoreThread>,
    store_tried: bool,
    /// The server: players whose request was answered (or is being read), by id.
    answered: std::collections::BTreeSet<u8>,
    /// The server: reads under way.
    lookups: Vec<Lookup>,
    /// Parts heard, by sender (`nvf_coop::parts`: limited in count, size and inflation).
    parts: nvf_coop::parts::Reassembly,
    /// Heard, for [`keep_characters`].
    pub heard: Vec<(u8, net::Progress)>,
    /// The client: the server answered (a character put on, or none kept), and when this
    /// client last sent its own.
    ready: Option<Instant>,
    sent: Option<Instant>,
    asked: Option<Instant>,
    serial: u32,
    /// The client: the kept character could not be put on; this run sends none, so the
    /// kept one is not replaced by a fresh one.
    broken: bool,
    /// The client: its character went as it left.
    sent_leaving: bool,
    /// The server: the containers the database keeps, read at start, for `coop::stash`.
    kept_containers: Option<Vec<(String, Vec<nvf_store::ItemRow>)>>,
    /// The server: players with no character kept here, for `coop::life`'s first join.
    new_here: Vec<u8>,
    /// The server: players whose kept character came back, with where it was last (cell,
    /// feet, yaw), for `coop::life` to put them there.
    returning: Vec<(u8, FormId, [f32; 3], f32)>,
    /// The server: players whose character may be kept (one came back, or its sheet was
    /// taken), and those making one (`coop::creation`).
    keeps: std::collections::BTreeSet<u8>,
    making: std::collections::BTreeSet<u8>,
    /// The client: the server keeps no character for its account: one is made first
    /// (`coop::creation`).
    to_make: bool,
    /// The server: each player's item counts as last kept or sent, and the server's own
    /// moves of its items since (module notes, [`Kept::moved`]).
    ledger: std::collections::BTreeMap<u8, Ledger>,
    /// The server: each player's character as last kept (read back, or sent and composed
    /// with the server's parts), its account's name, and whether it is still to be put on
    /// the player's stand-in (module notes).
    last: std::collections::BTreeMap<u8, Last>,
    /// The server: players who left, their characters as their stand-ins had them then.
    leaving: Vec<(u8, Option<fnv_game::coop::CoopPlayer>)>,
    /// The server: when it last saved its players itself.
    saved_at: Option<Instant>,
}

/// A player's character as the server last kept it ([`Kept::last`]).
pub(super) struct Last {
    name: String,
    player: fnv_game::coop::CoopPlayer,
    to_put: bool,
}

/// A player's items as the server last kept or sent them (form, count), and the server's
/// own moves of them since (form, count: + in, - out).
#[derive(Default, Clone, Debug, PartialEq)]
pub(super) struct Ledger {
    base: std::collections::BTreeMap<u32, i32>,
    moves: std::collections::BTreeMap<u32, i32>,
}

impl Ledger {
    fn of(inv: Option<&fnv_sim::Inventory>) -> Ledger {
        let mut base = std::collections::BTreeMap::new();
        for (form, _, count) in inv.into_iter().flat_map(|i| i.groups()) {
            *base.entry(form.0).or_default() += count;
        }
        Ledger { base, moves: Default::default() }
    }
}

/// What a character sent with `inv` may hold of each item the server took from the player
/// since `ledger`'s counts (module notes): for each such item, its count then plus the
/// server's moves since; the excess is taken off `inv`. Returns (form, taken off).
pub(super) fn clamp_to_ledger(ledger: &Ledger, inv: &mut fnv_sim::Inventory) -> Vec<(u32, i32)> {
    let mut off = Vec::new();
    for (&form, &moved) in ledger.moves.iter().filter(|(_, m)| **m < 0) {
        let allowed = (ledger.base.get(&form).copied().unwrap_or(0) + moved).max(0);
        let has = inv.count(FormId(form));
        if has > allowed {
            let n = inv.remove(FormId(form), has - allowed);
            off.push((form, n));
        }
    }
    off
}

impl Kept {
    /// The server moved `count` of player `id`'s item `form` (+ to it, - from it), for its
    /// ledger (module notes).
    pub(super) fn moved(&mut self, id: u8, form: u32, count: i32) {
        if let Some(l) = self.ledger.get_mut(&id) {
            *l.moves.entry(form).or_default() += count;
        }
    }

    /// What the server knows player `id` holds of item `form`: its count as last kept plus
    /// the server's moves since (`None`: no ledger for it).
    pub(super) fn ledger_count(&self, id: u8, form: u32) -> Option<i32> {
        let l = self.ledger.get(&id)?;
        Some(l.base.get(&form).copied().unwrap_or(0) + l.moves.get(&form).copied().unwrap_or(0))
    }

    /// The server: player `id` left; `copy` is its character as its stand-in had it (read
    /// before the stand-in goes), saved by [`keep_characters`].
    pub(super) fn left(&mut self, id: u8, copy: Option<fnv_game::coop::CoopPlayer>) {
        if self.keeps.contains(&id) && self.last.contains_key(&id) {
            self.leaving.push((id, copy));
        }
    }

    /// The server's database, once open.
    pub(super) fn store(&self) -> Option<&nvf_store::StoreThread> {
        self.store.as_ref()
    }

    /// The server: whether player `id` is making a character (its sheet is wanted).
    pub(super) fn waits_for_sheet(&self, id: u8) -> bool {
        self.making.contains(&id)
    }

    /// The server: player `id`'s sheet was taken: its character is kept from now on, and
    /// it starts at the first-join point (`coop::life`).
    pub(super) fn made_here(&mut self, id: u8) {
        self.making.remove(&id);
        self.keeps.insert(id);
        self.new_here.push(id);
    }

    /// The client: a character is to be made before anything is kept.
    pub(super) fn to_make(&self) -> bool {
        self.to_make
    }

    /// The client: its character is known (made here, or the server's kept one came), or
    /// it never will be (the kept one did not read).
    pub(super) fn made_or_kept(&self) -> bool {
        self.ready.is_some() || self.broken
    }

    /// The client: the server took the new character: it is kept from now on.
    pub(super) fn made(&mut self) {
        self.to_make = false;
        self.ready = Some(Instant::now());
    }

    /// The players new here since last asked (`coop::life`).
    pub(super) fn take_new_here(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.new_here)
    }

    /// The players back since last asked, with where they were (`coop::life`).
    pub(super) fn take_returning(&mut self) -> Vec<(u8, FormId, [f32; 3], f32)> {
        std::mem::take(&mut self.returning)
    }

    /// The containers the database keeps (once, after it opened).
    pub(super) fn take_kept_containers(&mut self) -> Option<Vec<(String, Vec<nvf_store::ItemRow>)>> {
        self.kept_containers.take()
    }
}

/// The database's path: `server.sqlite3` in the home this game runs with.
fn store_path() -> Option<std::path::PathBuf> {
    fnv_install::EngineHome::user().map(|h| h.root.join("server.sqlite3"))
}

/// `bytes` as the parts of `serial` for player `to` (`nvf_coop::parts`).
fn parts(to: u8, serial: u32, bytes: &[u8]) -> Vec<net::Progress> {
    let chunks = nvf_coop::parts::pack(bytes);
    let total = chunks.len() as u16;
    chunks.into_iter().enumerate().map(|(i, c)| net::Progress::CharacterPart { to, serial, index: i as u16, total, bytes: c }).collect()
}

/// The name `--coop-name` gives when none is chosen: shared by every such player, so no
/// character is kept under it [design: the review of 2026-11-27; accounts, A1, end it].
pub const DEFAULT_NAME: &str = "Courier";

/// A character as the database keeps it: its inventory taken out as rows (one per
/// inventory group: form, count and what sets the group apart), level and XP beside it,
/// the rest as JSON (§16.2).
pub fn split_items(mut player: fnv_game::coop::CoopPlayer) -> nvf_store::CharacterRow {
    let items = player
        .actor
        .inventory
        .take()
        .map(|inv| {
            inv.groups()
                .map(|(form, e, count)| nvf_store::ItemRow { form: form.0, count, condition: e.condition, owner: e.owner.map(|o| o.0), equipped: e.equipped, mods: e.mods, live: e.live })
                .collect()
        })
        .unwrap_or_default();
    nvf_store::CharacterRow {
        level: i64::from(player.character.level.unwrap_or(0)),
        xp: player.character.xp,
        state: serde_json::to_vec(&player).unwrap_or_default(),
        items,
        account: None,
    }
}

/// A kept character as a client takes it: its items put back in its inventory. A row
/// kept before items were rows (schema 1) has its inventory in its state, which stands.
pub fn join_items(row: &nvf_store::CharacterRow) -> Result<fnv_game::coop::CoopPlayer, String> {
    let mut player: fnv_game::coop::CoopPlayer = serde_json::from_slice(&row.state).map_err(|e| e.to_string())?;
    if player.actor.inventory.is_none() {
        let mut inv = fnv_sim::Inventory::new();
        for i in &row.items {
            let extra = fnv_sim::inventory::Extra { condition: i.condition, owner: i.owner.map(FormId), equipped: i.equipped, mods: i.mods, live: i.live };
            inv.add_extra(FormId(i.form), i.count, extra);
        }
        player.actor.inventory = Some(inv);
    }
    Ok(player)
}

/// The server's database, opened once, on its thread.
fn open_store(k: &mut Kept) {
    if k.store_tried {
        return;
    }
    k.store_tried = true;
    match store_path().map(|p| (nvf_store::Store::open(&p), p)) {
        Some((Ok(s), p)) => {
            info!("characters: the server's database is {} ({} characters kept), written on a thread of its own", p.display(), s.characters().map_or(0, |c| c.len()));
            match s.items_of_kind(nvf_store::OWNER_CONTAINER) {
                Ok(c) => k.kept_containers = Some(c),
                Err(e) => error!("characters: the containers kept could not be read: {e}"),
            }
            k.store = Some(nvf_store::StoreThread::spawn(s));
        }
        Some((Err(e), p)) => error!("characters: the server's database {} could not be opened: {e}", p.display()),
        None => error!("characters: no home folder for the server's database"),
    }
}

/// This client's character, copied in the played world (`nvf_play::script::with_world`:
/// outside it the runtime holds a stand-in with no player), as parts for the server.
fn own_parts(k: &mut Kept, rt: &mut nvf_play::script::Runtime, sim: Option<&mut nvf_play::sim::SimState>) -> Vec<net::Progress> {
    let copy = sim.and_then(|sim| nvf_play::script::with_world(rt, sim, |rt| fnv_game::coop::CoopPlayer::copy_of_player(&rt.game, 2)));
    let Some(p) = copy else {
        warn!("characters: this player's character could not be copied");
        return Vec::new();
    };
    let bytes = serde_json::to_vec(&p).unwrap_or_default();
    k.serial = k.serial.wrapping_add(1);
    info!("characters: this player's character sent to the server ({} bytes before packing)", bytes.len());
    parts(0, k.serial, &bytes)
}

/// This game is a client of an online server (its host's state carries `SERVER`).
pub(super) fn server_client(coop: &Coop) -> bool {
    coop.link.as_ref().is_some_and(|l| !l.is_host()) && coop.peers.get(&0).and_then(|p| p.samples.back()).is_some_and(|&(_, s)| s.more & net::more_flag::SERVER != 0)
}

/// Put `p` on stand-in `r` (module notes), keeping what the stand-in itself sets on its
/// actor (`coop::stand_ins`: its AI off, sneaking as its player, a test's ghost).
fn put_on_stand_in(g: &mut fnv_game::Game, r: FormId, p: &fnv_game::coop::CoopPlayer) -> Result<(), String> {
    let own = g.extra.get(&r).map(|x| (x.ai_off, x.ghost, x.force_sneak));
    p.put_on_actor(g, r)?;
    if let Some((ai_off, ghost, sneak)) = own {
        let x = g.extra.entry(r).or_default();
        (x.ai_off, x.ghost, x.force_sneak) = (ai_off, ghost, sneak);
    }
    Ok(())
}

/// The server's copy of a player's character from its stand-in `r`, or `None` when
/// there is none to read.
pub(super) fn copy_of_stand_in(rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, r: FormId) -> Option<fnv_game::coop::CoopPlayer> {
    nvf_play::script::with_world(rt, sim, |rt| fnv_game::coop::CoopPlayer::copy_of_actor(&rt.game, r, 2))
}

/// The server saves player `id` itself (module notes): its last kept character with the
/// server's parts from `server` (its stand-in's copy; none: as last kept), held to its
/// ledger.
fn save_by_server(store: &nvf_store::StoreThread, ledger: Option<&Ledger>, last: &mut Last, server: Option<&fnv_game::coop::CoopPlayer>, why: &str) {
    let mut player = match server {
        Some(s) => super::ownership::compose(s, &last.player),
        None => last.player.clone(),
    };
    if let (Some(l), Some(inv)) = (ledger, player.actor.inventory.as_mut()) {
        for (form, n) in clamp_to_ledger(l, inv) {
            warn!("characters: {}'s character on the server holds {n} more of {form:#010X} than its ledger leaves: saved without them", last.name);
            store.audit("dupe", &last.name, &format!("{n} of {form:#010X} taken off (server's save)"));
        }
    }
    last.player = player.clone();
    let name = last.name.clone();
    let row = nvf_store::CharacterRow { account: Some(name.clone()), ..split_items(player) };
    info!("characters: the server saves {name}'s character ({why}: {} bytes, {} item rows, level {}, {} XP)", row.state.len(), row.items.len(), row.level, row.xp);
    store.audit("save-server", &name, &format!("{why}: {} bytes, {} item rows", row.state.len(), row.items.len()));
    store.save_character(&name, row);
}

/// The server saves every player it keeps a character for, from their stand-ins.
fn save_all_by_server(coop: &mut Coop, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, why: &str) {
    let actors: Vec<(u8, Option<FormId>)> = coop.peers.iter().map(|(id, p)| (*id, p.actor)).collect();
    save_these_by_server(&mut coop.characters, &actors, rt, sim, why);
}

/// [`save_all_by_server`] of the players `actors` names, with their stand-ins.
fn save_these_by_server(k: &mut Kept, actors: &[(u8, Option<FormId>)], rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, why: &str) {
    let Some(store) = k.store.as_ref() else { return };
    for &(id, actor) in actors {
        let Some(last) = k.last.get_mut(&id).filter(|_| k.keeps.contains(&id)) else { continue };
        // A character not yet on its stand-in is not read back from it.
        let server = actor.filter(|_| !last.to_put).and_then(|r| copy_of_stand_in(rt, sim, r));
        save_by_server(store, k.ledger.get(&id), last, server.as_ref(), why);
    }
}

/// Each frame (module notes).
pub fn keep_characters(mut coop: ResMut<Coop>, mut script: Option<ResMut<nvf_play::script::ScriptState>>, mut sim: Option<ResMut<nvf_play::sim::SimState>>) {
    let coop = &mut *coop;
    let Some(link) = coop.link.as_ref() else {
        coop.characters = Kept::default();
        return;
    };
    let server = super::server();
    let host = link.is_host();
    let heard = std::mem::take(&mut coop.characters.heard);
    let mut out: Vec<net::Progress> = Vec::new();
    if server && host {
        let k = &mut coop.characters;
        open_store(k);
        let Some(store) = k.store.as_ref() else { return };
        for e in store.errors() {
            error!("characters: the database: {e}");
        }
        // A player that left asks again when it comes back; its parts and reads are dropped.
        k.answered.retain(|id| coop.peers.contains_key(id));
        k.parts.retain(|id| coop.peers.contains_key(&id));
        k.lookups.retain(|l| coop.peers.contains_key(&l.id));
        k.keeps.retain(|id| coop.peers.contains_key(id));
        k.making.retain(|id| coop.peers.contains_key(id));
        // Characters players sent, and their requests. A character is its account's and goes
        // by its name (`coop::accounts`, one session an account): a player logged in to
        // none keeps nothing.
        for (id, what) in heard {
            let net::Progress::CharacterPart { serial, index, total, bytes, .. } = what else { continue };
            let Some(name) = coop.accounts.account_of(id).map(str::to_string) else {
                if coop.accounts.tell_needs_account(id) {
                    info!("characters: player {id} is logged in to no account: nothing is kept for it until it is");
                }
                continue;
            };
            // A player asks for its kept character.
            if total == 0 {
                if k.lookups.iter().any(|l| l.id == id) {
                    continue;
                }
                let first = k.answered.insert(id);
                let answer = Mutex::new(store.load_character(&name));
                k.lookups.push(Lookup { id, name, first, answer });
                continue;
            }
            let Some(whole) = k.parts.take(id, serial, index, total, bytes) else { continue };
            // Only a character that came back, or whose sheet the server took.
            if !k.keeps.contains(&id) {
                continue;
            }
            // Kept only when it reads back as a character.
            match serde_json::from_slice::<fnv_game::coop::CoopPlayer>(&whole) {
                Ok(mut player) => {
                    // No more of an item the server took from it than its ledger leaves
                    // (module notes).
                    if let (Some(l), Some(inv)) = (k.ledger.get(&id), player.actor.inventory.as_mut()) {
                        for (form, n) in clamp_to_ledger(l, inv) {
                            warn!("characters: {name}'s character holds {n} more of {form:#010X} than the server left it after its own moves: kept without them");
                            store.audit("dupe", &name, &format!("{n} of {form:#010X} taken off"));
                        }
                    }
                    k.ledger.insert(id, Ledger::of(player.actor.inventory.as_ref()));
                    // Each part from its owner (`coop::ownership`): the server's from its
                    // copy on the player's stand-in (stage 0: where it is, as the server
                    // holds its actor, `coop::authority`, not as its game says: where it
                    // comes back).
                    let on_stand_in = k.last.get(&id).is_some_and(|l| !l.to_put);
                    let stand_in = coop.peers.get(&id).and_then(|p| p.actor).filter(|_| on_stand_in);
                    let server_copy = match (stand_in, script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
                        (Some(a), Some(rt), Some(sim)) => copy_of_stand_in(rt, sim, a),
                        _ => None,
                    };
                    match server_copy {
                        Some(server) => player = super::ownership::compose(&server, &player),
                        None => {
                            let held = coop.peers.get(&id).and_then(|p| p.actor).and_then(|a| sim.as_deref().and_then(|s| s.world.peek(a)).and_then(|s| Some((s.cell?, s.pos, s.rot))));
                            if let Some((cell, pos, rot)) = held {
                                (player.actor.cell, player.actor.pos, player.actor.rot) = (Some(cell), pos, rot);
                            }
                        }
                    }
                    // The stand-in takes the client's parts (it is always current).
                    k.last.insert(id, Last { name: name.clone(), player: player.clone(), to_put: true });
                    let row = nvf_store::CharacterRow { account: Some(name.clone()), ..split_items(player) };
                    info!("characters: {name}'s character kept ({} bytes, {} item rows, level {}, {} XP)", row.state.len(), row.items.len(), row.level, row.xp);
                    store.audit("save", &name, &format!("{} bytes, {} item rows", row.state.len(), row.items.len()));
                    store.save_character(&name, row);
                }
                Err(_) => warn!("characters: player {id} sent a character that does not read back: not kept"),
            }
        }
        // Reads that came back: each player's kept character, or none.
        let mut done = Vec::new();
        for (i, l) in k.lookups.iter().enumerate() {
            let answer = match l.answer.lock() {
                Ok(r) => r.try_recv(),
                Err(_) => Err(TryRecvError::Disconnected),
            };
            let row = match answer {
                Err(TryRecvError::Empty) => continue,
                Err(TryRecvError::Disconnected) => {
                    error!("characters: {}'s character was not read: the database's thread is gone", l.name);
                    done.push(i);
                    continue;
                }
                Ok(Err(e)) => {
                    error!("characters: {}'s character could not be read: {e}", l.name);
                    done.push(i);
                    continue;
                }
                Ok(Ok(row)) => row,
            };
            done.push(i);
            match row.map(|r| join_items(&r).map(|p| (p, r.items.len()))) {
                Some(Ok((player, rows))) => {
                    k.keeps.insert(l.id);
                    k.ledger.insert(l.id, Ledger::of(player.actor.inventory.as_ref()));
                    // On the player's stand-in, once it is there (module notes).
                    k.last.insert(l.id, Last { name: l.name.clone(), player: player.clone(), to_put: true });
                    // Back where it was when it was last kept (its first answer this visit).
                    if let (true, Some(cell)) = (l.first, player.actor.cell) {
                        k.returning.push((l.id, cell, player.actor.pos, player.actor.rot[2]));
                    }
                    let bytes = serde_json::to_vec(&player).unwrap_or_default();
                    info!("characters: {} (player {}) comes back: {} bytes, {rows} item rows", l.name, l.id, bytes.len());
                    if l.first {
                        store.audit("join", &l.name, "kept character sent");
                    }
                    k.serial = k.serial.wrapping_add(1);
                    out.extend(parts(l.id, k.serial, &bytes));
                }
                Some(Err(e)) => error!("characters: {}'s kept character does not read: {e}; none sent", l.name),
                None => {
                    info!("characters: {} (player {}) is new here: no character kept; it makes one", l.name, l.id);
                    k.making.insert(l.id);
                    if l.first {
                        store.audit("join", &l.name, "new character");
                    }
                    out.push(net::Progress::CharacterPart { to: l.id, serial: 0, index: 0, total: 0, bytes: Vec::new() });
                }
            }
        }
        for i in done.into_iter().rev() {
            k.lookups.remove(i);
        }
        // Players who left: saved as their stand-ins had them (module notes).
        for (id, copy) in std::mem::take(&mut k.leaving) {
            if let Some(mut last) = k.last.remove(&id) {
                let server = copy.as_ref().filter(|_| !last.to_put);
                save_by_server(store, k.ledger.get(&id), &mut last, server, "left");
            }
        }
        k.last.retain(|id, _| coop.peers.contains_key(id));
        k.ledger.retain(|id, _| coop.peers.contains_key(id));
        // Characters to put on their players' stand-ins, once those exist.
        if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
            for (id, last) in k.last.iter_mut().filter(|(_, l)| l.to_put) {
                let Some(r) = coop.peers.get(id).and_then(|p| p.actor).filter(|r| sim.world.peek(*r).is_some()) else { continue };
                match nvf_play::script::with_world(rt, sim, |rt| put_on_stand_in(&mut rt.game, r, &last.player)) {
                    Ok(()) => debug!("characters: {}'s character is on its stand-in {r}", last.name),
                    Err(e) => warn!("characters: {}'s character could not be put on its stand-in {r}: {e}", last.name),
                }
                last.to_put = false;
            }
        }
        // The server's own save, every SAVE_EVERY.
        if k.saved_at.get_or_insert_with(Instant::now).elapsed() >= SAVE_EVERY {
            k.saved_at = Some(Instant::now());
            if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
                let actors: Vec<(u8, Option<FormId>)> = coop.peers.iter().map(|(id, p)| (*id, p.actor)).collect();
                save_these_by_server(k, &actors, rt, sim, "every minute");
            }
        }
    } else if !host && server_client(coop) {
        let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
        let me = link.id();
        let k = &mut coop.characters;
        for (_, what) in heard {
            let net::Progress::CharacterPart { to, serial, index, total, bytes } = what else { continue };
            if Some(to) != me || k.ready.is_some() || k.broken || k.to_make {
                continue;
            }
            if total == 0 {
                // A character is made first, and the server checks it (`coop::creation`).
                info!("characters: the server keeps no character for this account: one is made first");
                k.to_make = true;
                continue;
            }
            let Some(whole) = k.parts.take(0, serial, index, total, bytes) else { continue };
            let player = serde_json::from_slice::<fnv_game::coop::CoopPlayer>(&whole).ok();
            let put = match (player, sim.as_deref_mut()) {
                (Some(p), Some(sim)) => nvf_play::script::with_world(rt, sim, |rt| p.put_on_game(&mut rt.game)),
                (None, _) => Err("the kept character does not read".into()),
                (_, None) => Err("no simulation world".into()),
            };
            match put {
                Ok(()) => {
                    info!("characters: the server's kept character is this player's now (level {:?}, {} XP)", rt.game.player.level, rt.game.player.xp);
                    k.ready = Some(Instant::now());
                }
                // Not ready: this run never sends its own, so the kept one stays as it is.
                Err(e) => {
                    error!("characters: the kept character was not put on: {e}; this run keeps nothing on the server");
                    k.broken = true;
                }
            }
        }
        // Ask for this player's kept character until the server answers.
        if k.ready.is_none() && !k.broken && !k.to_make && k.asked.is_none_or(|t| t.elapsed() >= ASK_EVERY) {
            k.asked = Some(Instant::now());
            out.push(net::Progress::CharacterPart { to: 0, serial: 0, index: 0, total: 0, bytes: Vec::new() });
        }
        // This player's character to keep, once the server answered.
        if let Some(ready) = k.ready {
            let due = match k.sent {
                Some(t) => t.elapsed() >= SAVE_EVERY,
                None => ready.elapsed() >= Duration::from_secs(5),
            };
            if due && !k.sent_leaving {
                out.extend(own_parts(k, rt, sim.as_deref_mut()));
                k.sent = Some(Instant::now());
            }
        }
    }
    for what in out {
        link.send_progress(what);
    }
}

/// A client leaving its server (the game quits, or goes to the main menu) sends its
/// character at once, before the link is gone; the server commits what it queued (module
/// notes).
pub fn send_on_leaving(
    mut coop: ResMut<Coop>,
    (mut to_menu, mut exit): (MessageReader<nvf_play::pause::MainMenuRequest>, MessageReader<AppExit>),
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
) {
    let why = match (to_menu.read().last(), exit.read().last()) {
        (Some(_), _) => "to the main menu",
        (_, Some(_)) => "the game quits",
        _ => return,
    };
    let coop = &mut *coop;
    if super::server() && coop.characters.store.is_some() {
        // Every player saved from its stand-in first (module notes).
        if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
            save_all_by_server(coop, rt, sim, "the server stops");
        }
        info!("characters: the server stops ({why}): what is queued is committed");
        if let Some(store) = coop.characters.store.as_ref() {
            store.flush();
        }
        return;
    }
    if !server_client(coop) {
        return;
    }
    let k = &mut coop.characters;
    if k.ready.is_none() || k.broken || k.sent_leaving {
        return;
    }
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    info!("characters: leaving the server ({why}): this player's character goes now");
    let out = own_parts(k, rt, sim.as_deref_mut());
    k.sent_leaving = true;
    if let Some(link) = coop.link.as_ref() {
        for what in out {
            link.send_progress(what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_goes_in_parts_and_comes_back_whole_in_any_order() {
        let bytes: Vec<u8> = (0..20_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let sent = parts(3, 9, &bytes);
        assert!(sent.len() > 1);
        let mut r = nvf_coop::parts::Reassembly::default();
        let mut whole = None;
        for p in sent.into_iter().rev() {
            if let net::Progress::CharacterPart { serial, index, total, bytes, .. } = p {
                whole = r.take(3, serial, index, total, bytes).or(whole);
            }
        }
        assert_eq!(whole.as_deref(), Some(&bytes[..]));
    }

    /// A character's items go out as rows and come back as the same inventory groups,
    /// worn, damaged and modded ones apart; one kept before rows keeps its own.
    /// A put in a container is one item, not two: a character sent with it still in its
    /// inventory is kept without it; an item the server did not take is left alone.
    #[test]
    fn a_character_keeps_no_more_of_an_item_than_the_server_left_it() {
        let mut inv = fnv_sim::Inventory::new();
        inv.add(FormId(0x15169), 10);
        inv.add(FormId(0x15168), 3);
        let mut l = Ledger::of(Some(&inv));
        // The server took 4 stimpaks into a container, gave 1 from another.
        *l.moves.entry(0x15169).or_default() -= 4;
        *l.moves.entry(0x15169).or_default() += 1;
        // The client says it still has 10, and 5 of the other.
        inv.add(FormId(0x15168), 2);
        assert_eq!(clamp_to_ledger(&l, &mut inv), vec![(0x15169, 3)]);
        assert_eq!(inv.count(FormId(0x15169)), 7);
        assert_eq!(inv.count(FormId(0x15168)), 5, "not taken by the server: the client's word");
    }

    #[test]
    fn a_characters_items_are_rows_and_come_back_as_they_were() {
        let mut inv = fnv_sim::Inventory::new();
        inv.add(FormId(0x0000_000F), 250);
        inv.add_extra(FormId(0x0000_0E3D), 1, fnv_sim::inventory::Extra { condition: Some(0.4), equipped: true, mods: 2, ..Default::default() });
        inv.add_extra(FormId(0x0000_0E3D), 2, fnv_sim::inventory::Extra { condition: Some(1.0), ..Default::default() });
        let mut player: fnv_game::coop::CoopPlayer = serde_json::from_value(serde_json::json!({
            "slot": 2,
            "actor": { "base": "0x00000007", "cell": null, "pos": [0.0, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "enabled": true, "deleted": false, "count": 1, "open": false },
            "character": {},
        }))
        .unwrap();
        player.character.level = Some(4);
        player.character.xp = 812.0;
        player.actor.inventory = Some(inv.clone());
        let row = split_items(player.clone());
        assert_eq!((row.level, row.xp, row.items.len()), (4, 812.0, 3));
        assert!(!String::from_utf8_lossy(&row.state).contains("inventory\":{"), "the state keeps no items");
        let back = join_items(&row).unwrap();
        assert_eq!(back.actor.inventory.as_ref().map(|i| i.groups().collect::<Vec<_>>()), Some(inv.groups().collect()));
        assert_eq!(back, player);
        // Schema 1's row: its items in its state, no rows.
        let old = nvf_store::CharacterRow { state: serde_json::to_vec(&player).unwrap(), level: 0, xp: 0.0, items: Vec::new(), account: None };
        assert_eq!(join_items(&old).unwrap(), player);
    }
}
