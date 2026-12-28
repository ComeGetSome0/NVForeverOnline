//! Characters kept by an online server (private fork, docs/design/online-server.md §5.3,
//! §16, phase P7, D7).
//!
//! - **The server** opens its database (`nvf_store`, `server.sqlite3` in its home) at
//!   start, on a thread of its own (`nvf_store::StoreThread`: reads and writes queued,
//!   committed in batches, never on the frame). When a player asks (a part of `total` 0
//!   from it), it looks its character up by the player's name and, when the read comes
//!   back, sends it in parts (`net::Progress::CharacterPart`), or a part of `total` 0: none
//!   is kept. A character a player sends is checked (it reads back as an online player
//!   record) and kept, replacing the last: its level and XP as columns, its inventory as
//!   rows of `items` ([`split_items`]), the rest as JSON; each is logged in the database's
//!   audit.
//! - **The client** asks every [`ASK_EVERY`] until the server answers (a request sent
//!   when the player joins may come before its game takes it), puts the character it is
//!   sent on its own player (`fnv_game::online::character::OnlineCharacter::put_on_game`), or keeps the one
//!   it has when none is kept, and only then sends its own: [`SAVE_EVERY`] after, every
//!   [`SAVE_EVERY`] while it plays, and once more as it leaves (the game quits or goes to
//!   the main menu, [`send_on_leaving`]), so a new client's fresh character never replaces
//!   a kept one and a leaving player loses nothing of its last minute.
//! - **What is sent**: `OnlineCharacter::copy_of_player` as JSON, in parts (`nvf_net::parts`:
//!   compressed, limited in count, size and inflation).
//! - **Names**: a character goes by its account's name (§26.10), and a client that cannot put its kept character on sends none that
//!   run (the review of 2026-11-27).
//!
//! - **The items are the server's** (server authority, stage 1, `online::holdings`): the
//!   player's stand-in's inventory is the truth. Every move the server makes of a
//!   player's items (a put in or a take from a shared container or a body,
//!   `online::stash`; an item picked up or dropped, `replication`; barter and crafting,
//!   `online::trade`; stakes and wins, `online::wagers`; the starting kit, `online::life`;
//!   an event's reward) is an operation of `server::ops` (stage 4): checked against the
//!   stand-in ([`Kept::inventory_mut`]) and made on it at once, with its other side, and
//!   kept in the database as one; a script's AddItem on the player is the stand-in's
//!   already. A character a
//!   client sends keeps the stand-in's items (`online::ownership`). The ledger of P6 is
//!   gone: with the server's items the truth, a client's count is never taken, so there is
//!   nothing to hold it to.
//!
//! - **The server keeps the character on the player's stand-in** (server authority, stage
//!   0, online-server.md §25): a character read back or sent is put on the player's actor
//!   in the server's world (`OnlineCharacter::put_on_actor`, once the actor exists), with each
//!   part from its owner (`online::ownership`: stage 0, the position the server's, the rest
//!   the client's). The level, XP, perks and the rest of [`fnv_game::online::character::Character`]
//!   have no place on an actor that is not the game's own player: the server keeps them
//!   beside it ([`Kept::last`]). The server saves each player itself from its stand-in
//!   every [`SAVE_EVERY`], as it leaves (before its stand-in goes) and when the server
//!   stops (audit "save-server").
//! - **The progression is the server's** (stage 3): the character's level, XP, perks,
//!   skills, S.P.E.C.I.A.L., karma and the other actor values are taken from its copy
//!   ([`Kept::last`]), never from what a client sends. The XP and karma of the server's
//!   own events (kill credit, an event's reward, a script's change) go on it by the game's
//!   rules, the experience perks included (`fnv_game::online::rules`, the character put on
//!   the server's own `0x14` for the call); a level-up a client took is checked by the
//!   level-up menu's rules and taken, or answered with the server's character
//!   (`Progress::CharSync`, which carries the character with the items); a character sent
//!   whose progression parts from the server's is answered the same way. A character kept
//!   before (rev 0) is checked by the rules at its first load, never changed: what does
//!   not fit is audited "suspect" and listed by the `suspects` command.

use super::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::net;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Mutex;
use nvf_net::sessions::SessionId;
use std::time::{Duration, Instant};

/// The weapon a player's state names with nothing in hand (`0x000001F4`): no item of its
/// [observed: the live check of 2026-12-01, every new character's state].
pub(super) const FISTS: u32 = 0x0000_01F4;

/// How far (percent) a client's health may part from its stand-in's before the server
/// sends its own [design: the state's percent is rounded, and a hit lands a frame apart].
const HEALTH_SLACK: f64 = 5.0;

/// How long after the player's activation of a reference a rise is put down to it
/// (seconds) [design: a script's AddItem runs in the frame of the activation].
const GAIN_WINDOW: f32 = 2.0;
/// How long after a use the gain it gives is taken (seconds) [design].
const USE_GAIN_WINDOW: Duration = Duration::from_secs(10);
/// The rounds spent for which a case may still be asked, at most (§26.232) [design: cases
/// are asked about a second after their rounds; more than any magazine].
const CASES_OWED_MOST: i32 = 500;
/// The most one harvest gives [design].
const GAIN_MAX: i32 = 10;
/// How long after the server's fall damage the player's own hurts are put down to it
/// (`Kept::fall_credit`, §26.31) [design: its game lands the fall about when the server
/// does; its hurts wait for its look at its health].
pub(super) const FALL_HURT_WINDOW: Duration = Duration::from_secs(3);
/// How long after its godmode a player's hits still cost no rounds [design: the way of the
/// server's word to its game and of its last shots back].
const GOD_LINGERS: Duration = Duration::from_secs(2);
/// How long a reference that gave a harvest gives none again, to any player [design: a
/// plant's own regrowth is its script's, which only the harvesting player's game runs].
const REGROW: Duration = Duration::from_secs(30 * 60);

/// How often a client sends its character, and how long after it is ready.
pub const SAVE_EVERY: Duration = Duration::from_secs(60);
/// How often a client asks for its character until the server answers.
pub const ASK_EVERY: Duration = Duration::from_secs(3);
/// How long a client holds its character back after asking the server for a level-up,
/// so that the server judges the level-up before it compares the character (§26.13).
const LEVEL_ASK_HOLD: Duration = Duration::from_secs(10);
/// How long at most a client holds its character back while its level is above the
/// one the server last confirmed (a level-up taken here, its menu not yet done).
const LEVEL_AHEAD_HOLD: Duration = Duration::from_secs(120);

/// A read the server queued for a player's request: the session that asked (its answer
/// is taken only while that session is live, `nvf_net::sessions`), under which name,
/// whether it is the player's first this visit, and where the answer comes.
struct Lookup {
    session: nvf_net::sessions::SessionId,
    name: String,
    first: bool,
    answer: Mutex<Receiver<nvf_store::Loaded>>,
}

/// Whether a kept character is as the server made it from its sheet (`creation`) and never
/// stood in the world: no place, nothing carried, no experience.
fn never_entered(cell: Option<FormId>, item_rows: usize, xp: f64) -> bool {
    cell.is_none() && item_rows == 0 && xp == 0.0
}

/// What a player's request for its character meets on the server ([`Kept::asked`]).
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    /// Its read from the database is on its way: nothing more to do.
    Reading,
    /// The server holds its character this session (read back, kept since, or its sheet
    /// was taken and its first copy is on its way): the database is not read again.
    Held,
    /// None is kept and it is making one.
    Making,
    /// Nothing known of it yet (its first request, or a read that failed): read.
    Unknown,
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Kept {
    /// The server's database, on its thread.
    store: Option<nvf_store::StoreThread>,
    store_tried: bool,
    /// The server: players whose request was answered (or is being read), by id.
    answered: std::collections::BTreeSet<SessionId>,
    /// The server: reads under way.
    lookups: Vec<Lookup>,
    /// Parts heard, by sender (`nvf_net::parts`: limited in count, size and inflation).
    parts: nvf_net::parts::Reassembly<SessionId>,
    /// Heard, for [`keep_characters`].
    pub heard: Vec<(SessionId, net::Progress)>,
    /// The client: the server answered (a character put on, or none kept), and when this
    /// client last sent its own.
    pub(crate) ready: Option<Instant>,
    pub(crate) sent: Option<Instant>,
    pub(crate) asked: Option<Instant>,
    serial: u32,
    /// The client: the kept character could not be put on; this run sends none, so the
    /// kept one is not replaced by a fresh one.
    broken: bool,
    /// The client: its character went as it left.
    pub(crate) sent_leaving: bool,
    /// The client: the level the server last gave or was asked for (§26.13), since when
    /// this game's level is above it, and when a level-up was last asked of the server.
    pub(crate) level_known: Option<i32>,
    level_ahead: Option<Instant>,
    level_asked: Option<Instant>,
    /// The server: the containers the database keeps, read at start, for `online::stash`.
    kept_containers: Option<Vec<(String, Vec<nvf_store::ItemRow>)>>,
    /// The server: the loose references the database keeps and whether they were filled
    /// from a world before (§26.45), read at start, for `server::loose`.
    kept_loose: Option<(Vec<nvf_store::LooseRow>, bool)>,
    /// The server: the placed containers the database keeps, whether they were filled from
    /// a world before, and the first run-time number free (§26.46), read at start, for
    /// `server::placed`.
    kept_placed: Option<(Vec<nvf_store::PlacedRow>, bool, u32)>,
    /// The server: the world's facts the database keeps and the days kept with the
    /// characters (§26.54), read at start, for `server::revisions`.
    kept_facts: Option<(Vec<nvf_store::FactRow>, Option<f64>)>,
    /// The server: the Lua packages' stores the database keeps (§26.63), read at start, for
    /// `server::scripting`.
    kept_scripts: Option<Vec<(String, String, String)>>,
    /// The events' state as the database kept it (`server::events`, §26.133).
    kept_events: Option<String>,
    /// The server: players whose character is saved soon (XP, a level, a death came:
    /// `server::revisions::SAVE_SOON`), since when.
    save_due: std::collections::BTreeMap<SessionId, Instant>,
    /// The server: players with no character kept here, for `online::life`'s first join.
    new_here: Vec<SessionId>,
    /// The server: players whose kept character came back, with where it was last (cell,
    /// feet, yaw), for `online::life` to put them there.
    returning: Vec<(SessionId, FormId, [f32; 3], f32)>,
    /// The server: players whose character may be kept (one came back, or its sheet was
    /// taken), and those making one (`online::creation`).
    keeps: std::collections::BTreeSet<SessionId>,
    /// Each with the public id the database gave its character to be (§26.57).
    making: std::collections::BTreeMap<SessionId, u32>,
    /// The client: the server keeps no character for its account: one is made first
    /// (`online::creation`).
    to_make: bool,
    /// The server: the newest intents' number taken from each player, its checksums that
    /// parted in a row, the worn items told of that its stand-in does not hold (logged
    /// once), and its shots and ammunition spent since its last checksum
    /// (`online::holdings`).
    intents_seen: std::collections::BTreeMap<SessionId, u32>,
    parted: std::collections::BTreeMap<SessionId, u8>,
    worn_told: std::collections::BTreeSet<(SessionId, u32)>,
    shots: std::collections::BTreeMap<SessionId, (u16, i64)>,
    /// The server: what each player spent (ammunition fired, a grenade thrown), as its
    /// intents told it, for its hits (`online::server::hits`, §26.22): player, form, count;
    /// and what the server spent itself for hits its game did not tell, which the
    /// player's intents of the same, when they come, do not take again.
    pub(super) spent_in: Vec<(SessionId, u32, i32)>,
    pub(super) advanced: std::collections::BTreeMap<(SessionId, u32), i32>,
    /// The server: when each player was last in godmode ([`Kept::god_lately`], §26.281).
    gods_at: std::collections::BTreeMap<SessionId, Instant>,
    /// The server: item mods each player spent (put on a weapon not in hand), not yet
    /// told on a weapon's mods (`intent::MODS`, §26.37).
    mod_credit: std::collections::BTreeMap<(SessionId, u32), i32>,
    /// The server: rounds each player spent (player, ammunition) for which the case its game
    /// rolls may still be asked (`Progress::Gain`, §26.232).
    cases_owed: std::collections::BTreeMap<(SessionId, u32), i32>,
    /// The server: the fall damage it took off each player's stand-in itself (§26.31),
    /// and when: the player's own hurts of its world within [`FALL_HURT_WINDOW`] are put
    /// down to it first and not taken again.
    pub(super) fall_credit: std::collections::BTreeMap<SessionId, (f32, Instant)>,
    /// The server: what each player's game told of its world's hurts lately, which the
    /// server's own drowning damage is put down to first (`server::drowning`, §26.187).
    pub(super) world_told: super::server::drowning::Told,
    /// The client: its watch over its items (`online::holdings`), and the forged item of a
    /// test (`NVF_ONLINE_TEST_FORGE`) added.
    pub(crate) tracker: super::holdings::Tracker,
    forged: bool,
    /// The client: its player died of a hurt of its own world and the server was told
    /// (once a death, until it is up again, §26.143).
    death_hurt_told: bool,
    /// The client: what each trade asked takes from the player, by serial, until answered.
    pub(super) trade_takes: std::collections::BTreeMap<u32, Vec<(u32, i32)>>,
    /// The client: the references its player activated by hand lately, and when.
    activated: Vec<(u32, f32)>,
    /// The server: when each reference last gave a player a harvest (`Progress::Gain`).
    harvested: std::collections::BTreeMap<u32, Instant>,
    /// The server: each player's health checks that parted from its stand-in's in a row.
    health_parted: std::collections::BTreeMap<SessionId, u8>,
    /// The server: the XP and karma its events gave each player, not yet on its character
    /// (stage 3); the attribute points perks gave, not yet given; the ingestibles each
    /// used lately (for a use's gain, an empty bottle); the characters to check at their
    /// first load by this build, and those found suspect (name, what).
    progress_in: Vec<(SessionId, f64, f64)>,
    /// The server: players whose XP is to be told them again, and since when
    /// ([`XP_TOLD_AFTER`]).
    xp_due: std::collections::BTreeMap<SessionId, Instant>,
    /// The server: thefts to judge (player, victim, item, count).
    stolen: Vec<(SessionId, FormId, FormId, i32)>,
    /// The server: what players took or opened that another may own (`online::server::checks`),
    /// judged by the game's crime rules on their characters.
    crimes: Vec<(SessionId, Crime)>,
    /// The server: counts to tell again (player, form), [`Kept::recount`].
    recounts: Vec<(SessionId, u32)>,
    special_points: std::collections::BTreeMap<SessionId, u8>,
    used: std::collections::BTreeMap<(SessionId, u32), Instant>,
    /// The server: quick slots' Action Points and the healing items' wait (§26.141).
    quick: super::server::quick_use::QuickUses,
    /// What each player's next repair is made with (`intent::REPAIR_PART` and the like,
    /// §26.199): kind, form, value.
    repair_with: std::collections::BTreeMap<SessionId, (u8, u32, i32)>,
    /// The server: doctors' cares (`intent::CARE`, §26.246).
    cares: super::server::doctors::Cares,
    to_check: Vec<SessionId>,
    pub(super) suspects: Vec<(String, Vec<String>)>,
    /// The client: its attributes as last seen (stage 3).
    special_seen: Option<[i32; 7]>,
    /// The server: each player's character as last kept (read back, or sent and composed
    /// with the server's parts), its account's name, and whether it is still to be put on
    /// the player's stand-in (module notes).
    pub(crate) last: std::collections::BTreeMap<SessionId, Last>,
    /// The server: the bank's accounts (`server::bank`, §26.59), read with the database.
    pub(in crate::online) banks: super::server::bank::Banks,
    /// The server: the properties the database kept (`server::housing`, §26.104), read
    /// with it and taken by the houses' first round.
    pub(in crate::online) housing_rows: Option<super::server::housing::Rows>,
    /// The server: the players' factions the database kept (`server::factions`, §26.123),
    /// read as it is opened and taken by the factions' first frame.
    pub(in crate::online) faction_rows: Option<super::server::factions::Rows>,
    /// The server: players who left, their characters as last kept and as their stand-ins
    /// had them then.
    leaving: Vec<(Last, Option<fnv_game::online::character::OnlineCharacter>)>,
    /// The server: when it last saved its players itself.
    saved_at: Option<Instant>,
    /// The server: players an admin's grant changed (`Kept::grant`, §26.66), whose whole
    /// character is to be sent them.
    resync: Vec<SessionId>,
}

/// What an admin changes on a player's character (the console's `xp`, `level`, `perk`,
/// `unperk`, an admin's `/xp`... in the chat; online-server.md §26.66).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(in crate::online) enum Grant {
    /// XP added (below 0: taken, never under what its level needed).
    Xp(f64),
    /// XP up to what `level` needs (never down): its game levels up as by any XP.
    Level(i32),
    /// One rank more of a perk (or a trait), up to its ranks.
    Perk(FormId),
    /// A perk taken away, every rank of it.
    Unperk(FormId),
}

/// What a player took or opened that another may own ([`Kept::crime`]).
#[derive(Debug, Clone, Copy)]
pub(super) enum Crime {
    /// `count` of `item` lying at `reference`, taken from the world.
    Took { reference: FormId, item: FormId, count: i32 },
    /// `count` of `item` taken out of `container`.
    TookFrom { container: FormId, item: FormId, count: i32 },
    /// The lock of `reference` picked open.
    Lock(FormId),
}

/// A player's character as the server last kept it ([`Kept::last`]).
pub(super) struct Last {
    name: String,
    pub(crate) player: fnv_game::online::character::OnlineCharacter,
    pub(crate) to_put: bool,
    /// Its character's public id, kept with it (§26.57).
    public: u32,
}

impl Kept {
    /// The server: an admin's `grant` (or a script's perk, `p:perk`) on player `id`'s
    /// character, by the game's rules on the character the server holds (its stand-in
    /// `actor`'s while it is on it): kept in the database soon (`save_soon`) and audited
    /// ("admin"), its whole character sent to the player next frame. What it is now, for the admin.
    pub(in crate::online) fn grant(&mut self, id: SessionId, actor: Option<FormId>, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, grant: Grant, by: &str) -> Result<String, String> {
        let done = on_character(self, id, actor, rt, sim, |g| {
            let level = g.player_level() as i32;
            let floor = fnv_game::experience::xp_for_level(g, level);
            match grant {
                Grant::Xp(_) | Grant::Level(_) => {
                    let before = g.player.xp;
                    let after = match grant {
                        Grant::Level(to) => {
                            let max = fnv_game::experience::max_level(g);
                            if to > max {
                                return Err(format!("the highest level is {max}"));
                            }
                            let need = fnv_game::experience::xp_for_level(g, to);
                            if need <= before {
                                return Err(format!("{before} XP is level {to}'s already (it needs {need}); a level is never taken away"));
                            }
                            need
                        }
                        Grant::Xp(n) => (before + n.trunc()).max(floor),
                        _ => unreachable!("an XP grant"),
                    };
                    if after == before {
                        return Err(format!("{before} XP, unchanged (level {level} needs {floor})"));
                    }
                    g.player.xp = after;
                    Ok(format!("{after} XP (was {before}, level {level})"))
                }
                Grant::Perk(p) => {
                    let d = g.data.perks.get(&p).ok_or_else(|| format!("{p} is not a perk"))?;
                    let (name, max) = (d.name.clone(), d.ranks.max(1));
                    let had = g.player.perks.get(&p).copied().unwrap_or(0);
                    if had >= max {
                        return Err(format!("{name}: has every rank of it already ({max})"));
                    }
                    let now = fnv_game::perks::gain_rank(g, p);
                    Ok(format!("{name}, rank {now} of {max}"))
                }
                Grant::Unperk(p) => {
                    let name = g.data.perks.get(&p).map_or_else(|| p.to_string(), |d| d.name.clone());
                    let had = g.player.perks.remove(&p).ok_or_else(|| format!("{name}: not one of its perks"))?;
                    Ok(format!("{name} taken away ({had} rank(s))"))
                }
            }
        })?;
        self.save_soon(id);
        if !self.resync.contains(&id) {
            self.resync.push(id);
        }
        let who = self.last.get(&id).map_or_else(|| format!("player {}", id.slot() + 1), |l| l.name.clone());
        info!("characters: {by} changed {who}'s character: {grant:?}: {done}");
        if let Some(store) = self.store.as_ref() {
            store.audit("admin", &who, &format!("{by}: {grant:?}: {done}"));
        }
        Ok(done)
    }

    /// The server: player `id`'s character as it holds it: level, XP, and its perks
    /// (form, rank), once one is known.
    pub(in crate::online) fn progression_of(&self, id: SessionId) -> Option<&fnv_game::online::character::Character> {
        self.last.get(&id).map(|l| &l.player.character)
    }

    /// The server: player `id`'s items (its stand-in `actor`'s inventory, or its last kept
    /// character's while that is not on it): where the server's operations
    /// (`server::ops`) move them, at once, with the other side of each move. `None` before
    /// any character of the player is known here.
    pub(super) fn inventory_mut<'w>(&'w mut self, world: &'w mut fnv_sim::World<'_>, id: SessionId, actor: Option<FormId>) -> Option<&'w mut fnv_sim::Inventory> {
        truth(&mut self.last, world, id, actor)
    }

    /// The server: whether its database was opened (or tried), and the Lua packages' stores
    /// it kept (once: `server::scripting` takes them).
    pub(super) fn store_opened(&self) -> bool {
        self.store_tried
    }

    /// The events' state the database kept, once (`server::events`).
    pub(super) fn take_events_state(&mut self) -> Option<String> {
        self.kept_events.take()
    }

    pub(super) fn take_script_rows(&mut self) -> Vec<(String, String, String)> {
        self.kept_scripts.take().unwrap_or_default()
    }

    /// The server: player `id`'s level and XP as its character holds them.
    pub(super) fn progress_of(&self, id: SessionId) -> Option<(i32, f64)> {
        self.last.get(&id).map(|l| (l.player.character.level.unwrap_or(1), l.player.character.xp))
    }

    /// The server: the name player `id`'s character is kept by, once one is known.
    pub(super) fn character_of(&self, id: SessionId) -> Option<&str> {
        self.last.get(&id).map(|l| l.name.as_str())
    }

    /// The public id of `id`'s character (§26.57), once it came: its bank account.
    pub(super) fn public_of(&self, id: SessionId) -> Option<u32> {
        self.last.get(&id).map(|l| l.public).filter(|p| *p != 0)
    }

    /// The client: a hit of `n` whose armour step the server took is coming: its fall in
    /// health is the server's, not a hurt of this player's own world (`online::holdings`).
    pub(super) fn health_excuse(&mut self, n: f32) {
        self.tracker.health_excuse(n);
    }

    /// The server: one of its events gave player `to` `xp` experience (before its perks)
    /// and `karma`: on its character by the game's rules (module notes).
    pub(super) fn earned(&mut self, to: SessionId, xp: f64, karma: f64) {
        // The server's XP multiplier (`--xp-multiplier`, §26.25); a loss is not multiplied.
        let xp = if xp > 0.0 { xp * super::xp_multiplier() } else { xp };
        if xp != 0.0 || karma != 0.0 {
            self.progress_in.push((to, xp, karma));
        }
    }

    /// The server: player `id` is told the server's count of `form` (`online::wagers`
    /// refused a move its game made).
    /// The client: this player's character goes to the server at once (a test's forged
    /// needs, §26.31).
    pub(super) fn send_soon(&mut self) {
        self.sent = None;
    }

    pub(super) fn recount(&mut self, id: SessionId, form: u32) {
        self.recounts.push((id, form));
    }

    /// The server: player `id`'s net winnings at `casino`.
    pub(super) fn casino_net(&self, id: SessionId, casino: FormId) -> i64 {
        self.last.get(&id).and_then(|l| l.player.character.casino_earnings.get(&casino)).copied().unwrap_or(0)
    }

    /// The server: player `id` won `net` (lost, below 0) at `casino`, whose limit is `max`:
    /// kept with its character.
    pub(super) fn casino_won(&mut self, id: SessionId, casino: FormId, net: i64, max: u32) {
        let Some(l) = self.last.get_mut(&id) else { return };
        let c = &mut l.player.character;
        let e = c.casino_earnings.entry(casino).or_insert(0);
        *e += net;
        let level = fnv_game::casino::winnings_level(*e, max);
        let was = c.casino_levels.entry(casino).or_insert(0);
        *was = (*was).max(level);
    }

    /// The server: player `id` stole `count` of `item` from `victim`'s pocket unnoticed: its
    /// karma is judged by the game's rules.
    pub(super) fn stole(&mut self, id: SessionId, victim: u32, item: u32, count: i32) {
        self.stolen.push((id, FormId(victim), FormId(item), count));
    }

    /// The server: player `id` took or opened what another may own (`online::server::checks`):
    /// judged by the game's crime rules (karma; the owner's side that sees it) on its
    /// character.
    pub(super) fn crime(&mut self, id: SessionId, c: Crime) {
        self.crimes.push((id, c));
    }

    /// The server: player `id`'s character is on its stand-in (its health and items there
    /// are the truth).
    pub(super) fn on_stand_in(&self, id: SessionId) -> bool {
        self.last.get(&id).is_some_and(|l| !l.to_put)
    }

    /// The client: a move the server makes itself took `n` of `form` from this player
    /// (`online::holdings`): its fall is not the player's own use.
    pub(super) fn excuse(&mut self, form: u32, n: i32) {
        self.tracker.excuse(form, n, clock());
    }

    /// The client: its player died and the server moved its things to its body; it holds
    /// `inv` now, of which `stays` says what a death leaves with it (§26.281).
    pub(super) fn things_gone(&mut self, inv: Option<&fnv_sim::Inventory>, stays: impl Fn(u32) -> bool) {
        // The cases its last shots left are in the body too.
        nvf_play::online::casings::take();
        self.tracker.things_gone(inv, clock(), stays);
    }

    /// The client: the server gave its player the starting kit (`forms`); it holds `inv` now.
    pub(super) fn kit_given(&mut self, inv: Option<&fnv_sim::Inventory>, forms: impl IntoIterator<Item = u32>) {
        self.tracker.rebase_some(inv, forms);
        self.tracker.moving(clock());
    }

    /// The server: player `id`'s things went to its body. The rounds spent ahead of its
    /// game's word, the cases it may ask for and its checksums that parted were of those
    /// things: kept, they would count against its next ones (§26.281).
    pub(super) fn died(&mut self, id: SessionId) {
        self.advanced.retain(|(s, _), _| *s != id);
        self.mod_credit.retain(|(s, _), _| *s != id);
        self.cases_owed.retain(|(s, _), _| *s != id);
        self.parted.remove(&id);
    }

    /// The server: player `id` is in godmode in this frame.
    pub(super) fn god_seen(&mut self, id: SessionId) {
        self.gods_at.insert(id, Instant::now());
    }

    /// The server: player `id` is in godmode or was within [`GOD_LINGERS`]: its game
    /// spends no rounds, so its hits cost none.
    pub(super) fn god_lately(&self, id: SessionId) -> bool {
        self.gods_at.get(&id).is_some_and(|t| t.elapsed() < GOD_LINGERS)
    }

    /// The server: player `id` left; `copy` is its character as its stand-in had it (read
    /// before the stand-in goes), saved by [`keep_characters`].
    pub(super) fn left(&mut self, id: SessionId, copy: Option<fnv_game::online::character::OnlineCharacter>) {
        if self.keeps.contains(&id) {
            if let Some(last) = self.last.remove(&id) {
                self.leaving.push((last, copy));
            }
        }
    }

    /// A closed session's share (`online::server::sessions::release`): everything kept of
    /// slot `slot`'s player but its character on its way to the database (`left`, before),
    /// so a new player in the slot starts with nothing of it.
    pub(super) fn forget(&mut self, slot: SessionId) {
        let other = |id: &SessionId| *id != slot;
        self.answered.remove(&slot);
        self.lookups.retain(|l| l.session != slot);
        self.parts.retain(|id| id != slot);
        self.heard.retain(|(id, _)| other(id));
        self.new_here.retain(other);
        self.returning.retain(|r| other(&r.0));
        self.keeps.remove(&slot);
        self.making.remove(&slot);
        self.intents_seen.remove(&slot);
        self.parted.remove(&slot);
        self.worn_told.retain(|(id, _)| other(id));
        self.shots.remove(&slot);
        self.spent_in.retain(|(id, _, _)| other(id));
        self.advanced.retain(|(id, _), _| other(id));
        self.gods_at.remove(&slot);
        self.mod_credit.retain(|(id, _), _| other(id));
        self.cases_owed.retain(|(id, _), _| other(id));
        self.fall_credit.remove(&slot);
        self.world_told.forget(slot);
        self.health_parted.remove(&slot);
        self.progress_in.retain(|(id, _, _)| other(id));
        self.xp_due.remove(&slot);
        self.save_due.remove(&slot);
        self.stolen.retain(|s| other(&s.0));
        self.crimes.retain(|c| other(&c.0));
        self.recounts.retain(|r| other(&r.0));
        self.special_points.remove(&slot);
        self.used.retain(|(id, _), _| other(id));
        self.quick.forget(slot);
        self.cares.forget(slot);
        self.to_check.retain(other);
        self.last.remove(&slot);
    }

    /// The client: a server that started again (a restart, a crash) welcomed it anew. That
    /// server has no character for it until it asks again: this game asks for its
    /// character again and takes the server's copy (its items as kept), and sends no
    /// intents meanwhile. Before, it went on as ready and never asked: the server, knowing no
    /// character, refused each intent (an item put on, taken off, used) and answered the
    /// item's count as 0, which took the item off this game's player until it joined again
    /// (the owner's report, 2026-12-08, §26.53).
    pub(super) fn server_anew(&mut self) {
        if self.ready.is_none() && !self.to_make {
            return;
        }
        info!("characters: the server started again: this player's character is asked for again, its items as the server keeps them");
        let serial = self.tracker.serial;
        self.tracker = super::server::holdings::Tracker::default();
        // The intents' numbers go on (a server that kept the session would not take a
        // number again).
        self.tracker.serial = serial;
        (self.ready, self.sent, self.asked, self.sent_leaving, self.to_make) = (None, None, None, false, false);
        (self.level_known, self.level_ahead, self.level_asked) = (None, None, None);
        self.parts = Default::default();
        self.trade_takes.clear();
    }

    /// The server: player `id`'s account's name (its number when none is known).
    pub(super) fn name_of(&self, id: SessionId) -> String {
        self.last.get(&id).map_or_else(|| format!("player {}", id.slot() + 1), |l| l.name.clone())
    }

    /// The server's database, once open.
    pub(super) fn store(&self) -> Option<&nvf_store::StoreThread> {
        self.store.as_ref()
    }

    /// The server: whether player `id` is yet to be sent to its place (its first join's or
    /// where it was), `online::life`'s next frame.
    pub(super) fn place_pending(&self, id: SessionId) -> bool {
        self.new_here.contains(&id) || self.returning.iter().any(|r| r.0 == id)
    }

    /// The server: what a request for player `id`'s character meets.
    fn asked(&self, id: SessionId) -> Asked {
        if self.lookups.iter().any(|l| l.session == id) {
            Asked::Reading
        } else if self.last.contains_key(&id) || self.keeps.contains(&id) {
            Asked::Held
        } else if self.making.contains_key(&id) {
            Asked::Making
        } else {
            Asked::Unknown
        }
    }

    /// The server: the public id reserved for the character player `id` is making (0: none).
    pub(super) fn making_id(&self, id: SessionId) -> u32 {
        self.making.get(&id).copied().unwrap_or(0)
    }

    /// The server: whether player `id` is making a character (its sheet is wanted).
    pub(super) fn waits_for_sheet(&self, id: SessionId) -> bool {
        self.making.contains_key(&id)
    }

    /// The server: player `id`'s sheet was taken: its character is kept from now on, and
    /// it starts at the first-join point (`online::life`). Its character's public id (0:
    /// none was given).
    pub(super) fn made_here(&mut self, id: SessionId) -> u32 {
        self.keeps.insert(id);
        self.new_here.push(id);
        self.making.remove(&id).unwrap_or(0)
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

    /// The client: the server took the new character, at `level`: it is kept from now on.
    pub(super) fn made(&mut self, level: i32) {
        self.to_make = false;
        self.ready = Some(Instant::now());
        self.level_known = Some(level);
    }

    /// The players new here since last asked (`online::life`).
    pub(super) fn take_new_here(&mut self) -> Vec<SessionId> {
        std::mem::take(&mut self.new_here)
    }

    /// The players back since last asked, with where they were (`online::life`).
    pub(super) fn take_returning(&mut self) -> Vec<(SessionId, FormId, [f32; 3], f32)> {
        std::mem::take(&mut self.returning)
    }

    /// The containers the database keeps (once, after it opened).
    pub(super) fn take_kept_containers(&mut self) -> Option<Vec<(String, Vec<nvf_store::ItemRow>)>> {
        self.kept_containers.take()
    }

    /// The loose references the database keeps, and whether they were seeded (once, after
    /// it opened).
    pub(super) fn take_kept_loose(&mut self) -> Option<(Vec<nvf_store::LooseRow>, bool)> {
        self.kept_loose.take()
    }

    /// The world's facts the database keeps and the days kept (once, after it opened).
    pub(super) fn take_kept_facts(&mut self) -> Option<(Vec<nvf_store::FactRow>, Option<f64>)> {
        self.kept_facts.take()
    }

    /// The server: player `id`'s character is saved soon (§26.54).
    pub(super) fn save_soon(&mut self, id: SessionId) {
        self.save_due.entry(id).or_insert_with(Instant::now);
    }

    /// The placed containers the database keeps, whether they were seeded, and the first
    /// run-time number free (once, after it opened).
    pub(super) fn take_kept_placed(&mut self) -> Option<(Vec<nvf_store::PlacedRow>, bool, u32)> {
        self.kept_placed.take()
    }
}

/// Seconds since the first call: the clock of `online::holdings`'s watch.
fn clock() -> f32 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f32()
}

/// What the server holds of player `id`'s item `form` (module notes): its stand-in's
/// count (its last kept character's while that is not on it yet); `None` before any
/// character of the player is known here.
pub(super) fn held(online_state: &OnlineState, chars: &crate::online::ServerCharacters, world: &fnv_sim::World<'_>, id: SessionId, form: u32) -> Option<i32> {
    held_by(&chars.characters, online_state.peers.stand_in(id), world, id, form)
}

pub(super) fn held_by(k: &Kept, actor: Option<FormId>, world: &fnv_sim::World<'_>, id: SessionId, form: u32) -> Option<i32> {
    let last = k.last.get(&id)?;
    let inv = match actor.filter(|_| !last.to_put).and_then(|a| world.peek(a)) {
        Some(s) => s.inventory.as_ref(),
        None => last.player.actor.inventory.as_ref(),
    };
    Some(inv.map_or(0, |i| i.count(FormId(form))))
}

/// The database's path: `server.sqlite3` in the home this game runs with.
pub(in crate::online) fn store_path() -> Option<std::path::PathBuf> {
    fnv_install::EngineHome::user().map(|h| h.root.join("server.sqlite3"))
}

/// `bytes` as the parts of `serial` for player `to` (`nvf_net::parts`).
pub(crate) fn parts(to: SessionId, serial: u32, bytes: &[u8]) -> Vec<net::Progress> {
    let to = to.slot();
    let chunks = nvf_net::parts::pack(bytes);
    let total = chunks.len() as u16;
    chunks.into_iter().enumerate().map(|(i, c)| net::Progress::CharacterPart { to, serial, index: i as u16, total, bytes: c }).collect()
}

/// What a `CharSync` carries: the items as the server holds them (counts by form), and,
/// for a progression the server answers (stage 3), the character and its attributes.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct SyncBody {
    pub(crate) items: std::collections::BTreeMap<u32, i32>,
    pub(crate) character: Option<fnv_game::online::character::Character>,
    pub(crate) special: Option<std::collections::BTreeMap<String, f32>>,
    /// The server's needs (§26.31, `needs::ORDER`), which the player's game takes. An older
    /// game reads past it.
    pub(crate) needs: Option<[f64; 4]>,
    /// The units that are not plain (a condition, mods; not the worn ones), which the
    /// player's game takes with the counts (§26.200, `stash::told_units`). An older game
    /// reads past it.
    pub(crate) units: Option<Vec<nvf_net::repl::TradeUnit>>,
}

impl SyncBody {
    /// As JSON: `items`, and `character` and `special` when it has them.
    pub(crate) fn to_bytes(&self) -> Vec<u8> {
        let mut v = serde_json::json!({ "items": self.items });
        if let Some(c) = &self.character {
            v["character"] = serde_json::to_value(c).unwrap_or_default();
        }
        if let Some(sp) = &self.special {
            v["special"] = serde_json::to_value(sp).unwrap_or_default();
        }
        if let Some(n) = &self.needs {
            v["needs"] = serde_json::to_value(n).unwrap_or_default();
        }
        if let Some(u) = &self.units {
            v["units"] = serde_json::to_value(u).unwrap_or_default();
        }
        serde_json::to_vec(&v).unwrap_or_default()
    }

    /// [`SyncBody::to_bytes`] read back.
    pub(crate) fn from_bytes(b: &[u8]) -> Result<SyncBody, String> {
        let v: serde_json::Value = serde_json::from_slice(b).map_err(|e| e.to_string())?;
        let items = serde_json::from_value(v.get("items").cloned().unwrap_or_default()).map_err(|e| e.to_string())?;
        let character = v.get("character").map(|c| serde_json::from_value(c.clone())).transpose().map_err(|e| e.to_string())?;
        let special = v.get("special").map(|c| serde_json::from_value(c.clone())).transpose().map_err(|e| e.to_string())?;
        let needs = v.get("needs").map(|c| serde_json::from_value(c.clone())).transpose().map_err(|e| e.to_string())?;
        let units = v.get("units").map(|c| serde_json::from_value(c.clone())).transpose().map_err(|e| e.to_string())?;
        Ok(SyncBody { items, character, special, needs, units })
    }

    /// The whole of `p`: its items, character and attributes.
    fn of(p: &fnv_game::online::character::OnlineCharacter) -> SyncBody {
        SyncBody { items: super::holdings::counts(p.actor.inventory.as_ref()), character: Some(p.character.clone()), special: Some(p.actor.actor_values.clone()), needs: Some(super::needs::of_extra(&p.extra)), units: Some(super::stash::told_units(p.actor.inventory.as_ref())) }
    }
}

/// A [`SyncBody`] as the parts of a `CharSync` (`online::holdings`).
pub(crate) fn sync_parts(to: SessionId, serial: u32, body: &SyncBody) -> Vec<net::Progress> {
    let to = to.slot();
    let bytes = body.to_bytes();
    let chunks = nvf_net::parts::pack(&bytes);
    let total = chunks.len() as u16;
    chunks.into_iter().enumerate().map(|(i, c)| net::Progress::CharSync { to, serial, index: i as u16, total, bytes: c }).collect()
}

/// How long after a player's XP changed on the server it is told its total: past the
/// event's own message (a kill's credit), which the player's game adds itself [design].
const XP_TOLD_AFTER: Duration = Duration::from_secs(2);

/// A character as the database keeps it: its inventory taken out as rows (one per
/// inventory group: form, count and what sets the group apart), level and XP beside it,
/// the rest as JSON (§16.2).
pub fn split_items(mut player: fnv_game::online::character::OnlineCharacter) -> nvf_store::CharacterRow {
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
        rev: nvf_store::CHARACTER_REV,
        id: 0,
    }
}

/// A kept character as a client takes it: its items put back in its inventory. A row
/// kept before items were rows (schema 1) has its inventory in its state, which stands.
pub fn join_items(row: &nvf_store::CharacterRow) -> Result<fnv_game::online::character::OnlineCharacter, String> {
    let mut player: fnv_game::online::character::OnlineCharacter = serde_json::from_slice(&row.state).map_err(|e| e.to_string())?;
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
        Some((Ok(mut s), p)) => {
            for n in s.opened_notes() {
                info!("characters: database: {n}");
            }
            info!("characters: the server's database is {} ({} characters kept), written on a thread of its own", p.display(), s.characters().map_or(0, |c| c.len()));
            // Stakes up when it last stopped go back to their characters, once, before any
            // character is read (§26.45).
            match s.return_stakes() {
                Ok(back) if back.is_empty() => {}
                Ok(back) => {
                    for (who, form, n) in &back {
                        info!("characters: {who}'s stake of {n} x {form:#010X}, up when the server stopped, given back");
                    }
                    info!("characters: {} stakes up when the server stopped given back to their characters", back.len());
                }
                Err(e) => error!("characters: the stakes kept could not be given back: {e}"),
            }
            match s.items_of_kind(nvf_store::OWNER_CONTAINER) {
                Ok(c) => k.kept_containers = Some(c),
                Err(e) => error!("characters: the containers kept could not be read: {e}"),
            }
            match (s.loose(), s.meta(nvf_store::META_LOOSE_SEEDED)) {
                (Ok(rows), Ok(seeded)) => k.kept_loose = Some((rows, seeded.is_some())),
                (Err(e), _) | (_, Err(e)) => error!("characters: the loose items kept could not be read: {e}"),
            }
            match (s.placed(), s.meta(nvf_store::META_PLACED_SEEDED), s.refs_from()) {
                (Ok(rows), Ok(seeded), Ok(from)) => k.kept_placed = Some((rows, seeded.is_some(), from)),
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => error!("characters: the placed containers kept could not be read: {e}"),
            }
            // The world's revisions (§26.54): the facts after the newest snapshot, the days
            // kept, and the revision this run goes on from.
            match (s.facts(), s.meta(nvf_store::META_WORLD_DAYS), s.top_rev()) {
                (Ok(facts), Ok(days), Ok(top)) => {
                    super::server::revisions::go_on_from(top);
                    k.kept_facts = Some((facts, days.and_then(|d| d.parse().ok())));
                }
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => error!("characters: the world's facts could not be read: {e}"),
            }
            match s.meta(super::server::events::META_STATE) {
                Ok(state) => k.kept_events = state,
                Err(e) => error!("characters: the events' state could not be read: {e} (their schedule starts again)"),
            }
            match s.script_rows() {
                Ok(rows) => k.kept_scripts = Some(rows),
                Err(e) => error!("characters: the scripts' stores could not be read: {e}"),
            }
            // Every bank account, read now: an account is there with its player away (§26.59).
            match k.banks.load(&s) {
                Ok(()) => info!("characters: the bank's {} accounts read ({} caps in all)", k.banks.accounts().count(), k.banks.total()),
                Err(e) => error!("characters: the bank's accounts could not be read: {e} (the bank is closed this run)"),
            }
            // What the players built in their houses (§26.130), before `placed` brings the
            // world to its rows.
            match super::server::building::load(&s) {
                Ok(n) => info!("characters: {n} built references read"),
                Err(e) => error!("characters: the built references could not be read: {e} (what was built is not kept as built this run)"),
            }
            // What stands at the capture points of the quest editor's (§26.294), likewise.
            match super::server::captures::load(&s) {
                Ok(n) => info!("characters: {n} things of the capture points read"),
                Err(e) => error!("characters: the things of the capture points could not be read: {e} (they are put there again)"),
            }
            // The merchants' next restocks (§26.230), before `vendors` finds the merchants.
            match super::server::vendors::load(&s) {
                Ok(n) => info!("characters: {n} merchants' next restocks read"),
                Err(e) => error!("characters: the merchants' next restocks could not be read: {e} (each restocks a whole time from now)"),
            }
            // The players' houses: who owns which, its guests, the lost and founds (§26.104).
            match super::server::housing::Rows::read(&s) {
                Ok(rows) => {
                    info!("characters: {} properties with an owner read", rows.len());
                    k.housing_rows = Some(rows);
                }
                Err(e) => error!("characters: the properties could not be read: {e} (every house is for sale this run)"),
            }
            // The players' own factions and their members (§26.123).
            match super::server::factions::Rows::read(&s) {
                Ok(rows) => {
                    info!("characters: {} factions read", rows.len());
                    k.faction_rows = Some(rows);
                }
                Err(e) => error!("characters: the factions could not be read: {e} (none this run)"),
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
    let copy = sim.and_then(|sim| nvf_play::script::with_world(rt, sim, |rt| fnv_game::online::character::OnlineCharacter::copy_of_player(&rt.game, 2)));
    let Some(p) = copy else {
        warn!("characters: this player's character could not be copied");
        return Vec::new();
    };
    // Test aid: forged needs (§26.31), as a forged game would say them.
    let mut p = p;
    if let Some(v) = *super::server::checks::FORGED_NEEDS.lock().unwrap_or_else(|e| e.into_inner()) {
        super::needs::set_extra(&mut p.extra, v);
        warn!("characters: test aid: this player's character says needs {v:?}");
    }
    let bytes = serde_json::to_vec(&p).unwrap_or_default();
    k.serial = k.serial.wrapping_add(1);
    info!("characters: this player's character sent to the server ({} bytes before packing)", bytes.len());
    parts(SessionId::SERVER, k.serial, &bytes)
}

/// Put `p` on stand-in `r` (module notes), keeping what the stand-in itself sets on its
/// actor (`online::stand_ins`: its AI off, sneaking as its player, a test's ghost).
fn put_on_stand_in(g: &mut fnv_game::Game, r: FormId, p: &fnv_game::online::character::OnlineCharacter) -> Result<(), String> {
    let own = g.extra.get(&r).map(|x| (x.ai_off, x.ghost, x.force_sneak));
    p.put_on_actor(g, r)?;
    if let Some((ai_off, ghost, sneak)) = own {
        let x = g.extra.entry(r).or_default();
        (x.ai_off, x.ghost, x.force_sneak) = (ai_off, ghost, sneak);
    }
    // The character's level, which the stand-in's maximum health and the like follow as
    // the player's game's do (`Game::actor_level`, `Game::max_health`; §26.13).
    // And its skills, tags and spent points with them, which a Stimpak's heal and the
    // like read (the player's game's base skills, worked out with the character as the
    // game's own player).
    let skills = p.as_player(g, |g| {
        let mut s = [0.0; 14];
        for (v, code) in s.iter_mut().zip(fnv_game::actor_values::SKILLS) {
            *v = g.base_actor_value(FormId::PLAYER_REF, code).unwrap_or(0.0);
        }
        s
    });
    let x = g.extra.entry(r).or_default();
    x.level = Some(p.character.level.unwrap_or(1).max(1));
    x.player_skills = skills.ok().map(|(s, _)| s);
    Ok(())
}

/// The server's copy of a player's character from its stand-in `r`, or `None` when
/// there is none to read.
pub(super) fn copy_of_stand_in(rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, r: FormId) -> Option<fnv_game::online::character::OnlineCharacter> {
    let mut p = nvf_play::script::with_world(rt, sim, |rt| fnv_game::online::character::OnlineCharacter::copy_of_actor(&rt.game, r, 2))?;
    // The level and skills put on the stand-in are the character's, kept beside (`put_on_stand_in`).
    (p.extra.level, p.extra.player_skills) = (None, None);
    Some(p)
}

/// The server saves player `id` itself (module notes): its last kept character with the
/// server's parts from `server` (its stand-in's copy; none: as last kept).
fn save_by_server(store: &nvf_store::StoreThread, last: &mut Last, server: Option<&fnv_game::online::character::OnlineCharacter>, why: &str) {
    let player = match server {
        // The stand-in has no character (`OnlineCharacter::copy_of_actor`): the server's own.
        Some(s) => super::ownership::compose(&fnv_game::online::character::OnlineCharacter { character: last.player.character.clone(), ..s.clone() }, &last.player),
        None => last.player.clone(),
    };
    last.player = player.clone();
    let name = last.name.clone();
    let row = nvf_store::CharacterRow { account: Some(name.clone()), id: last.public, ..split_items(player) };
    info!("characters: the server saves {name}'s character ({why}: {} bytes, {} item rows, level {}, {} XP)", row.state.len(), row.items.len(), row.level, row.xp);
    store.audit("save-server", &name, &format!("{why}: {} bytes, {} item rows", row.state.len(), row.items.len()));
    store.save_character(&name, row);
}

/// The server saves every player it keeps a character for, from their stand-ins.
pub(super) fn save_all_by_server(online_state: &mut OnlineState, chars: &mut crate::online::ServerCharacters, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, why: &str) {
    let actors: Vec<(SessionId, Option<FormId>)> = chars.characters.last.keys().map(|id| (*id, online_state.peers.stand_in(*id))).collect();
    save_these_by_server(&mut chars.characters, &actors, rt, sim, why);
}

/// [`save_all_by_server`] of the players `actors` names, with their stand-ins.
fn save_these_by_server(k: &mut Kept, actors: &[(SessionId, Option<FormId>)], rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, why: &str) {
    let Some(store) = k.store.as_ref() else { return };
    for &(id, actor) in actors {
        let Some(last) = k.last.get_mut(&id).filter(|_| k.keeps.contains(&id)) else { continue };
        // A character not yet on its stand-in is not read back from it.
        let server = actor.filter(|_| !last.to_put).and_then(|r| copy_of_stand_in(rt, sim, r));
        save_by_server(store, last, server.as_ref(), why);
    }
    // The world's days with them (§26.54): a world restored from an older snapshot has its
    // clock moved on to these.
    if let Ok(c) = sim.world.calendar() {
        store.set_meta(nvf_store::META_WORLD_DAYS, c.days_passed.to_string());
    }
}

/// A stand-in's inventory, or the last kept character's while it is not on its stand-in.
fn truth<'a>(k: &'a mut std::collections::BTreeMap<SessionId, Last>, world: &'a mut fnv_sim::World<'_>, id: SessionId, actor: Option<FormId>) -> Option<&'a mut fnv_sim::Inventory> {
    let last = k.get_mut(&id)?;
    match actor.filter(|_| !last.to_put) {
        Some(a) => world.inventory_mut(a).ok(),
        None => Some(last.player.actor.inventory.get_or_insert_with(fnv_sim::Inventory::new)),
    }
}

/// The server's repair of a player's item (online-server.md §26.199): the unit of
/// `target` nearest the condition the player's game told (`from`, scaled) is repaired on
/// the stand-in with what the intent before named (`with`), by the server's rules:
///
/// - a like item's parts: the item is on the target's repair list (or Jury Rigging's, by
///   the character's perks), a spare unit of it is held and used up, the condition by
///   the game's formula at the character's Repair skill on the server;
/// - a repair kit: a weapon, one kit held and used up, the kit's own rule;
/// - a vendor: within reach, the vendor's Repair skill and the game's price; the caps go
///   from the stand-in to the vendor.
///
/// What the player's game made of it is not asked: the server's condition is the truth
/// (kept, priced at a barter, what the next join gives).
#[allow(clippy::too_many_arguments)]
fn server_repair(k: &mut Kept, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, id: SessionId, actor: Option<FormId>, who: &str, target: FormId, from: i32, with: Option<(u8, u32, i32)>) -> Result<(), String> {
    use fnv_game::repair;
    use nvf_net::net::intent;
    let actor = actor.ok_or("no body for the player here yet")?;
    let (kind, form, value) = with.ok_or("a repair with nothing named")?;
    let unscale = |v: i32| (v as f32 / net::CONDITION_SCALE).clamp(0.0, 1.0);
    let from = unscale(from);
    let item = sim.forms.item(target).ok_or("no such item")?;
    let weapon = matches!(item.kind, fnv_sim::forms::ItemKind::Weapon);
    if !weapon && !matches!(item.kind, fnv_sim::forms::ItemKind::Armor) {
        return Err(format!("{:#010X} is neither a weapon nor apparel", target.0));
    }
    let worth = item.value.unwrap_or(0);
    let forms = sim.forms;
    let (was, to, what) = match kind {
        intent::REPAIR_PART => {
            let source = FormId(form);
            let (skill, allowed) = super::server::characters::as_character(k, id, Some(actor), rt, sim, |g| {
                let skill = fnv_game::functions::actor_value_capped(g, FormId::PLAYER_REF, fnv_game::actor_values::REPAIR) as f32;
                (skill, repair::repairs_with(target, source, &g.player_repair_list(target, [source])))
            })?;
            if !allowed {
                return Err(format!("{:#010X} is not repaired with {form:#010X}", target.0));
            }
            let settings = repair::MergeSettings::from_settings(|n| forms.setting_f32(n));
            let inv = truth(&mut k.last, &mut sim.world, id, Some(actor)).ok_or("no character known")?;
            let (was, to) = super::holdings::repair_with_part(inv, target, from, source, unscale(value), |t, s| repair::merged_condition(&settings, t, s, skill))?;
            (was, to, format!("with {} (Repair {skill:.0})", sim.name(source).unwrap_or("?")))
        }
        intent::REPAIR_KIT => {
            let kit = FormId(form);
            let (skill, is_kit) = super::server::characters::as_character(k, id, Some(actor), rt, sim, |g| (fnv_game::functions::actor_value_capped(g, FormId::PLAYER_REF, fnv_game::actor_values::REPAIR) as f32, g.is_weapon_repair_kit(kit)))?;
            if !is_kit || !weapon {
                return Err(format!("{:#010X} is not repaired with the kit {form:#010X}", target.0));
            }
            let inv = truth(&mut k.last, &mut sim.world, id, Some(actor)).ok_or("no character known")?;
            if inv.count(kit) < 1 {
                return Err(format!("kit {form:#010X} used, none held"));
            }
            let (was, to) = super::holdings::repair_unit(inv, target, from, |c| Some(repair::kit_condition(c, skill)))?;
            inv.remove(kit, 1);
            (was, to, format!("with a kit (Repair {skill:.0})"))
        }
        intent::REPAIR_VENDOR => {
            let vendor = FormId(form);
            rt.game.merchant_in_reach(&sim.world, actor, vendor).map_err(|e| format!("vendor {form:#010X} out of reach: {e}"))?;
            let skill = nvf_play::script::with_world(rt, sim, |rt| fnv_game::functions::actor_value_capped(&mut rt.game, vendor, fnv_game::actor_values::REPAIR) as f32);
            let settings = repair::RepairSettings::from_settings(|n| forms.setting_f32(n));
            let caps = sim.world.item_count(actor, repair::CAPS).unwrap_or(0);
            let mut cost = 0;
            let inv = truth(&mut k.last, &mut sim.world, id, Some(actor)).ok_or("no character known")?;
            let (was, to) = super::holdings::repair_unit(inv, target, from, |c| match repair::vendor_quote(&settings, worth, c, skill) {
                repair::Quote::Repair { to, cost: asked } if i64::from(asked) <= i64::from(caps) => {
                    cost = asked;
                    Some(to)
                }
                _ => None,
            })?;
            if cost > 0 {
                let _ = sim.world.remove_item(actor, repair::CAPS, cost as i32);
                let _ = sim.world.add_item(vendor, repair::CAPS, cost as i32);
            }
            (was, to, format!("by {} for {cost} caps (its Repair {skill:.0})", sim.ref_name(None, form).unwrap_or("?")))
        }
        _ => return Err(format!("a repair with intent kind {kind}")),
    };
    info!("holdings: {who}'s {} repaired {:.0}% -> {:.0}% {what}", sim.name(target).unwrap_or("?"), was * 100.0, to * 100.0);
    Ok(())
}

/// A doctor's care a player's game told (`intent::CARE`, §26.246), given to the stand-in
/// `actor` by the game's own scripts (`fnv_game::online::services`) once the line's caps are
/// paid. What was done, in words, or why not (nothing changed, nothing paid with).
fn give_care(k: &mut Kept, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, id: SessionId, actor: Option<FormId>, care: fnv_game::online::services::Care) -> Result<String, String> {
    let a = actor.ok_or("no body for the player here yet")?;
    let now = Instant::now();
    let price = rt.game.care_price(care.line);
    k.cares.affords(id, care, price, now)?;
    let look = |rt: &mut nvf_play::script::Runtime| (rt.game.health_now_and_full(a).0, super::needs::of(&mut rt.game, a)[0]);
    let (before, after) = nvf_play::script::with_world(rt, sim, |rt| {
        let before = look(rt);
        rt.game.give_care(a, care).map(|()| (before, look(rt)))
    })?;
    k.cares.took(id, care, price, now);
    let what = care.stage.map_or("the line itself".to_string(), |(q, s)| format!("{} stage {s}", rt.game.data.name(q)));
    Ok(format!("{what}, {price} caps: health {:.0} -> {:.0}, rads {:.0} -> {:.0}", before.0, after.0, before.1, after.1))
}

/// The server (module notes, `online::holdings`): its own moves on the stand-ins, then each
/// player's intents (taken when the stand-in has the item, else answered with the
/// server's counts) and checksums (one that parts twice in a row is answered with the
/// whole inventory); the worn items a player's state names that its stand-in does not
/// hold are logged, and shots with no ammunition spent. What to send.
///
/// An item used (`intent::USE`: an aid item, a book, food) goes the operations' way
/// (`server::ops`, §26.45): the message once (its session and number: a copy heard again
/// is not taken again, so an item is not used up twice nor its effects had twice), checked
/// against the stand-in, taken by the game's rules (`Game::consume`, `read_book`), then
/// kept as an operation (the character's rows in the database at once). The rest (spent
/// ammunition, put on, taken off, worn down) are frequent and stay on the stand-in, kept
/// with the character's save, the message's number guarding them the same.
#[allow(clippy::too_many_arguments)]
fn server_holdings(
    k: &mut Kept,
    ops: &mut super::server::ops::Ops,
    actors: &std::collections::BTreeMap<SessionId, (Option<FormId>, Option<net::PlayerState>)>,
    rt: &mut nvf_play::script::Runtime,
    sim: &mut nvf_play::sim::SimState,
    heard: Vec<(SessionId, net::Progress)>,
) -> Vec<net::Progress> {
    use super::server::ops::{Command, Holder, Key, Live};
    use nvf_net::net::intent;
    let stand_ins: std::collections::BTreeMap<SessionId, Option<FormId>> = actors.iter().map(|(id, a)| (*id, a.0)).collect();
    let mut out = Vec::new();
    let name = |k: &Kept, id: SessionId| k.last.get(&id).map_or_else(|| format!("player {}", id.slot() + 1), |l| l.name.clone());
    // The server's own moves of the player's items are on it already: each made whole, with
    // its other side, by `server::ops` (stage 4).
    for (id, form) in std::mem::take(&mut k.recounts) {
        let actor = actors.get(&id).and_then(|a| a.0);
        if let Some(inv) = truth(&mut k.last, &mut sim.world, id, actor) {
            out.push(net::Progress::CharDelta { to: id.slot(), items: vec![(form, inv.count(FormId(form)))], health: None, xp: None });
        }
    }
    let mut checks = Vec::new();
    for (id, what) in heard {
        match what {
            net::Progress::Intents { serial, list } => {
                // Once (module notes): a copy of the message heard again takes nothing.
                if !ops.first(Key { session: id, kind: "intents", serial }) {
                    info!("holdings: {}'s intents #{serial} heard again: not taken again", name(k, id));
                    continue;
                }
                let seen = k.intents_seen.entry(id).or_default();
                *seen = (*seen).max(serial);
                let actor = actors.get(&id).and_then(|a| a.0);
                let current = k.last.get(&id).is_some_and(|l| !l.to_put) && actor.is_some_and(|a| sim.world.peek(a).is_some());
                for (kind, form, value) in list {
                    let f = FormId(form);
                    let sig = sim.forms.sig(f);
                    // A use of an ingestible by the game's rules, on the stand-in (its
                    // effects there; the client's own are the player's, stage 2).
                    let taken = if kind == intent::USE && sig == Some(*b"BOOK") && current {
                        // A skill book: taken off the stand-in, its skill raised by the
                        // game's rules there (stage 3).
                        let a = actor.expect("current");
                        let r = truth(&mut k.last, &mut sim.world, id, actor).map_or(Err("no character known".to_string()), |inv| super::holdings::apply(inv, kind, form, value));
                        if r.is_ok() {
                            // The world lent to the scripts once for every book (stage 5).
                            nvf_play::script::with_world(rt, sim, |rt| {
                                for _ in 0..value {
                                    rt.game.read_book(a, f);
                                }
                            });
                        }
                        r
                    } else if kind == intent::QUICK {
                        // A quick slot's word for the use it goes with (§26.141).
                        k.quick.credit(id, form, value, Instant::now());
                        Ok(())
                    } else if kind == intent::USE && sig == Some(*b"ALCH") && current && rt.game.is_poison(f) {
                        // A weapon poison (§26.182): on the stand-in's weapon in hand, for
                        // the hits the server takes from this player; the stand-in does
                        // not drink it (before, `consume` poisoned the player itself).
                        let a = actor.expect("current");
                        let has = sim.world.item_count(a, f).unwrap_or(0);
                        if has < value || value <= 0 {
                            Err(format!("{value} of {form:#010X} used, {has} held"))
                        } else {
                            nvf_play::script::with_world(rt, sim, |rt| match rt.game.use_poison_online(a, f) {
                                fnv_game::weapon_poison::PoisonUse::Applied { weapon } => {
                                    let _ = rt.game.world.remove_item(a, f, value);
                                    info!("holdings: {}'s {} poisoned with {}", name(k, id), rt.game.data.name(weapon), rt.game.data.name(f));
                                    Ok(())
                                }
                                _ => Err(format!("poison {form:#010X}: no weapon in hand that takes one")),
                            })
                        }
                    } else if kind == intent::USE && sig == Some(*b"ALCH") && current && rt.game.is_weapon_repair_kit(f) {
                        // A weapon repair kit used as an aid item (§26.201): its script
                        // repairs the player's weapon, and the server has no player (before,
                        // `consume` took the kit and repaired nothing: the repair was lost at
                        // the next join). The server's repair by a kit, on the stand-in's
                        // weapon in hand.
                        let a = actor.expect("current");
                        let forms = sim.forms;
                        let in_hand = sim.world.inventory_mut(a).ok().and_then(|inv| {
                            let weapon = inv.equipped().into_iter().find(|w| forms.item(*w).is_some_and(|i| matches!(i.kind, fnv_sim::forms::ItemKind::Weapon)))?;
                            Some((weapon, inv.condition_in_use(weapon)?))
                        });
                        match in_hand {
                            Some((weapon, c)) if value == 1 => {
                                let who = name(k, id);
                                server_repair(k, rt, sim, id, Some(a), &who, weapon, (c * net::CONDITION_SCALE).round() as i32, Some((intent::REPAIR_KIT, form, 0)))
                            }
                            Some(_) => Err(format!("{value} kits {form:#010X} used at once")),
                            None => Err(format!("kit {form:#010X} used, no weapon in hand")),
                        }
                    } else if kind == intent::USE && sig == Some(*b"ALCH") && current {
                        let a = actor.expect("current");
                        let has = sim.world.item_count(a, f).unwrap_or(0);
                        if has < value || value <= 0 {
                            Err(format!("{value} of {form:#010X} used, {has} held"))
                        } else {
                            // The server's quick slots and healing items (§26.141): as many
                            // as its count allows are taken, the rest refused.
                            let rules = super::quick_use_rules();
                            let healing = rules.heal_cooldown > 0.0 && nvf_play::online::quick_use::is_healing_for(rt, sim, a, f);
                            let full_ap = nvf_play::script::with_world(rt, sim, |rt| {
                                use fnv_game::actor_values::ACTION_POINTS;
                                fnv_game::functions::actor_value_parts(&mut rt.game, a, ACTION_POINTS).map_or(0.0, |[base, modifier, _]| base + modifier + fnv_game::functions::actor_value_temporary(&rt.game, a, ACTION_POINTS))
                            }) as f32;
                            let rate = sim.world.setting_f32("fActionPointsRestoreRate").unwrap_or(0.06);
                            let (n, why) = k.quick.judge(id, form, value, healing, full_ap, rate, rules, Instant::now());
                            // The world lent to the scripts once for every unit (stage 5).
                            let r = nvf_play::script::with_world(rt, sim, |rt| (0..n).try_for_each(|_| rt.game.consume(a, f).map(|_| ())));
                            match why {
                                Some(refusal) => {
                                    info!("quick use: {}'s {} of {form:#010X}: {n} taken, the rest refused: {refusal:?}", name(k, id), value);
                                    k.quick.told.push((id, refusal));
                                    // The server's count of it and its health, now (its game
                                    // used it and healed).
                                    let count = sim.world.item_count(a, f).unwrap_or(0);
                                    let (now, _) = nvf_play::script::with_world(rt, sim, |rt| rt.game.health_now_and_full(a));
                                    out.push(net::Progress::CharDelta { to: id.slot(), items: vec![(form, count)], health: Some(now as f32), xp: None });
                                    if n == 0 {
                                        Err(format!("{refusal:?}"))
                                    } else {
                                        r
                                    }
                                }
                                None => r,
                            }
                        }
                    } else if matches!(kind, intent::REPAIR_PART | intent::REPAIR_KIT | intent::REPAIR_VENDOR) {
                        // What the repair that follows is made with (§26.199).
                        k.repair_with.insert(id, (kind, form, value));
                        Ok(())
                    } else if kind == intent::CARE_BY {
                        // Who gives the care that follows, by which line (§26.246).
                        k.cares.by(id, form, value);
                        Ok(())
                    } else if kind == intent::CARE {
                        let who = name(k, id);
                        match k.cares.care(id, form, value).ok_or_else(|| "a care by nobody named".to_string()).and_then(|c| give_care(k, rt, sim, id, actor.filter(|_| current), c)) {
                            Ok(told) => {
                                info!("doctors: {who} seen to: {told}");
                                k.save_soon(id);
                            }
                            Err(why) => {
                                warn!("doctors: {who}'s care not given: {why}");
                                if let Some(store) = k.store.as_ref() {
                                    store.audit("refused-care", &who, &why);
                                }
                            }
                        }
                        // The server's health and needs, now: the same as its game's when the
                        // care was taken, else what they were.
                        if let Some(a) = actor.filter(|a| current && !rt.game.is_dead(*a)) {
                            let (health, needs) = nvf_play::script::with_world(rt, sim, |rt| (rt.game.health_now_and_full(a).0, super::needs::of(&mut rt.game, a)));
                            out.push(net::Progress::CharDelta { to: id.slot(), items: Vec::new(), health: Some(health as f32), xp: None });
                            let items = truth(&mut k.last, &mut sim.world, id, actor).map(|i| super::holdings::counts(Some(i))).unwrap_or_default();
                            k.serial = k.serial.wrapping_add(1);
                            out.extend(sync_parts(id, k.serial, &SyncBody { items, needs: Some(needs), ..SyncBody::default() }));
                        }
                        Ok(())
                    } else if kind == intent::REPAIR {
                        let with = k.repair_with.remove(&id);
                        let who = name(k, id);
                        server_repair(k, rt, sim, id, actor.filter(|_| current), &who, f, value, with)
                    } else if kind == intent::MODS {
                        // The weapon in hand's mods (§26.37): on the stand-in's unit, each
                        // mod put on paid with its item (held, or spent lately).
                        let slots = sim.forms.item(f).and_then(|i| i.weapon_traits.as_ref()).map_or([None; 3], |t| t.mods);
                        let credit = &mut k.mod_credit;
                        let r = match truth(&mut k.last, &mut sim.world, id, actor) {
                            Some(inv) => super::holdings::apply_mods(inv, f, slots, value, |m| match credit.get_mut(&(id, m)) {
                                Some(n) if *n > 0 => {
                                    *n -= 1;
                                    true
                                }
                                _ => false,
                            }),
                            None => Err("no character known".into()),
                        };
                        r.map(|moved| {
                            info!("holdings: {}'s {form:#010X} has mods {value} now", name(k, id));
                            for (m, d) in moved {
                                // Taken off the stand-in here: the player's spend of it, when
                                // told, is not taken again.
                                if d < 0 {
                                    *k.advanced.entry((id, m)).or_default() -= d;
                                }
                            }
                        })
                    } else if kind == intent::SPENT && k.advanced.get(&(id, form)).is_some_and(|&a| a > 0) {
                        // Spent already by the server for its hits (`hits`): only the rest.
                        let a = k.advanced.entry((id, form)).or_default();
                        let skip = (*a).min(value.max(0));
                        *a -= skip;
                        let rest = value - skip;
                        if rest > 0 {
                            let r = truth(&mut k.last, &mut sim.world, id, actor).map_or(Err("no character known".to_string()), |inv| super::holdings::apply(inv, kind, form, rest));
                            if r.is_ok() {
                                k.spent_in.push((id, form, rest));
                            }
                            r
                        } else {
                            Ok(())
                        }
                    } else {
                        let r = match truth(&mut k.last, &mut sim.world, id, actor) {
                            Some(inv) => super::holdings::apply(inv, kind, form, value),
                            None => Err("no character known".into()),
                        };
                        if kind == intent::SPENT && r.is_ok() {
                            k.spent_in.push((id, form, value));
                            // Caps paid: a doctor's price among them (§26.246).
                            if f == fnv_game::repair::CAPS {
                                k.cares.paid(id, value, Instant::now());
                            }
                            // An item mod spent (put on a weapon not in hand): it pays
                            // for that mod when the weapon's mods are told (§26.37).
                            if sig == Some(*b"IMOD") {
                                *k.mod_credit.entry((id, form)).or_default() += value;
                            }
                        }
                        r
                    };
                    if kind == intent::USE && sig == Some(*b"ALCH") && taken.is_ok() {
                        k.used.insert((id, form), Instant::now());
                    }
                    // A box spent for what is in it (§26.261): its script ran in the player's
                    // game alone, the server gives the same.
                    if let Some(given) = (kind == intent::SPENT && taken.is_ok()).then(|| fnv_game::online::unpack::contents(rt.game.data, f)).flatten() {
                        let who = name(k, id);
                        if let Some(inv) = truth(&mut k.last, &mut sim.world, id, actor) {
                            for (item, n) in given {
                                let n = n.saturating_mul(value);
                                inv.add(item, n);
                                info!("holdings: {who} opened {value} of {}: {n} of {}", rt.game.data.name(f), rt.game.data.name(item));
                            }
                        }
                        let mut live = Live { world: &mut sim.world, kept: k, actors: stand_ins.clone() };
                        ops.keep(&mut live, Command::new("open", &who, format!("{value} of {form:#010X}"), fnv_game::online::ops::Plan::new()).rows_of(Holder::Player(id)));
                    }
                    // A use taken: kept as an operation, the character's rows at once.
                    if kind == intent::USE && taken.is_ok() {
                        let who = name(k, id);
                        let mut live = Live { world: &mut sim.world, kept: k, actors: stand_ins.clone() };
                        ops.keep(&mut live, Command::new("use", &who, format!("{value} of {form:#010X}"), fnv_game::online::ops::Plan::new()).rows_of(Holder::Player(id)));
                    }
                    if kind == intent::SPENT && sig == Some(*b"AMMO") {
                        k.shots.entry(id).or_default().1 += i64::from(value);
                        if taken.is_ok() {
                            let owed = k.cases_owed.entry((id, form)).or_default();
                            *owed = owed.saturating_add(value).clamp(0, CASES_OWED_MOST);
                        }
                    }
                    if let Err(why) = taken {
                        warn!("holdings: {}'s intent {kind} of {form:#010X} ({value}) not taken: {why}", name(k, id));
                        if let Some(store) = k.store.as_ref() {
                            store.audit("refused-intent", &name(k, id), &why);
                        }
                        // The server's count, only of a character it knows: with none known
                        // (not read yet) it knows no count, and 0 would take the item off the
                        // player's game (§26.53).
                        if let Some(inv) = truth(&mut k.last, &mut sim.world, id, actor) {
                            out.push(net::Progress::CharDelta { to: id.slot(), items: vec![(form, inv.count(f))], health: None, xp: None });
                        }
                    }
                }
            }
            net::Progress::InvCheck { serial, sum } => checks.push((id, serial, sum)),
            // A hurt of the player's own world (stage 2): a loss only, within a bound.
            net::Progress::Hurt { cause, amount } => {
                let Some(a) = actors.get(&id).and_then(|a| a.0).filter(|_| k.last.get(&id).is_some_and(|l| !l.to_put)) else { continue };
                // Not on a dead stand-in (§26.143): one late from before its death would
                // hurt it again once it is up.
                if rt.game.is_dead(a) {
                    debug!("holdings: {} hurt by its world ({cause}) while dead: nothing taken", name(k, id));
                    continue;
                }
                if amount > super::holdings::HURT_MAX {
                    warn!("holdings: {} says it lost {amount:.0} health at once: {} taken", name(k, id), super::holdings::HURT_MAX);
                }
                let mut amount = amount.clamp(0.0, super::holdings::HURT_MAX);
                // The server's own fall damage taken already (§26.31): not again.
                let who = name(k, id);
                if let Some((left, at)) = k.fall_credit.get_mut(&id) {
                    if at.elapsed() < FALL_HURT_WINDOW {
                        let part = amount.min(*left);
                        (*left, amount) = (*left - part, amount - part);
                        debug!("holdings: {who} hurt by its world: {part:.1} of it the server's fall damage, taken already");
                    }
                    if *left <= 0.0 || at.elapsed() >= FALL_HURT_WINDOW {
                        k.fall_credit.remove(&id);
                    }
                }
                debug!("holdings: {} hurt by its world ({cause}): {amount:.1}", name(k, id));
                k.world_told.add(id, amount, Instant::now());
                super::holdings::hurt_stand_in(&mut rt.game, a, amount);
            }
            net::Progress::Gain { serial, reference, form, count } => {
                let seen = k.intents_seen.entry(id).or_default();
                *seen = (*seen).max(serial);
                let actor = actors.get(&id).and_then(|a| a.0);
                let r = FormId(reference);
                // A case its shots left (§26.232): the ammunition's own, one a round spent at
                // most (its game rolls the chance).
                let case = sim.forms.sig(r) == Some(*b"AMMO");
                let check = (|| -> Result<(), String> {
                    if case {
                        if fnv_game::nvse::ammo_case(&rt.game, r) != Some(FormId(form)) {
                            return Err(format!("a round of it leaves no {form:#010X}"));
                        }
                        let owed = k.cases_owed.entry((id, reference)).or_default();
                        if !(1..=*owed).contains(&count) {
                            return Err(format!("{count} cases for {owed} rounds spent"));
                        }
                        *owed -= count;
                        return Ok(());
                    }
                    if !(1..=GAIN_MAX).contains(&count) {
                        return Err(format!("{count} at once"));
                    }
                    let a = actor.ok_or("no stand-in")?;
                    // A use's gain (an empty bottle): the ingestible used lately, whose
                    // effects' scripts can give it (stage 3).
                    if sim.forms.sig(r) == Some(*b"ALCH") {
                        if !k.used.get(&(id, reference)).is_some_and(|t| t.elapsed() < USE_GAIN_WINDOW) {
                            return Err("nothing of that used lately".into());
                        }
                        if !fnv_game::online::character::use_gives_item(rt.game.data, r, FormId(form)) {
                            return Err(format!("using it gives no {form:#010X}"));
                        }
                        return Ok(());
                    }
                    if k.harvested.get(&reference).is_some_and(|t| t.elapsed() < REGROW) {
                        return Err("harvested already".into());
                    }
                    let base = sim.world.peek(r).map(|s| s.base).or_else(|| sim.world.placed.get(r).map(|p| p.base));
                    if base.and_then(|b| sim.forms.sig(b)) != Some(*b"ACTI") {
                        return Err("no activator".into());
                    }
                    let script = nvf_play::script::with_world(rt, sim, |rt| rt.game.ref_script(r)).ok_or("no script")?;
                    if !fnv_game::online::character::script_adds_item(rt.game.data, script, FormId(form)) {
                        return Err(format!("its script gives no {form:#010X}"));
                    }
                    nvf_play::script::with_world(rt, sim, |rt| rt.game.in_reach(a, r)).map(|_| ())
                })();
                let who = name(k, id);
                match check.and_then(|()| truth(&mut k.last, &mut sim.world, id, actor).ok_or_else(|| "no character known".to_string())) {
                    Ok(inv) => {
                        inv.add(FormId(form), count);
                        if case {
                            // As frequent as the shots: neither audited nor told at info.
                            debug!("holdings: {who}'s shots of {r} left it {count} of {form:#010X}");
                            continue;
                        }
                        if sim.forms.sig(r) != Some(*b"ALCH") {
                            k.harvested.insert(reference, Instant::now());
                        }
                        info!("holdings: {who} gained {count} of {form:#010X} from {r}");
                        if let Some(store) = k.store.as_ref() {
                            store.audit("gain", &who, &format!("{count} of {form:#010X} from {reference:#010X}"));
                        }
                    }
                    Err(why) => {
                        warn!("holdings: {who}'s gain of {count} of {form:#010X} from {r} not given: {why}");
                        if let Some(store) = k.store.as_ref() {
                            store.audit("refused-gain", &who, &why);
                        }
                        if let Some(inv) = truth(&mut k.last, &mut sim.world, id, actor) {
                            out.push(net::Progress::CharDelta { to: id.slot(), items: vec![(form, inv.count(FormId(form)))], health: None, xp: None });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for (id, serial, sum) in checks {
        // Not before the intents it follows are taken.
        if k.intents_seen.get(&id).copied().unwrap_or(0) < serial {
            continue;
        }
        let (actor, state) = actors.get(&id).copied().unwrap_or((None, None));
        let Some(inv) = truth(&mut k.last, &mut sim.world, id, actor) else { continue };
        let counts = super::holdings::counts(Some(inv));
        let held = |f: u32| f != 0 && counts.get(&f).copied().unwrap_or(0) > 0;
        // Worn items its state names that the stand-in does not hold: not put on it.
        if let Some(st) = state {
            for f in std::iter::once(st.weapon).chain(st.worn[..usize::from(st.worn_len).min(st.worn.len())].iter().copied()) {
                // A non-playable one (the Fists, the Pip-Boy glove) is its own, not an item
                // [observed: the live check of 2026-12-01, 0x000001F4 in hand].
                let innate = f == FISTS || sim.forms.item(FormId(f)).is_none_or(|i| i.non_playable);
                if f != 0 && !innate && !held(f) && k.worn_told.insert((id, f)) {
                    warn!("holdings: {} wears {f:#010X}, which its stand-in does not hold: not put on it", name(k, id));
                }
            }
            // Shots with no ammunition spent (logged) [design: a melee weapon or a
            // thrown one spends none; this only points at a client that tells nothing].
            let (at, spent) = k.shots.get(&id).copied().unwrap_or((st.attacks, 0));
            if st.attacks.wrapping_sub(at) >= 20 && spent == 0 && st.weapon != 0 {
                info!("holdings: {} attacked {} times with {:#010X} and spent no ammunition", name(k, id), st.attacks.wrapping_sub(at), st.weapon);
            }
            k.shots.insert(id, (st.attacks, 0));
            // Its health as its state shows it (percent) against the stand-in's: two that
            // part in a row are answered with the server's (stage 2).
            // Not while the server holds it dead (`online::life`): its game shows the downed
            // screen until it comes back [observed: the live check of 2026-12-01].
            if let (Some(a), true, false) = (actor.filter(|a| !rt.game.is_dead(*a)), k.last.get(&id).is_some_and(|l| !l.to_put), st.health == net::HEALTH_UNKNOWN) {
                let (now, full) = nvf_play::script::with_world(rt, sim, |rt| rt.game.health_now_and_full(a));
                let ours = if full > 0.0 { (now / full * 100.0).clamp(0.0, 100.0) } else { 0.0 };
                if (ours - f64::from(st.health)).abs() > HEALTH_SLACK {
                    let n = k.health_parted.entry(id).or_default();
                    *n += 1;
                    if *n >= 2 {
                        k.health_parted.remove(&id);
                        info!("holdings: {}'s health shows {} %, the server's is {ours:.0} % ({now:.0}): the server's is sent", name(k, id), st.health);
                        out.push(net::Progress::CharDelta { to: id.slot(), items: Vec::new(), health: Some(now as f32), xp: None });
                    }
                } else {
                    k.health_parted.remove(&id);
                }
            }
        }
        // A row that is no item of this load order is in neither side's sum (§26.232).
        if super::holdings::sum_of(&counts, |f| sim.forms.item(FormId(f)).is_some()) == sum {
            k.parted.remove(&id);
            // Its game had told all it did when it reckoned this sum: a round the server
            // spent ahead of it and still counts will never be told, and would swallow a
            // real one (§26.281).
            k.advanced.retain(|(s, _), _| *s != id);
            continue;
        }
        let parted = k.parted.entry(id).or_default();
        *parted += 1;
        if *parted < 2 {
            continue;
        }
        k.parted.remove(&id);
        // As with one that agrees: what its game never told of is not waited for.
        k.advanced.retain(|(s, _), _| *s != id);
        warn!("holdings: {}'s items part from the server's twice in a row: the server's are sent ({} stacks)", name(k, id), counts.len());
        if let Some(store) = k.store.as_ref() {
            store.audit("sync", &name(k, id), &format!("{} stacks", counts.len()));
        }
        k.serial = k.serial.wrapping_add(1);
        out.extend(sync_parts(id, k.serial, &SyncBody { items: counts, ..Default::default() }));
    }
    out
}

/// The server's copy of player `id`'s whole character: its stand-in's (when it is on it)
/// with the character the server keeps, else its last kept.
pub(crate) fn server_character(k: &Kept, id: SessionId, actor: Option<FormId>, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState) -> Option<fnv_game::online::character::OnlineCharacter> {
    let last = k.last.get(&id)?;
    match actor.filter(|_| !last.to_put).and_then(|a| copy_of_stand_in(rt, sim, a)) {
        Some(c) => Some(fnv_game::online::character::OnlineCharacter { character: last.player.character.clone(), heading_deg: last.player.heading_deg, pitch_deg: last.player.pitch_deg, ..c }),
        None => Some(last.player.clone()),
    }
}

/// The chance (percent) player `id` moves things worth `value` and weighing `weight` in or
/// out of `victim`'s pocket unnoticed, by the game's rules with its character as the player.
#[allow(clippy::too_many_arguments)]
pub(super) fn pocket_chance(k: &Kept, id: SessionId, actor: Option<FormId>, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, victim: FormId, value: f64, weight: f64) -> Result<i32, String> {
    let base = server_character(k, id, actor, rt, sim).ok_or("no character known")?;
    nvf_play::script::with_world(rt, sim, |rt| {
        base.as_player(&mut rt.game, |g| match g.pickpocket_overhaul(victim) {
            Some(o) => o.chance(&g.pickpocket_settings(), value, weight, false),
            None => g.pickpocket_chance(victim, value),
        })
    })
    .map(|r| r.0)
}

/// `f` on player `id`'s character by the game's rules (`OnlineCharacter::as_player`): taken
/// when it is `Ok` (put on the stand-in again), left as it was when not.
fn on_character<R>(k: &mut Kept, id: SessionId, actor: Option<FormId>, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, f: impl FnOnce(&mut fnv_game::Game) -> Result<R, String>) -> Result<R, String> {
    let base = server_character(k, id, actor, rt, sim).ok_or("no character known")?;
    let (r, after) = nvf_play::script::with_world(rt, sim, |rt| base.as_player(&mut rt.game, f))?;
    let r = r?;
    let last = k.last.get_mut(&id).ok_or("no character known")?;
    last.player = after;
    last.to_put = true;
    Ok(r)
}

/// The server (module notes, stage 3): the characters kept before checked by the rules
/// (audited "suspect", never changed); its events' XP and karma; the players' level-ups
/// and attribute points, each taken by the game's rules or answered with the server's
/// character. What to send.
fn server_progress(
    k: &mut Kept,
    actors: &std::collections::BTreeMap<SessionId, (Option<FormId>, Option<net::PlayerState>)>,
    rt: &mut nvf_play::script::Runtime,
    sim: &mut nvf_play::sim::SimState,
    heard: Vec<(SessionId, net::Progress)>,
) -> Vec<net::Progress> {
    let mut out = Vec::new();
    let name = |k: &Kept, id: SessionId| k.last.get(&id).map_or_else(|| format!("player {}", id.slot() + 1), |l| l.name.clone());
    for id in std::mem::take(&mut k.to_check) {
        let Some(last) = k.last.get(&id) else { continue };
        let who = last.name.clone();
        match nvf_play::script::with_world(rt, sim, |rt| last.player.as_player(&mut rt.game, fnv_game::online::rules::suspect)) {
            Ok((lines, _)) if !lines.is_empty() => {
                warn!("characters: {who}'s character, kept before the server checked progressions, does not fit the rules: {}; left as it is", lines.join("; "));
                if let Some(store) = k.store.as_ref() {
                    for l in &lines {
                        store.audit("suspect", &who, l);
                    }
                }
                k.suspects.retain(|(n, _)| *n != who);
                k.suspects.push((who, lines));
            }
            Ok(_) => info!("characters: {who}'s character, kept before, fits the rules"),
            Err(e) => warn!("characters: {who}'s character could not be checked: {e}"),
        }
    }
    for (id, xp, karma) in std::mem::take(&mut k.progress_in) {
        let actor = actors.get(&id).and_then(|a| a.0);
        let got = on_character(k, id, actor, rt, sim, |g| {
            let gained = if xp != 0.0 { fnv_game::experience::award(g, fnv_game::experience::Source::Script, xp) } else { 0.0 };
            if karma != 0.0 {
                g.change_karma(karma, "the server's event");
            }
            Ok((gained, g.player.xp))
        });
        match got {
            Ok((gained, total)) => {
                // Told once the player's game took the event's own message.
                k.xp_due.insert(id, Instant::now());
                k.save_soon(id);
                debug!("characters: {} earned {gained} XP ({xp} before perks, {total} now) and {karma} karma", name(k, id));
            }
            Err(e) => debug!("characters: {}'s XP and karma not kept: {e}", name(k, id)),
        }
    }
    for (id, victim, item, count) in std::mem::take(&mut k.stolen) {
        let actor = actors.get(&id).and_then(|a| a.0);
        let done = on_character(k, id, actor, rt, sim, |g| {
            g.pickpocket_took(victim, item, count);
            Ok(())
        });
        if let Err(e) = done {
            debug!("characters: {}'s theft not judged: {e}", name(k, id));
        }
    }
    for (id, c) in std::mem::take(&mut k.crimes) {
        let actor = actors.get(&id).and_then(|a| a.0);
        // Only what someone owns is judged on the character (its copy put on again after).
        let of = match c {
            Crime::Took { reference, .. } | Crime::Lock(reference) => reference,
            Crime::TookFrom { container, .. } => container,
        };
        if !nvf_play::script::with_world(rt, sim, |rt| rt.game.ownership(of).is_some()) {
            continue;
        }
        let done = on_character(k, id, actor, rt, sim, |g| {
            let owner = match c {
                Crime::Took { reference, item, count } => g.player_stole(Some(reference), None, item, count).then(|| g.ownership(reference).map(|o| o.owner)).flatten(),
                Crime::TookFrom { container, item, count } => g.player_stole(None, Some(container), item, count).then(|| g.ownership(container).map(|o| o.owner)).flatten(),
                Crime::Lock(r) => g.player_opened_lock(r).map(|o| o.owner),
            };
            Ok(owner)
        });
        match done {
            Ok(Some(owner)) => {
                info!("characters: {}: {c:?}, owned by {owner}: a crime by the game's rules", name(k, id));
                if let Some(store) = k.store.as_ref() {
                    store.audit("crime", &name(k, id), &format!("{c:?}, owner {owner}"));
                }
            }
            Ok(None) => {}
            Err(e) => debug!("characters: {}'s {c:?} not judged: {e}", name(k, id)),
        }
    }
    for (id, what) in heard {
        let actor = actors.get(&id).and_then(|a| a.0);
        let (serial, taken) = match what {
            net::Progress::LevelUp { serial, bytes } => {
                let choice = serde_json::from_slice::<fnv_game::online::rules::LevelUpChoice>(&bytes).map_err(|e| e.to_string());
                let taken = choice.and_then(|c| {
                    let level = c.level;
                    on_character(k, id, actor, rt, sim, |g| fnv_game::online::rules::take_level_up(g, &c)).map(|points| (level, points))
                });
                match taken {
                    Ok((level, points)) => {
                        *k.special_points.entry(id).or_default() += points;
                        k.xp_due.insert(id, Instant::now());
                        k.save_soon(id);
                        info!("characters: {} reached level {level} (the server's rules){}", name(k, id), if points > 0 { format!(", {points} attribute point(s) to give") } else { String::new() });
                        if let Some(store) = k.store.as_ref() {
                            store.audit("level", &name(k, id), &format!("level {level}"));
                        }
                        (serial, Ok(()))
                    }
                    Err(e) => (serial, Err(format!("level-up: {e}"))),
                }
            }
            net::Progress::Special { serial, code } => {
                let points = k.special_points.get(&id).copied().unwrap_or(0);
                let taken = if points == 0 {
                    Err(format!("attribute {code} raised with no point to give"))
                } else {
                    on_character(k, id, actor, rt, sim, |g| fnv_game::online::rules::raise_special(g, code)).map(|()| {
                        k.special_points.insert(id, points - 1);
                    })
                };
                (serial, taken)
            }
            _ => continue,
        };
        let seen = k.intents_seen.entry(id).or_default();
        *seen = (*seen).max(serial);
        if let Err(why) = taken {
            warn!("characters: {}'s {why}: refused, the server's character is sent", name(k, id));
            if let Some(store) = k.store.as_ref() {
                store.audit("refused-progress", &name(k, id), &why);
            }
            if let Some(p) = server_character(k, id, actor, rt, sim) {
                k.serial = k.serial.wrapping_add(1);
                out.extend(sync_parts(id, k.serial, &SyncBody::of(&p)));
            }
        }
    }
    // Characters an admin changed (`Kept::grant`): sent whole.
    for id in std::mem::take(&mut k.resync) {
        if let Some(p) = server_character(k, id, actors.get(&id).and_then(|a| a.0), rt, sim) {
            k.serial = k.serial.wrapping_add(1);
            k.xp_due.remove(&id);
            out.extend(sync_parts(id, k.serial, &SyncBody::of(&p)));
        }
    }
    // The XP the server holds, once nothing more came for a while.
    let due: Vec<SessionId> = k.xp_due.iter().filter(|(_, t)| t.elapsed() >= XP_TOLD_AFTER).map(|(id, _)| *id).collect();
    for id in due {
        k.xp_due.remove(&id);
        if let Some(last) = k.last.get(&id) {
            out.push(net::Progress::CharDelta { to: id.slot(), items: Vec::new(), health: None, xp: Some(last.player.character.xp as i32) });
        }
    }
    out
}

/// The client (module notes, `online::holdings`): the server's counts taken as they are, its
/// own uses told, its checksum sent, and a test's forged item added.
#[allow(clippy::too_many_arguments)]
fn client_holdings(k: &mut Kept, me: Option<u8>, drops_on_their_way: bool, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, heard: Vec<(SessionId, net::Progress)>, levelups: Vec<fnv_game::online::rules::LevelUpChoice>, out: &mut Vec<net::Progress>) {
    let p = FormId::PLAYER_REF;
    for (_, what) in heard {
        let (items, whole, units) = match what {
            net::Progress::CharSync { to, serial, index, total, bytes } if Some(to) == me => {
                let Some(whole) = k.parts.take(SessionId::SERVER, serial, index, total, bytes) else { continue };
                match SyncBody::from_bytes(&whole) {
                    Ok(body) => {
                        // The server's progression is the player's (stage 3).
                        if let Some(c) = &body.character {
                            c.put_on(&mut rt.game.player);
                            rt.game.sync_player_level();
                            k.level_known = Some(rt.game.player_level() as i32);
                            info!("holdings: the server's character taken (level {:?}, {} XP)", c.level, c.xp);
                        }
                        if let (Some(sp), Ok(s)) = (body.special, sim.world.get(p)) {
                            s.actor_values = sp;
                            k.special_seen = None;
                        }
                        // The server's needs are the player's (§26.31).
                        if let Some(n) = body.needs {
                            nvf_play::script::with_world(rt, sim, |rt| super::needs::set(&mut rt.game, p, n));
                            debug!("holdings: the server's needs taken: rads {:.0}, water {:.0}, food {:.0}, sleep {:.0}", n[0], n[1], n[2], n[3]);
                        }
                        (body.items, true, body.units)
                    }
                    Err(e) => {
                        warn!("holdings: the server's character does not read: {e}");
                        continue;
                    }
                }
            }
            net::Progress::CharDelta { to, items, health, xp } if Some(to) == me => {
                // The server's XP is the player's (stage 3).
                if let Some(xp) = xp.map(f64::from).filter(|x| *x != rt.game.player.xp) {
                    info!("holdings: the server's XP taken: {xp} (it was {} here)", rt.game.player.xp);
                    rt.game.player.xp = xp;
                }
                // The server's health is the player's (stage 2; a god's test keeps its own).
                if let (Some(h), false) = (health, god()) {
                    nvf_play::script::with_world(rt, sim, |rt| super::holdings::set_health(&mut rt.game, p, f64::from(h)));
                    k.tracker.health_rebase(-health_damage(&rt.game, p));
                    info!("holdings: the server's health taken: {h:.0}");
                }
                if items.is_empty() {
                    continue;
                }
                (items.into_iter().collect(), false, None)
            }
            _ => continue,
        };
        // The player's items moved since the checksum this answers (§26.232): the server's
        // list is from before that and would put back what is on its way there. Not for a
        // character sent whole, which the server changed or refused something of.
        if whole && units.is_none() && k.tracker.outdated(sim.world.peek(p).and_then(|s| s.inventory.as_ref())) {
            info!("holdings: the server's items ({} listed) are older than this player's last move: not taken, the next checksum tells", items.len());
            continue;
        }
        let changed = super::holdings::take_counts(&mut sim.world, p, &items, whole);
        // The units as the server holds them (§26.200): their condition and mods.
        if let (Some(told), Ok(inv)) = (units, sim.world.inventory_mut(p)) {
            *inv = super::stash::with_units(inv, &told);
        }
        let inv = sim.world.peek(p).and_then(|s| s.inventory.as_ref());
        if whole {
            k.tracker.rebase(inv);
        } else {
            k.tracker.rebase_some(inv, items.keys().copied());
        }
        info!("holdings: the server's {} taken ({} items listed): {} changed here {changed:?}", if whole { "items" } else { "counts" }, items.len(), changed.len());
    }
    let now = clock();
    // A test's forged item (`NVF_ONLINE_TEST_FORGE=items:<form>:<count>`), never told: the
    // server's checksum finds it and takes it back.
    if !k.forged && k.ready.is_some_and(|t| t.elapsed() >= Duration::from_secs(10)) {
        k.forged = true;
        let forge = std::env::var("NVF_ONLINE_TEST_FORGE").ok();
        if let Some((form, count)) = forge.as_deref().and_then(forge_of) {
            let n = sim.world.add_item(p, FormId(form), count).map(|_| count).unwrap_or(0);
            warn!("holdings: NVF_ONLINE_TEST_FORGE: {n} of {form:#010X} added here alone; the server should take them back");
        }
        // A forged level and attributes (`level:<n>`), never told: the next character sent
        // parts from the server's, which sends its own (stage 3).
        if let Some(level) = forge.as_deref().and_then(|v| v.trim().strip_prefix("level:")).and_then(|n| n.parse::<i32>().ok()) {
            rt.game.player.level = Some(level);
            rt.game.sync_player_level();
            nvf_play::script::with_world(rt, sim, |rt| fnv_game::chargen::SpecialSheet::new([10; 7]).apply(&mut rt.game));
            warn!("holdings: NVF_ONLINE_TEST_FORGE: level {level} and every attribute 10 here alone; the server should take them back");
        }
    }
    // The level-ups this player took, asked of the server (stage 3).
    for c in levelups {
        k.tracker.serial += 1;
        info!("holdings: level {} taken here: asked of the server", c.level);
        k.level_known = Some(c.level);
        k.level_asked = Some(Instant::now());
        out.push(net::Progress::LevelUp { serial: k.tracker.serial, bytes: serde_json::to_vec(&c).unwrap_or_default() });
    }
    if !k.tracker.due(now) {
        return;
    }
    // An attribute raised by one (a perk's point, Intense Training): asked of the server.
    let special = nvf_play::script::with_world(rt, sim, |rt| fnv_game::chargen::SpecialSheet::of_player(&mut rt.game).values);
    if let Some(seen) = k.special_seen {
        for (i, (has, was)) in special.iter().zip(seen).enumerate() {
            if *has == was + 1 {
                k.tracker.serial += 1;
                let code = fnv_game::chargen::special_code(i);
                info!("holdings: attribute {code} raised here: asked of the server");
                out.push(net::Progress::Special { serial: k.tracker.serial, code });
            }
        }
    }
    k.special_seen = Some(special);
    // The activators the player used lately, with their scripts: a rise one of them gives
    // is a harvest asked of the server (`online::holdings`).
    let mut sources: Vec<(u32, FormId)> = Vec::new();
    for &(r, _) in &k.activated {
        let base = sim.world.peek(FormId(r)).map(|s| s.base).or_else(|| sim.world.placed.get(FormId(r)).map(|p| p.base));
        if base.and_then(|b| sim.forms.sig(b)) != Some(*b"ACTI") {
            continue;
        }
        if let Some(script) = nvf_play::script::with_world(rt, sim, |rt| rt.game.ref_script(FormId(r))) {
            sources.push((r, script));
        }
    }
    // Health (stage 2): a god's test keeps it whole here (the server still counts it and
    // says when the player dies); else damage the server's hits do not explain is told.
    // The damage, not the health: a fall of the most health (a sync's attributes, an
    // effect ending) is no hurt [observed: the live check of 2026-12-01, a synced
    // Endurance took a player's health down and the server's stand-in died of it].
    if god() {
        if let Some(x) = rt.game.extra.get_mut(&p) {
            x.av_damage.remove(&fnv_game::actor_values::HEALTH);
        }
        k.tracker.health_rebase(0.0);
    } else if !rt.game.is_dead(p) {
        k.death_hurt_told = false;
        k.tracker.observe_health(-health_damage(&rt.game, p));
        out.extend(k.tracker.take_hurts());
    } else if !k.death_hurt_told {
        // The hurt that killed this player is told too (§26.143). Its own blast, a fire or
        // a fall the server did not count are its game's alone: the server learns a death
        // only from its stand-in's health, and a player that died of such a hurt and told
        // none stayed dead here and alive there, never respawned (owner, 2026-12-14). Every
        // death tells all that may be left on the stand-in, [`HURT_MAX`], even one the
        // server's hit explains: the two healths may part (batch 14's live check: a
        // stand-in at 260 for a game's 200, so an NPC's last shot left it standing, and
        // that player was stuck on "Respawning" too). A death the server took already
        // finds its stand-in dead and the hurt dropped there (`server_holdings`). No more
        // than any hurt may claim, so no new power: nothing more while dead.
        k.death_hurt_told = true;
        k.tracker.observe_health(-health_damage(&rt.game, p));
        let own = !k.tracker.take_hurts().is_empty();
        info!("holdings: this player died ({}): the server is told", if own { "a hurt of its own world" } else { "a hit the server sent" });
        out.push(net::Progress::Hurt { cause: net::hurt::WORLD, amount: super::holdings::HURT_MAX });
    }
    // The cares doctors gave it (§26.246); one from before this server is dropped.
    for c in rt.game.take_cares() {
        if k.tracker.watching() {
            info!("holdings: a doctor's care here ({c:?}): the server is told");
            k.tracker.care(c, now);
        }
    }
    // Its boxes that opened (§26.261); those from before this server are dropped.
    for f in rt.game.take_unpacked() {
        if k.tracker.watching() {
            info!("holdings: a {} opened here: the server is told", rt.game.data.name(f));
            k.tracker.unpacked(f.0, now);
        }
    }
    let data = rt.game.data;
    let inv = sim.world.peek(p).and_then(|s| s.inventory.as_ref());
    let forms = sim.forms;
    // The cases its shots left (§26.232); those from before this server are dropped.
    let mut cases = nvf_play::online::casings::take();
    if !k.tracker.watching() {
        cases.clear();
    }
    k.tracker.observe(inv, now, |f, falls| {
        sources.iter().find(|(_, s)| fnv_game::online::character::script_adds_item(data, *s, FormId(f))).map(|(r, _)| *r).or_else(|| {
            // A use's gain: an ingestible used lately whose effects give it (an empty bottle).
            falls.iter().map(|(g, _)| *g).find(|&g| forms.sig(FormId(g)) == Some(*b"ALCH") && fnv_game::online::character::use_gives_item(data, FormId(g), FormId(f)))
        })
    });
    // Aid items used from a quick slot (§26.141): told ahead of their uses.
    for f in nvf_play::online::quick_use::take_quick() {
        k.tracker.quick(f);
    }
    // Repairs the game made (§26.199): the server makes them on its own copy.
    for t in nvf_play::online::repairs::take() {
        k.tracker.repair(t, now);
    }
    k.tracker.cases(cases, now);
    out.extend(k.tracker.take(now, |f| matches!(forms.sig(FormId(f)).as_ref(), Some(b"ALCH" | b"BOOK" | b"INGR"))));
    if drops_on_their_way {
        k.tracker.moving(now);
    }
    out.extend(k.tracker.check(inv, now, |f| forms.item(FormId(f)).is_some()));
}

/// The health damage `r` has taken (its Health actor value's damage).
fn health_damage(g: &fnv_game::Game, r: FormId) -> f64 {
    g.extra.get(&r).and_then(|x| x.av_damage.get(&fnv_game::actor_values::HEALTH)).copied().unwrap_or(0.0)
}

/// `NVF_ONLINE_TEST_FORGE=god` (a test aid, stage 2): this client keeps its player's health
/// whole, as a cheat would; the server still counts the damage and says when it dies.
fn god() -> bool {
    static GOD: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *GOD.get_or_init(|| {
        let on = std::env::var("NVF_ONLINE_TEST_FORGE").is_ok_and(|v| v.trim() == "god");
        if on {
            warn!("holdings: NVF_ONLINE_TEST_FORGE=god: this player's health is kept whole here; the server decides");
        }
        on
    })
}

/// `NVF_ONLINE_TEST_FORGE`'s `items:<form>:<count>` (the form in hex).
pub(crate) fn forge_of(v: &str) -> Option<(u32, i32)> {
    let mut it = v.trim().split(':');
    if it.next()? != "items" {
        return None;
    }
    let form = u32::from_str_radix(it.next()?.trim_start_matches("0x").trim_start_matches("0X"), 16).ok()?;
    let count = it.next()?.parse::<i32>().ok().filter(|n| *n > 0)?;
    Some((form, count))
}

/// Each frame (module notes).
#[allow(clippy::too_many_arguments)]
pub fn keep_characters(
    mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut persist: ResMut<crate::online::PersistenceQueue>, mut sessions: ResMut<crate::online::Sessions>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut activated: MessageReader<nvf_play::world_sounds::Activated>,
    levelup_menu: Option<ResMut<nvf_play::levelup::LevelUpMenu>>,
) {
    let chars = &mut *chars;
    let mut levelups = levelup_menu.map(|mut m| std::mem::take(&mut m.taken)).unwrap_or_default();
    let online_state = &mut *online_state;
    let now = clock();
    chars.characters.activated.extend(activated.read().map(|a| (a.reference, now)));
    chars.characters.activated.retain(|(_, t)| now - t <= GAIN_WINDOW);
    let Some(link) = online_state.link.as_ref() else {
        chars.characters = Kept::default();
        return;
    };
    let server = super::server();
    let host = link.is_host();
    let heard = std::mem::take(&mut chars.characters.heard);
    let mut out: Vec<net::Progress> = Vec::new();
    if server && host {
        let k = &mut chars.characters;
        open_store(k);
        let Some(store) = k.store.as_ref() else { return };
        for e in store.errors() {
            error!("characters: the database: {e}");
        }
        // A player that left asks again when it comes back; its parts and reads were
        // dropped as its session closed (`forget`).
        // Characters players sent, and their requests. A character is its account's and goes
        // by its name (`online::accounts`, one session an account): a player logged in to
        // none keeps nothing.
        let (heard, intents): (Vec<_>, Vec<_>) = heard.into_iter().partition(|(_, w)| matches!(w, net::Progress::CharacterPart { .. }));
        for (id, what) in heard {
            let net::Progress::CharacterPart { serial, index, total, bytes, .. } = what else { continue };
            // Heard from its session (`take_events`), which is still open: what each session
            // sent goes as it closes (`Kept::forget`).
            let session = id;
            let Some(name) = sessions.name(session).map(str::to_string) else {
                if sessions.accounts.tell_needs_account(session) {
                    info!("characters: player {} is logged in to no account: nothing is kept for it until it is", id.slot());
                }
                continue;
            };
            // A player asks for its kept character.
            if total == 0 {
                match k.asked(id) {
                    Asked::Reading => continue,
                    // Asked again by a session whose character the server holds (an answer
                    // late or lost, or a game that asks on purpose): answered with the
                    // server's own copy as it is now. Never read from the database again:
                    // that put the last save back on the stand-in, undoing what the player
                    // lost, spent or gave away since (§26.189).
                    Asked::Held => {
                        let current = match (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
                            (Some(rt), Some(sim)) => server_character(k, id, online_state.peers.stand_in(id), rt, sim),
                            _ => k.last.get(&id).map(|l| l.player.clone()),
                        };
                        if let Some(bytes) = current.and_then(|p| serde_json::to_vec(&p).ok()) {
                            info!("characters: {name} (player {}) asks again: the server's own copy is sent ({} bytes), nothing is read", id.slot(), bytes.len());
                            k.serial = k.serial.wrapping_add(1);
                            out.extend(parts(id, k.serial, &bytes));
                            continue;
                        }
                        if k.last.contains_key(&id) {
                            continue;
                        }
                        // Held by its sheet alone (§26.196): its game's first copy never came
                        // (the game ended and another took its session, §26.201). The server
                        // has no copy to undo, so the row made with the sheet is read.
                        info!("characters: {name} (player {}) asks again before its game's first copy came: the character made here is read", id.slot());
                    }
                    // Still making its character: told again that none is kept.
                    Asked::Making => {
                        out.push(net::Progress::CharacterPart { to: id.slot(), serial: 0, index: 0, total: 0, bytes: Vec::new() });
                        continue;
                    }
                    Asked::Unknown => {}
                }
                let first = k.answered.insert(id);
                let answer = Mutex::new(store.load_character(&name));
                k.lookups.push(Lookup { session, name, first, answer });
                continue;
            }
            let Some(whole) = k.parts.take(id, serial, index, total, bytes) else { continue };
            // Only a character that came back, or whose sheet the server took.
            if !k.keeps.contains(&id) {
                continue;
            }
            // Kept only when it reads back as a character.
            match serde_json::from_slice::<fnv_game::online::character::OnlineCharacter>(&whole) {
                Ok(mut player) => {
                    // Each part from its owner (`online::ownership`): the server's from its
                    // copy on the player's stand-in (where it is, as the server holds its
                    // actor, `online::authority`, not as its game says: where it comes back;
                    // its items, stage 1), else from its last kept character.
                    let on_stand_in = k.last.get(&id).is_some_and(|l| !l.to_put);
                    let stand_in = online_state.peers.stand_in(id).filter(|_| on_stand_in);
                    let server_copy = match (stand_in, script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
                        (Some(a), Some(rt), Some(sim)) => copy_of_stand_in(rt, sim, a).map(|c| fnv_game::online::character::OnlineCharacter { character: k.last.get(&id).map(|l| l.player.character.clone()).unwrap_or_default(), ..c }),
                        _ => None,
                    };
                    // Its account's name, whatever its game says (§26.10).
                    player.character.name = Some(name.clone());
                    let sent = player.clone();
                    // The server's moves not yet on the stand-in go on after it is put on again.
                    let server_copy = server_copy.or_else(|| k.last.get(&id).map(|l| l.player.clone()));
                    match server_copy {
                        Some(server) => {
                            player = super::ownership::compose(&server, &player);
                            // The needs (§26.31): the server's, and the player's word on them
                            // only as the world allows (`needs`).
                            let (ours, theirs) = (super::needs::of_extra(&server.extra), super::needs::of_extra(&sent.extra));
                            let (kept, not) = super::needs::merge(ours, theirs, chars.needs.allow(session, now));
                            super::needs::set_extra(&mut player.extra, kept);
                            for (code, why) in not {
                                let i = super::needs::ORDER.iter().position(|c| *c == code).unwrap_or(0);
                                chars.needs.refuse(Some(store), session, &name, code, theirs[i], kept[i], why, now);
                            }
                            let parted = kept.iter().zip(theirs).any(|(a, b)| (a - b).abs() > super::needs::PARTED);
                            if chars.needs.tell(session, parted, super::server_hardcore(), now) {
                                k.serial = k.serial.wrapping_add(1);
                                let body = SyncBody { items: super::holdings::counts(player.actor.inventory.as_ref()), needs: Some(kept), ..SyncBody::default() };
                                out.extend(sync_parts(id, k.serial, &body));
                            }
                            // A progression that parts from the server's (stage 3): the
                            // client is sent the server's.
                            // The server's parts are never taken from a client (stage 4): more of an
                            // item than the server holds is logged as a try (an item on its way
                            // between them can show here once).
                            let (theirs, ours) = (super::holdings::counts(sent.actor.inventory.as_ref()), super::holdings::counts(player.actor.inventory.as_ref()));
                            let more: Vec<String> = theirs.iter().filter(|(f, n)| **n > ours.get(f).copied().unwrap_or(0)).map(|(f, n)| format!("{f:#010X} {n} against {}", ours.get(f).copied().unwrap_or(0))).collect();
                            if !more.is_empty() {
                                info!("characters: {name}'s character sent says it holds more than the server: {} (not taken)", more.join(", "));
                                store.audit("items-parted", &name, &more.join(", "));
                            }
                            let (a, b) = (&sent.character, &player.character);
                            if a.xp != b.xp {
                                k.xp_due.entry(id).or_insert_with(Instant::now);
                            }
                            if a.level != b.level || a.perks != b.perks || a.skill_points != b.skill_points || sent.actor.actor_values != player.actor.actor_values {
                                warn!("characters: {name}'s character parts from the server's (level {:?} against {:?}): the server's is sent", a.level, b.level);
                                store.audit("parted", &name, &format!("level {:?} against {:?}", a.level, b.level));
                                k.serial = k.serial.wrapping_add(1);
                                out.extend(sync_parts(id, k.serial, &SyncBody::of(&player)));
                            }
                        }
                        // A new character's first copy is its game's (its sheet was checked,
                        // `online::creation`) [design].
                        None => info!("characters: {name}'s first character here is as its game made it"),
                    }
                    let place = online_state.peers.stand_in(id).and_then(|a| sim.as_deref().and_then(|s| s.world.peek(a)).and_then(|s| Some((s.cell?, s.pos, s.rot))));
                    if let (None, Some((cell, pos, rot))) = (stand_in, place) {
                        (player.actor.cell, player.actor.pos, player.actor.rot) = (Some(cell), pos, rot);
                    }
                    // The stand-in takes the client's parts (it is always current).
                    let public = sessions.public(id).unwrap_or(0);
                    k.banks.named(public, &name);
                    k.last.insert(id, Last { name: name.clone(), player: player.clone(), to_put: true, public });
                    let row = nvf_store::CharacterRow { account: Some(name.clone()), id: public, ..split_items(player) };
                    info!("characters: {name}'s character kept ({} bytes, {} item rows, level {}, {} XP)", row.state.len(), row.items.len(), row.level, row.xp);
                    store.audit("save", &name, &format!("{} bytes, {} item rows", row.state.len(), row.items.len()));
                    store.save_character(&name, row);
                }
                Err(_) => warn!("characters: player {} sent a character that does not read back: not kept", id.slot()),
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
            // The read was for that session only: one closed meanwhile (a new player in its
            // slot is another) is sent nothing (`nvf_net::sessions`).
            if !sessions.live(l.session) {
                info!("characters: {}'s character was read after {} ended: not sent", l.name, l.session);
                continue;
            }
            let id = l.session;
            let public = row.id;
            match row.row.map(|r| join_items(&r).map(|p| (p, r.items.len(), r.rev))) {
                Some(Ok((mut player, rows, rev))) => {
                    k.keeps.insert(id);
                    sessions.character_loaded(l.session, nvf_net::sessions::CharacterId::new(&l.name, public));
                    // One made when a name was asked for goes by its account's now (§26.10).
                    player.character.name = Some(l.name.clone());
                    // Kept before the server checked progressions: checked now (stage 3).
                    if rev < nvf_store::CHARACTER_REV && l.first {
                        k.to_check.push(id);
                    }
                    // On the player's stand-in, once it is there (module notes).
                    k.banks.named(public, &l.name);
                    k.last.insert(id, Last { name: l.name.clone(), player: player.clone(), to_put: true, public });
                    // Back where it was when it was last kept (its first answer this visit).
                    if let (true, Some(cell)) = (l.first, player.actor.cell) {
                        k.returning.push((id, cell, player.actor.pos, player.actor.rot[2]));
                    } else if l.first && never_entered(player.actor.cell, rows, player.character.xp) {
                        // Made and kept, and its link went before it entered the world
                        // (§26.196): it starts as a new one does, with the kit it never got.
                        info!("characters: {} was made and never entered the world: it starts at the first-join point", l.name);
                        k.new_here.push(id);
                    }
                    let bytes = serde_json::to_vec(&player).unwrap_or_default();
                    info!("characters: {} (player {}) comes back: {} bytes, {rows} item rows", l.name, id.slot(), bytes.len());
                    if l.first {
                        store.audit("join", &l.name, "kept character sent");
                    }
                    k.serial = k.serial.wrapping_add(1);
                    out.extend(parts(id, k.serial, &bytes));
                }
                Some(Err(e)) => error!("characters: {}'s kept character does not read: {e}; none sent", l.name),
                None => {
                    info!("characters: {} (player {}) is new here: no character kept; it makes one", l.name, id.slot());
                    k.making.insert(id, public);
                    if l.first {
                        store.audit("join", &l.name, "new character");
                    }
                    out.push(net::Progress::CharacterPart { to: id.slot(), serial: 0, index: 0, total: 0, bytes: Vec::new() });
                }
            }
        }
        for i in done.into_iter().rev() {
            k.lookups.remove(i);
        }
        // Players who left: saved as their stand-ins had them (module notes).
        for (mut last, copy) in std::mem::take(&mut k.leaving) {
            let server = copy.as_ref().filter(|_| !last.to_put);
            save_by_server(store, &mut last, server, "left");
        }
        // What each player's session kept went as it closed (`forget`).
        k.used.retain(|_, t| t.elapsed() < USE_GAIN_WINDOW);
        // Characters to put on their players' stand-ins, once those exist.
        if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
            for (id, last) in k.last.iter_mut().filter(|(_, l)| l.to_put) {
                let Some(r) = online_state.peers.stand_in(*id).filter(|r| sim.world.peek(*r).is_some()) else { continue };
                match nvf_play::script::with_world(rt, sim, |rt| put_on_stand_in(&mut rt.game, r, &last.player)) {
                    Ok(()) => debug!("characters: {}'s character is on its stand-in {r}", last.name),
                    Err(e) => warn!("characters: {}'s character could not be put on its stand-in {r}: {e}", last.name),
                }
                last.to_put = false;
            }
        }
        // The server's own moves, then the players' intents and checksums (module notes,
        // `online::holdings`).
        if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
            let actors = online_state.peers.stand_ins(&sessions);
            let (progress, intents): (Vec<_>, Vec<_>) = intents.into_iter().partition(|(_, w)| matches!(w, net::Progress::LevelUp { .. } | net::Progress::Special { .. }));
            out.extend(server_holdings(k, &mut persist.ops, &actors, rt, sim, intents));
            out.extend(server_progress(k, &actors, rt, sim, progress));
            // Each stand-in holds its character's perks and traits, for the perk entries of
            // the hits it takes (Toughness, Dream Crusher; §26.74).
            let perks: std::collections::BTreeMap<FormId, std::collections::BTreeMap<FormId, u8>> = actors.iter().filter_map(|(id, (a, _))| Some(((*a)?, k.last.get(id)?.player.character.perks.clone()))).collect();
            if perks != rt.game.stand_in_perks {
                debug!("characters: the stand-ins' perks now: {}", perks.iter().map(|(a, p)| format!("{a} {}", p.len())).collect::<Vec<_>>().join(", "));
                rt.game.stand_in_perks = perks;
            }
            // The needs (§26.31): the Hardcore needs rise on the stand-ins, and each player is
            // told the server's now and then.
            let placed: Vec<(nvf_net::sessions::SessionId, FormId)> = actors.iter().filter(|(id, _)| k.last.get(id).is_some_and(|l| !l.to_put)).filter_map(|(id, (a, _))| Some((*id, (*a)?))).collect();
            let hardcore = super::server_hardcore();
            super::needs::tick(&mut chars.needs, &placed, &|id| k.last.get(&id).map_or_else(|| format!("player {}", id.slot() + 1), |l| l.name.clone()), hardcore, rt, sim, now);
            for &(session, a) in &placed {
                let id = session;
                if !chars.needs.tell(session, false, hardcore, now) {
                    continue;
                }
                let needs = nvf_play::script::with_world(rt, sim, |rt| super::needs::of(&mut rt.game, a));
                let items = truth(&mut k.last, &mut sim.world, id, Some(a)).map(|i| super::holdings::counts(Some(i))).unwrap_or_default();
                k.serial = k.serial.wrapping_add(1);
                out.extend(sync_parts(id, k.serial, &SyncBody { items, needs: Some(needs), ..SyncBody::default() }));
            }
        }
        // Characters whose XP, level or life changed, a little after (§26.54).
        let soon: Vec<SessionId> = k.save_due.iter().filter(|(_, t)| t.elapsed() >= super::server::revisions::SAVE_SOON).map(|(id, _)| *id).collect();
        if !soon.is_empty() {
            for id in &soon {
                k.save_due.remove(id);
            }
            if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
                let actors: Vec<(SessionId, Option<FormId>)> = soon.iter().map(|id| (*id, online_state.peers.stand_in(*id))).collect();
                save_these_by_server(k, &actors, rt, sim, "its progress changed");
            }
        }
        // The server's own save, every SAVE_EVERY.
        if k.saved_at.get_or_insert_with(Instant::now).elapsed() >= SAVE_EVERY {
            k.saved_at = Some(Instant::now());
            if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
                let actors: Vec<(SessionId, Option<FormId>)> = k.last.keys().map(|id| (*id, online_state.peers.stand_in(*id))).collect();
                save_these_by_server(k, &actors, rt, sim, "every minute");
            }
        }
    } else if online_state.server_heard() {
        let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
        let me = link.id();
        let k = &mut chars.characters;
        let (heard, syncs): (Vec<_>, Vec<_>) = heard.into_iter().partition(|(_, w)| matches!(w, net::Progress::CharacterPart { .. }));
        if let (true, Some(sim)) = (k.ready.is_some(), sim.as_deref_mut()) {
            client_holdings(k, me, online_state.repl.drops_on_their_way(), rt, sim, syncs, std::mem::take(&mut levelups), &mut out);
        }
        for (_, what) in heard {
            let net::Progress::CharacterPart { to, serial, index, total, bytes } = what else { continue };
            if Some(to) != me || k.ready.is_some() || k.broken || k.to_make {
                continue;
            }
            if total == 0 {
                // A character is made first, and the server checks it (`online::creation`).
                info!("characters: the server keeps no character for this account: one is made first");
                k.to_make = true;
                continue;
            }
            let Some(whole) = k.parts.take(SessionId::SERVER, serial, index, total, bytes) else { continue };
            let player = serde_json::from_slice::<fnv_game::online::character::OnlineCharacter>(&whole).ok();
            let put = match (player, sim.as_deref_mut()) {
                (Some(p), Some(sim)) => nvf_play::script::with_world(rt, sim, |rt| p.put_on_game(&mut rt.game)),
                (None, _) => Err("the kept character does not read".into()),
                (_, None) => Err("no simulation world".into()),
            };
            match put {
                Ok(()) => {
                    info!("characters: the server's kept character is this player's now (level {:?}, {} XP)", rt.game.player.level, rt.game.player.xp);
                    k.level_known = Some(rt.game.player_level() as i32);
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
            // Not while the level-up menu is open: the level is raised here and not yet asked
            // of the server, which would answer with the one before, and the menu's answer
            // would then be a level this game no longer has (§26.3).
            use fnv_game::game::menus::LEVEL_UP;
            let leveling = [rt.game.menu, rt.game.menu_under].contains(&Some(LEVEL_UP));
            // Nor while this game's level is above the one the server knows (a level-up
            // taken, its menu not yet done), nor just after one was asked: the server would
            // answer with its level before, and the game would level up again (§26.13).
            let ahead = k.level_known.is_some_and(|l| rt.game.player_level() as i32 > l);
            k.level_ahead = if ahead { k.level_ahead.or(Some(Instant::now())) } else { None };
            let held = k.level_ahead.is_some_and(|t| t.elapsed() < LEVEL_AHEAD_HOLD) || k.level_asked.is_some_and(|t| t.elapsed() < LEVEL_ASK_HOLD);
            if due && !k.sent_leaving && !leveling && !held {
                out.extend(own_parts(k, rt, sim.as_deref_mut()));
                k.sent = Some(Instant::now());
            }
        }
    }
    for what in out {
        link.send_progress(what);
    }
    // Quick slots and healing items refused by the server (§26.141): a line each, in the
    // player's language.
    for (s, refusal) in std::mem::take(&mut chars.characters.quick.told) {
        use super::server::lang;
        use super::server::quick_use::Refusal;
        let l = online_state.langs.get(&s).map_or(lang::ENGLISH, String::as_str);
        let text = match refusal {
            Refusal::NoAp { cost, had } => lang::text(l, "quick.no-ap", &[("cost", &format!("{cost:.0}")), ("had", &format!("{:.0}", had.max(0.0).floor()))]),
            Refusal::Cooldown { left } => lang::text(l, "quick.cooldown", &[("seconds", &format!("{:.0}", left.ceil()))]),
        };
        link.send_to(s, nvf_net::repl::pack_notice(&text));
    }
}

/// A client leaving its server (the game quits, or goes to the main menu) sends its
/// character at once, before the link is gone; the server commits what it queued (module
/// notes).
pub fn send_on_leaving(
    mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>,
    (mut to_menu, mut exit): (MessageReader<nvf_play::pause::MainMenuRequest>, MessageReader<AppExit>),
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
) {
    let chars = &mut *chars;
    let why = match (to_menu.read().last(), exit.read().last()) {
        (Some(_), _) => "to the main menu",
        (_, Some(_)) => "the game quits",
        _ => return,
    };
    let online_state = &mut *online_state;
    if super::server() && chars.characters.store.is_some() {
        // Every player saved from its stand-in first (module notes).
        if let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) {
            save_all_by_server(online_state, chars, rt, sim, "the server stops");
        }
        // Said only once the database answered: a write that failed is named, not passed
        // over as committed (§26.188).
        if let Some(store) = chars.characters.store.as_ref() {
            match store.flush() {
                Ok(()) => info!("characters: the server stops ({why}): what was queued is committed"),
                Err(e) => error!("characters: the server stops ({why}): NOT everything queued was kept: {e}"),
            }
            for e in store.errors() {
                error!("characters: {e}");
            }
        }
        return;
    }
    if !online_state.server_heard() {
        return;
    }
    let k = &mut chars.characters;
    if k.ready.is_none() || k.broken || k.sent_leaving {
        return;
    }
    let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) else { return };
    info!("characters: leaving the server ({why}): this player's character goes now");
    let out = own_parts(k, rt, sim.as_deref_mut());
    k.sent_leaving = true;
    if let Some(link) = online_state.link.as_ref() {
        for what in out {
            link.send_progress(what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player's death drops what its things still owed, another's stays; godmode is kept
    /// a moment by session and goes with it (§26.281).
    #[test]
    fn a_death_ends_what_its_things_owed() {
        let (a, b) = (SessionId::new(1, 1), SessionId::new(2, 1));
        let mut k = Kept::default();
        for id in [a, b] {
            k.advanced.insert((id, 0xA0), 3);
            k.mod_credit.insert((id, 0xB0), 1);
            k.cases_owed.insert((id, 0xA0), 2);
            k.parted.insert(id, 1);
        }
        k.died(a);
        assert_eq!(k.advanced.keys().chain(k.mod_credit.keys()).chain(k.cases_owed.keys()).map(|(id, _)| *id).collect::<Vec<_>>(), vec![b, b, b]);
        assert_eq!(k.parted.keys().copied().collect::<Vec<_>>(), vec![b]);
        assert!(!k.god_lately(a));
        k.god_seen(a);
        assert!(k.god_lately(a) && !k.god_lately(b));
        k.forget(a);
        assert!(!k.god_lately(a));
    }

    #[test]
    fn only_a_character_never_in_the_world_starts_as_new() {
        assert!(never_entered(None, 0, 0.0));
        assert!(!never_entered(Some(FormId(0x10)), 0, 0.0) && !never_entered(None, 3, 0.0) && !never_entered(None, 0, 50.0));
    }

    /// A request is read from the database once a session: one that comes again while
    /// the read is on its way waits, one after the server holds the character (or took
    /// its sheet) is never a read, and a session's end forgets all of it.
    #[test]
    fn a_character_is_read_from_the_database_once_a_session() {
        let id = SessionId::new(2, 1);
        let mut k = Kept::default();
        assert_eq!(k.asked(id), Asked::Unknown);
        let (_tx, rx) = std::sync::mpsc::channel();
        k.lookups.push(Lookup { session: id, name: "Benny".into(), first: true, answer: Mutex::new(rx) });
        assert_eq!(k.asked(id), Asked::Reading);
        assert_eq!(k.asked(SessionId::new(3, 1)), Asked::Unknown, "another player's is its own");
        k.lookups.clear();
        // None kept: it makes one, and is told so again; its sheet taken, it is held.
        k.making.insert(id, 7);
        assert_eq!(k.asked(id), Asked::Making);
        assert_eq!(k.made_here(id), 7);
        assert_eq!(k.asked(id), Asked::Held);
        k.forget(id);
        assert_eq!(k.asked(id), Asked::Unknown, "a new session in the slot is read");
    }
}
