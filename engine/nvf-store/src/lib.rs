//! An online server's database (private fork, docs/design/online-server.md §16, phase
//! P7): one SQLite file in the server's home, reached only through [`Store`] and its
//! thread, [`StoreThread`].
//!
//! - **Opened** with write-ahead logging and `synchronous = NORMAL` (a commit survives the
//!   process being killed; a power cut may lose the last commits, never corrupt the file)
//!   [documented: sqlite.org "Write-Ahead Logging", "PRAGMA synchronous"].
//! - **Schema** by version (`PRAGMA user_version`), each step applied once in a
//!   transaction ([`MIGRATIONS`]); a file of a newer version than this build knows is
//!   refused rather than changed.
//! - **Characters** ([`Store::save_character`], [`Store::load_character`]): one row per
//!   character, by name (case-insensitive): its level and XP as columns, the rest of its
//!   state as the engine's own bytes (the online player record without its inventory), and
//!   its items as rows of `items` (§16.2), one per stack, owner the character. Saving
//!   replaces the row and its items in one transaction.
//! - **Moves** ([`Store::move_items`]): items a player took from, or put in, a container,
//!   kept with the container's rows in one transaction, so a crash keeps both sides as
//!   they were or both as they are (§16.3: "an item that changes owner: at once, in one
//!   transaction with both sides").
//! - **Operations** ([`Store::commit`], schema 6, online-server.md §26.44): a server's
//!   operation on items (a move between a container and a player, a barter, a stake, a
//!   reward) kept as one: the rows of every container and character it changed, as they are
//!   after it, and its line in `operations` (its key unique: one heard again is kept once),
//!   in one transaction of its own (a savepoint in the thread's batch), so a failure keeps
//!   none of it and leaves the rest of the batch as it is. Its answer comes once the batch
//!   is committed: only then is the operation *saved*.
//! - **Loose items and stakes** (schema 7, §26.45): an item a player dropped (its reference,
//!   [`LooseRow`]) and one taken off the world, and a stake put up ([`StakeRow`]), kept in
//!   the operation that made them, with the character's side; stakes up when a server
//!   starts are given back once ([`Store::return_stakes`]).
//! - **Placed containers** (schema 8, §26.46): a container the server made at run time (a
//!   body, one an admin placed), kept from its making to its going with its contents
//!   ([`PlacedRow`], [`Store::set_placed`]), and the run-time numbers reserved so none is
//!   given twice across a restart ([`Store::reserve_refs`], [`Store::refs_from`]).
//! - **The bank** (schema 12, §26.59): a character's caps in the bank are rows of `items`
//!   of owner kind [`OWNER_BANK`], owner the character's public id; each operation that
//!   changes an account writes its lines in `bank_ledger` ([`LedgerRow`]) in the same
//!   transaction as the rows (`Operation::banks`, `Operation::ledger`), so the sum of an
//!   account's lines is its balance ([`Store::bank_check`]). A frozen account is a row of
//!   `bank_frozen`.
//! - **Script stores** (schema 13, §26.63): each Lua package's `nvf.store` values, as JSON
//!   by package and key ([`Store::script_rows`], [`Store::set_script`]).
//! - **Properties** (schema 14, §26.104): the players' houses, a row each while it has an
//!   owner (`property`), its guests (`property_access`), what happened to it
//!   (`property_log`) and until when a character's lost and found is kept
//!   (`property_lost`); written by [`Op::Property`], read once at the server's start.
//! - **Factions** (schema 15, §26.123): the players' own factions, a row each (`faction`),
//!   their members (`faction_member`, a character in one faction at most) and what
//!   happened to them (`faction_log`); written by [`Op::Faction`], read once at the
//!   server's start.
//! - **The capture points** (schema 17, §26.293): what each faction did against other
//!   players (`faction_score`) and the points a faction holds (`capture_point`).
//! - **A faction's treasury** (schema 16, §26.129): the caps it holds (`faction_treasury`),
//!   who put them in and took them out in `faction_log`.
//! - **Audit** ([`Store::audit`]): an append-only log of what happened, for support.
//! - **Accounts** ([`Store::register`], [`Store::log_in`]): a name (the rules of
//!   [`valid_name`], unique ignoring case) and its password as an Argon2id hash with its
//!   own salt, never the password (§17.2); hashing runs on threads of its own
//!   ([`AUTH_THREADS`], §26.54), off the frame and off the store's thread, so log-ins and
//!   writes never wait for each other; the account is made, and a log-in's time noted, on
//!   the store's thread. A character belongs to the account it was made by.
//! - **The world** ([`Store::save_world`], [`Store::newest_world`]): snapshots of the
//!   server's world in the engine's save format (§16.2), the newest [`WORLD_KEPT`] kept,
//!   each with the revision it holds; what the world did after it that no row keeps is a
//!   fact of a later revision ([`FactRow`], schema 9, §26.54), gone with the snapshot that
//!   holds it.
//! - **Off the frame** ([`StoreThread`], §16.1, FOnline's lesson §21.3): the server hands
//!   its writes and reads to a thread of their own, which takes what is queued and runs it
//!   as one transaction, in the order queued, so a read sees every write queued before it.
//!
//! No game data is kept: FormIDs and what players did (§16.4).

use rusqlite::{params, OptionalExtension};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

pub use rusqlite::Error;
/// A connection of its own to a database file, beside its [`Store`]: for the tests of the
/// store's users, which make the file refuse writes as a full disk would.
pub use rusqlite::Connection;

/// The schema, one step per version: step `i` takes the file from version `i` to `i + 1`.
pub const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE characters (
        name     TEXT PRIMARY KEY COLLATE NOCASE,
        state    BLOB NOT NULL,
        created  INTEGER NOT NULL,
        updated  INTEGER NOT NULL
    );
    CREATE TABLE audit (
        id      INTEGER PRIMARY KEY,
        at      INTEGER NOT NULL,
        kind    TEXT NOT NULL,
        who     TEXT NOT NULL,
        detail  TEXT NOT NULL
    );
",
    // 2 (P7, second step): level and XP as columns, items as rows. A version 1 row keeps
    // its items in its state until it is next saved.
    "
    ALTER TABLE characters ADD COLUMN level INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE characters ADD COLUMN xp REAL NOT NULL DEFAULT 0;
    CREATE TABLE items (
        id          INTEGER PRIMARY KEY,
        owner_kind  TEXT NOT NULL,
        owner       TEXT NOT NULL COLLATE NOCASE,
        form        INTEGER NOT NULL,
        count       INTEGER NOT NULL,
        condition   REAL,
        item_owner  INTEGER,
        equipped    INTEGER NOT NULL DEFAULT 0,
        mods        INTEGER NOT NULL DEFAULT 0,
        live        INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX items_by_owner ON items (owner_kind, owner);
",
    // 3 (P7): the world's snapshots.
    "
    CREATE TABLE world (
        id     INTEGER PRIMARY KEY,
        at     INTEGER NOT NULL,
        bytes  BLOB NOT NULL
    );
",
    // 4 (A1): accounts; a character's account.
    "
    CREATE TABLE accounts (
        name        TEXT PRIMARY KEY COLLATE NOCASE,
        hash        TEXT NOT NULL,
        created     INTEGER NOT NULL,
        last_login  INTEGER
    );
    ALTER TABLE characters ADD COLUMN account TEXT COLLATE NOCASE;
",
    // 5 (server authority, stage 3): a character's version, `rev`: 0 for one kept before
    // the server checked progressions, [`CHARACTER_REV`] once saved by a build that does.
    "
    ALTER TABLE characters ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
",
    // 6 (online stage 4, §26.44): the server's operations on items, one row each, by its
    // key (the server's run, the session and the command's number).
    "
    CREATE TABLE operations (
        id      INTEGER PRIMARY KEY,
        op      TEXT NOT NULL UNIQUE,
        at      INTEGER NOT NULL,
        kind    TEXT NOT NULL,
        who     TEXT NOT NULL,
        detail  TEXT NOT NULL
    );
",
    // 7 (online stage 4, the rest, §26.45): what lies loose in the world by the players'
    // hands, kept with the operation that put it there or took it ([`LooseRow`]); the
    // stakes up in the server's book ([`StakeRow`]); small facts of the store's own
    // ([`Store::meta`]).
    "
    CREATE TABLE loose (
        ref        INTEGER PRIMARY KEY,
        lies       INTEGER NOT NULL DEFAULT 1,
        form       INTEGER NOT NULL,
        count      INTEGER NOT NULL,
        condition  REAL,
        mods       INTEGER NOT NULL DEFAULT 0,
        cell       INTEGER NOT NULL,
        x REAL NOT NULL, y REAL NOT NULL, z REAL NOT NULL,
        rx REAL NOT NULL, ry REAL NOT NULL, rz REAL NOT NULL,
        at         INTEGER NOT NULL
    );
    CREATE TABLE stakes (
        id         TEXT PRIMARY KEY,
        character  TEXT NOT NULL COLLATE NOCASE,
        form       INTEGER NOT NULL,
        count      INTEGER NOT NULL,
        detail     TEXT NOT NULL,
        at         INTEGER NOT NULL
    );
    CREATE TABLE meta (
        key    TEXT PRIMARY KEY,
        value  TEXT NOT NULL
    );
",
    // 8 (online, §26.46): the containers the server made at run time (a body, one an admin
    // placed: a number at or above 0xFF000000), kept from their making to their going, so
    // the world after a crash has them whatever its snapshot says ([`PlacedRow`]).
    "
    CREATE TABLE placed (
        ref    INTEGER PRIMARY KEY,
        form   INTEGER NOT NULL,
        cell   INTEGER NOT NULL,
        x REAL NOT NULL, y REAL NOT NULL, z REAL NOT NULL,
        rx REAL NOT NULL, ry REAL NOT NULL, rz REAL NOT NULL,
        at     INTEGER NOT NULL
    );
",
    // 9 (online stage 8, §26.54): the world's revisions. A snapshot names the revision it
    // holds (`world.rev`); what the world did after it that no row of the items keeps (an
    // actor died, a lock opened, an object reset by its respawn clock) is a fact of a later
    // revision ([`FactRow`]), put on the snapshot at a start and dropped once a snapshot
    // holds it.
    "
    ALTER TABLE world ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;
    CREATE TABLE facts (
        id      INTEGER PRIMARY KEY,
        ref     INTEGER NOT NULL,
        kind    TEXT NOT NULL,
        rev     INTEGER NOT NULL,
        at      INTEGER NOT NULL,
        detail  TEXT NOT NULL
    );
    CREATE INDEX facts_by_rev ON facts (rev);
",
    // 10 (online, player ids step B, §26.57): each character's public id, the number the
    // players know it by on the wire (`nvf_net::net::PlayerId`): given once from a counter
    // ([`META_NEXT_CHARACTER_ID`]) and never given again, also after the character is gone.
    // The characters kept before get theirs from their rows' order.
    "
    ALTER TABLE characters ADD COLUMN id INTEGER;
    UPDATE characters SET id = rowid;
    CREATE UNIQUE INDEX characters_by_id ON characters (id);
    INSERT OR REPLACE INTO meta (key, value) SELECT 'next-character-id', CAST(COALESCE(MAX(id), 0) + 1 AS TEXT) FROM characters;
",
    // 11 (online stage 9, §26.58): the world's snapshots in save container 2 (the online
    // players' keys renamed). The rows are converted by [`rename_world`] in the same
    // transaction; the tables do not change.
    "
    INSERT OR REPLACE INTO meta (key, value) VALUES ('online-rename', 'container 2');
",
    // 12 (online bank B0, §26.59): each account's lines, written with the operation that
    // changed it ([`LedgerRow`]); the accounts an admin froze. `IF NOT EXISTS`: a file whose
    // version was set back by hand (the tests' older files) keeps the tables it has.
    "
    CREATE TABLE IF NOT EXISTS bank_ledger (
        id             INTEGER PRIMARY KEY,
        op             TEXT NOT NULL,
        at             INTEGER NOT NULL,
        account        INTEGER NOT NULL,
        delta          INTEGER NOT NULL,
        balance_after  INTEGER NOT NULL,
        kind           TEXT NOT NULL,
        other          TEXT NOT NULL,
        detail         TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS bank_ledger_by_account ON bank_ledger (account, id);
    CREATE TABLE IF NOT EXISTS bank_frozen (
        account  INTEGER PRIMARY KEY,
        at       INTEGER NOT NULL,
        who      TEXT NOT NULL,
        reason   TEXT NOT NULL
    );
",
    // 13 (online, Lua scripts, §26.63): each script package's key-value store
    // (`nvf.store`): its values as JSON, by package and key.
    "
    CREATE TABLE IF NOT EXISTS script_kv (
        package TEXT NOT NULL,
        key     TEXT NOT NULL,
        value   TEXT NOT NULL,
        at      INTEGER NOT NULL,
        PRIMARY KEY (package, key)
    );
",
    // 14 (online, the players' houses, §26.104): a property with an owner ([`PropertyRow`];
    // a free one has no row), who else may come in, what happened to it, and until when a
    // character's lost and found (a vault of the bank's kind) is kept.
    "
    CREATE TABLE IF NOT EXISTS property (
        def         TEXT PRIMARY KEY COLLATE NOCASE,
        kind        TEXT NOT NULL,
        owner       INTEGER NOT NULL,
        since       INTEGER NOT NULL,
        paid_until  INTEGER NOT NULL,
        state       TEXT NOT NULL
    );
    CREATE TABLE IF NOT EXISTS property_access (
        property   TEXT NOT NULL COLLATE NOCASE,
        character  INTEGER NOT NULL,
        role       TEXT NOT NULL,
        by         INTEGER NOT NULL,
        since      INTEGER NOT NULL,
        PRIMARY KEY (property, character)
    );
    CREATE TABLE IF NOT EXISTS property_log (
        id         INTEGER PRIMARY KEY,
        property   TEXT NOT NULL COLLATE NOCASE,
        at         INTEGER NOT NULL,
        character  INTEGER NOT NULL,
        action     TEXT NOT NULL,
        detail     TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS property_log_by_property ON property_log (property, id);
    CREATE TABLE IF NOT EXISTS property_lost (
        character  INTEGER PRIMARY KEY,
        until      INTEGER NOT NULL
    );
",
    // 15 (online, the players' own factions, §26.123): a faction ([`FactionRow`]), its
    // members (a character is in one at most; its name kept beside it, to be listed while
    // it is away) and what happened to it.
    "
    CREATE TABLE IF NOT EXISTS faction (
        id       INTEGER PRIMARY KEY,
        name     TEXT NOT NULL UNIQUE COLLATE NOCASE,
        founded  INTEGER NOT NULL,
        kills    INTEGER NOT NULL,
        deaths   INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS faction_member (
        character  INTEGER PRIMARY KEY,
        faction    INTEGER NOT NULL,
        rank       INTEGER NOT NULL,
        joined     INTEGER NOT NULL,
        name       TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS faction_member_by_faction ON faction_member (faction);
    CREATE TABLE IF NOT EXISTS faction_log (
        id         INTEGER PRIMARY KEY,
        faction    INTEGER NOT NULL,
        at         INTEGER NOT NULL,
        character  INTEGER NOT NULL,
        action     TEXT NOT NULL,
        detail     TEXT NOT NULL
    );
    CREATE INDEX IF NOT EXISTS faction_log_by_faction ON faction_log (faction, id);
",
    // 16 (online, a faction's treasury, §26.129): the caps a faction holds, a row each
    // faction that ever held any. Who put caps in and took them out is in `faction_log`
    // (`deposit`, `withdraw`).
    "
    CREATE TABLE IF NOT EXISTS faction_treasury (
        faction  INTEGER PRIMARY KEY,
        caps     INTEGER NOT NULL
    );
",
    // 17 (online, the capture points, §26.293): what a faction did against other players
    // ([`FactionRow`]'s `loners`, `rivals` and `captures`), a row each faction that did
    // anything; and each point a faction holds ([`PointRow`]; one nobody holds has no row).
    "
    CREATE TABLE IF NOT EXISTS faction_score (
        faction   INTEGER PRIMARY KEY,
        loners    INTEGER NOT NULL,
        rivals    INTEGER NOT NULL,
        captures  INTEGER NOT NULL
    );
    CREATE TABLE IF NOT EXISTS capture_point (
        point    TEXT PRIMARY KEY COLLATE NOCASE,
        faction  INTEGER NOT NULL,
        since    INTEGER NOT NULL,
        loot_at  INTEGER NOT NULL,
        waiting  INTEGER NOT NULL
    );
",
];

/// The step (its index in [`MIGRATIONS`]) whose transaction also converts the world's
/// snapshots ([`rename_world`]). One-shot, with `fnv_save::rename_migration`: goes with it.
const RENAME_STEP: usize = 10;

/// Schema 11's conversion of the world's snapshots (one-shot, `fnv_save::rename_migration`):
/// each snapshot of container 1 rewritten as container 2. A snapshot that cannot be converted
/// without losing a part is dropped (the next start makes a new world from the plugins, or
/// from an older snapshot that converted): the accounts, characters, items and every other
/// table are kept as they are. What it did, a line each.
fn rename_world(tx: &rusqlite::Transaction) -> Result<Vec<String>, Error> {
    let rows: Vec<(i64, i64, Vec<u8>)> = {
        let mut st = tx.prepare("SELECT id, rev, bytes FROM world ORDER BY id")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    let mut notes = Vec::new();
    let (mut converted, mut kept) = (0, 0);
    for (id, rev, bytes) in rows {
        // Bytes that are no save at all (tests keep any) are not this step's to judge.
        if fnv_save::rename_migration::container_of(&bytes).is_none() {
            kept += 1;
            continue;
        }
        match fnv_save::rename_migration::convert_bytes(&bytes) {
            Ok(Some(new)) => {
                tx.execute("UPDATE world SET bytes = ?1 WHERE id = ?2", rusqlite::params![new, id])?;
                converted += 1;
            }
            Ok(None) => kept += 1,
            Err(e) => {
                tx.execute("DELETE FROM world WHERE id = ?1", [id])?;
                notes.push(format!("the world snapshot {id} (revision {rev}) could not be converted ({e}): dropped; the accounts, characters and items are kept"));
            }
        }
    }
    notes.insert(0, format!("schema 11: {converted} world snapshot(s) converted to the online names, {kept} already were"));
    Ok(notes)
}

/// [`Store::meta`]'s key: the loose items' rows were first filled from the world (§26.45:
/// a database of schema 6 has none, while its world's snapshot has the players' drops).
pub const META_LOOSE_SEEDED: &str = "loose-seeded";

/// [`Store::meta`]'s key: the placed containers' rows were first filled from the world
/// (§26.46: a database of schema 7 has none, while its world's snapshot has them).
pub const META_PLACED_SEEDED: &str = "placed-seeded";

/// [`Store::meta`]'s key: the run-time references' numbers reserved (§26.46): the server
/// gives no number below it to a new reference after a restart ([`Store::reserve_refs`]).
pub const META_NEXT_REF: &str = "next-ref";

/// [`Store::meta`]'s key: the next character's public id (schema 10, §26.57); none is given
/// twice ([`CharacterRow::id`]).
pub const META_NEXT_CHARACTER_ID: &str = "next-character-id";

/// [`Store::meta`]'s key: the world's game days passed (GameDaysPassed) as last kept with
/// the characters (§26.54): a world restored from an older snapshot has its clock moved on
/// to it, so its time does not go back.
pub const META_WORLD_DAYS: &str = "world-days";

/// A world fact (schema 9, §26.54): what the server's world did in revision `rev` that no
/// item row keeps, in the order kept. `kind` and `detail` are the server's words
/// (`online::server::revisions`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FactRow {
    pub reference: u32,
    pub kind: String,
    pub rev: i64,
    pub detail: String,
}

/// The character version this build saves ([`CharacterRow::rev`]): 1, its progression is
/// the server's (online-server.md §25, stage 3).
pub const CHARACTER_REV: i64 = 1;

/// The shortest password taken (characters) [design: §17.2].
pub const PASSWORD_MIN: usize = 8;
/// The longest password taken (bytes): Argon2 takes any, a bound keeps the work bounded.
pub const PASSWORD_MAX: usize = 128;

/// Why an account name is not taken, if it is not: 3-24 characters, letters, digits, `_`
/// and `-` (§17.2).
pub fn valid_name(name: &str) -> Result<(), &'static str> {
    let n = name.chars().count();
    if !(3..=24).contains(&n) {
        return Err("a name is 3 to 24 characters");
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        return Err("a name is letters, digits, _ and - only");
    }
    Ok(())
}

/// Why a password is not taken, if it is not.
pub fn valid_password(password: &str) -> Result<(), &'static str> {
    if password.chars().count() < PASSWORD_MIN {
        return Err("a password is at least 8 characters");
    }
    if password.len() > PASSWORD_MAX {
        return Err("a password is at most 128 bytes");
    }
    Ok(())
}

/// What a registration or a log-in came to: `Ok` with the account's name as kept (its
/// case), or why not, in words to show the player.
pub type AccountAnswer = Result<String, String>;

fn hash_password(password: &str) -> Result<String, String> {
    use argon2::password_hash::{rand_core::OsRng, PasswordHasher, SaltString};
    let salt = SaltString::generate(&mut OsRng);
    argon2::Argon2::default().hash_password(password.as_bytes(), &salt).map(|h| h.to_string()).map_err(|e| e.to_string())
}

fn password_matches(password: &str, hash: &str) -> bool {
    use argon2::password_hash::{PasswordHash, PasswordVerifier};
    PasswordHash::new(hash).is_ok_and(|h| argon2::Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// World snapshots kept: the newest this many [design: §16.2, "the newest two kept"].
pub const WORLD_KEPT: i64 = 2;

/// `items.owner_kind` of a character's own items.
pub const OWNER_CHARACTER: &str = "character";
/// `items.owner_kind` of a world container's (or body's) items, owner its reference as
/// `0x` and eight hex digits (§18.1).
pub const OWNER_CONTAINER: &str = "container";

/// `items.owner_kind` of a bank account's caps (schema 12, §26.59), owner the character's
/// public id in decimal.
pub const OWNER_BANK: &str = "bank";

/// `items.owner_kind` of a character's vault at one bank (§26.83), owner
/// `<public id>:<the bank's Editor ID>`. No schema step: `owner_kind` is text.
pub const OWNER_VAULT: &str = "vault";

/// The form a bank account's balance is counted in (caps, `fnv_game::online::bank::CAPS`).
pub const BANK_CAPS: u32 = 0x0F;

/// One line of a bank account's journal (schema 12, §26.59): what an operation changed in
/// the account (`delta` caps, below 0 out of it) and its balance after, what it was
/// (`kind`: deposit, withdraw, fee, transfer, admin), the other side (a character, a
/// reference, a reason) and words for the statement. `op` and `at` are the operation's key
/// and time, filled when read (an operation's own lines take its key when kept).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LedgerRow {
    pub op: String,
    pub at: i64,
    pub account: u32,
    pub delta: i64,
    pub balance_after: i64,
    pub kind: String,
    pub other: String,
    pub detail: String,
}

/// One account as [`Store::bank_check`] finds it: the caps its rows hold, the sum of its
/// journal's lines, and how many lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BankCheck {
    pub account: u32,
    pub balance: i64,
    pub ledger: i64,
    pub lines: i64,
}

/// `path`'s copy before a schema change, `<name>.bak-<YYYY-MM-DD>` of the day `at`
/// (seconds since 1970, UTC).
pub fn backup_name(path: &Path, at: i64) -> std::path::PathBuf {
    // Days to a civil date [documented: Howard Hinnant, "chrono-Compatible Low-Level Date
    // Algorithms", civil_from_days].
    let z = at.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let mut name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(format!(".bak-{y:04}-{m:02}-{d:02}"));
    path.with_file_name(name)
}

/// Seconds since 1970 (UTC).
fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// One stack of items: `count` of form `form`, and what sets it apart from others of the
/// form (the engine's inventory group: condition as a fraction, the owner's FormID, worn,
/// a weapon's mods, a planted live explosive).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ItemRow {
    pub form: u32,
    pub count: i32,
    pub condition: Option<f32>,
    pub owner: Option<u32>,
    pub equipped: bool,
    pub mods: u8,
    pub live: bool,
}

/// A character as kept: its state (the engine's bytes), level and XP, its items, and the
/// account it belongs to (none before accounts, schema 4).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CharacterRow {
    pub state: Vec<u8>,
    pub level: i64,
    pub xp: f64,
    pub items: Vec<ItemRow>,
    pub account: Option<String>,
    /// The character's version ([`CHARACTER_REV`]; 0 before schema 5).
    pub rev: i64,
    /// Its public id (schema 10, §26.57): read back as kept; on a save, the one reserved for
    /// a new character ([`Lookup::id`]), or 0 for the next one. A kept character keeps its
    /// own whatever a save says.
    pub id: u32,
}

/// A character looked up for a player who logs in ([`Op::LoadCharacter`]): the one kept, or
/// none (a new one) with the public id reserved for it, which its first save keeps.
#[derive(Clone, Debug, PartialEq)]
pub struct Lookup {
    pub row: Option<CharacterRow>,
    pub id: u32,
}

/// A reference of the world the players' hands changed, as kept (schema 7, §26.45).
///
/// - `lies`: an item a player dropped (a reference the server made), lying at `cell` and
///   `pos` (`rot`), `count` of `form` with its condition and mods: the world after a restart
///   has it so, whatever its snapshot says.
/// - not `lies`: a reference a player took that is not a drop (one the plugins placed): the
///   world after a restart has it gone (its other fields are what it was).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LooseRow {
    pub reference: u32,
    pub lies: bool,
    pub form: u32,
    pub count: i32,
    pub condition: Option<f32>,
    pub mods: u8,
    pub cell: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
}

/// A container the server made at run time, as kept (schema 8, §26.46): its number
/// (`reference`, at or above 0xFF000000), its base, where it stands. Its contents are rows
/// of `items` as any container's (owner `0x` and its number). Kept from its making to its
/// going, both with its contents in one transaction ([`Store::set_placed`]); an operation
/// on its items keeps its row too ([`Operation::placed`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlacedRow {
    pub reference: u32,
    pub form: u32,
    pub cell: u32,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
}

/// A placed container's owner name in `items` (as the server's containers are named).
pub fn container_owner(reference: u32) -> String {
    format!("0x{reference:08X}")
}

/// A stake up in the server's book (schema 7, §26.45): `count` of `form` taken off
/// `character`, kept until the stake is won, lost or given back; a server that starts
/// with stakes kept gives each back to its character once ([`Store::return_stakes`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct StakeRow {
    pub id: String,
    pub character: String,
    pub form: u32,
    pub count: i32,
    pub detail: String,
}

/// The answer to a [`Op::LoadCharacter`]: the character or none kept, or the error.
pub type Loaded = Result<Lookup, String>;

/// A property with an owner (schema 14, §26.104): `def` its name in the server's housing
/// file, `kind` what it is ("house"), `owner` the character's public id, the times seconds
/// since 1970.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PropertyRow {
    pub def: String,
    pub kind: String,
    pub owner: u32,
    pub since: i64,
    pub paid_until: i64,
    pub state: String,
}

/// A change to the properties' tables ([`Op::Property`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyOp {
    /// The property's row, new or replaced.
    Put(PropertyRow),
    /// The property has no owner any more: its row and its guests go.
    Free { def: String },
    /// `character` may come in as `role` (asked by `by`), or no longer (`None`).
    Access { def: String, character: u32, role: Option<String>, by: u32 },
    /// A line of the property's log.
    Log { def: String, character: u32, action: String, detail: String },
    /// `character`'s lost and found is kept until `until`, or holds nothing more (`None`).
    Lost { character: u32, until: Option<i64> },
}

/// A line of a property's log: when, who (a public id, 0 the server), what.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyLogRow {
    pub at: i64,
    pub character: u32,
    pub action: String,
    pub detail: String,
}

/// A faction of the players' own (schema 15, §26.123): its number, its name (unique,
/// any case), when it was founded (seconds since 1970) and what its members did since.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FactionRow {
    pub id: u32,
    pub name: String,
    pub founded: i64,
    /// NPCs and creatures its members killed, and its members' deaths, while of it.
    pub kills: u64,
    pub deaths: u64,
    /// Players of no faction and players of other factions its members killed, and the
    /// points they captured, while of it (schema 17, §26.293).
    pub loners: u64,
    pub rivals: u64,
    pub captures: u64,
}

/// A capture point a faction holds (schema 17, §26.293): the point's name in the server's
/// file, the faction, since when, when its next loot is due (seconds since 1970) and how
/// many rounds of loot lie in its chest with nobody having come for them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PointRow {
    pub point: String,
    pub faction: u32,
    pub since: i64,
    pub loot_at: i64,
    pub waiting: u32,
}

/// A faction's member: the character's public id, its faction, its rank there (the
/// server's own numbers), since when, and the character's name as last seen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FactionMemberRow {
    pub character: u32,
    pub faction: u32,
    pub rank: u8,
    pub joined: i64,
    pub name: String,
}

/// A change to the factions' tables ([`Op::Faction`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FactionOp {
    /// The faction's row, new or replaced.
    Put(FactionRow),
    /// The faction is no more: its row and its members go, its log stays.
    Drop { id: u32 },
    /// The member's row, new or replaced (a character joined, its rank or name changed).
    Member(FactionMemberRow),
    /// `character` is of no faction any more.
    Out { character: u32 },
    /// A line of the faction's log: who (a public id, 0 the server), what.
    Log { faction: u32, character: u32, action: String, detail: String },
    /// The caps in the faction's treasury now (schema 16, §26.129).
    Treasury { faction: u32, caps: i64 },
    /// A capture point held, new or replaced (schema 17, §26.293).
    Point(PointRow),
    /// Nobody holds that point any more.
    PointFree { point: String },
}

/// [`Store::faction`] on any connection.
pub fn faction_in(db: &Connection, op: &FactionOp) -> Result<(), Error> {
    match op {
        // By its number: a name another faction holds is an error, not that faction replaced.
        FactionOp::Put(r) => {
            db.execute("INSERT INTO faction (id, name, founded, kills, deaths) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT(id) DO UPDATE SET name = excluded.name, founded = excluded.founded, kills = excluded.kills, deaths = excluded.deaths", params![r.id, r.name, r.founded, r.kills as i64, r.deaths as i64])?;
            db.execute("INSERT OR REPLACE INTO faction_score (faction, loners, rivals, captures) VALUES (?1, ?2, ?3, ?4)", params![r.id, r.loners as i64, r.rivals as i64, r.captures as i64])?;
        }
        FactionOp::Drop { id } => {
            db.execute("DELETE FROM faction WHERE id = ?1", params![id])?;
            db.execute("DELETE FROM faction_member WHERE faction = ?1", params![id])?;
            db.execute("DELETE FROM faction_treasury WHERE faction = ?1", params![id])?;
            db.execute("DELETE FROM faction_score WHERE faction = ?1", params![id])?;
            db.execute("DELETE FROM capture_point WHERE faction = ?1", params![id])?;
        }
        FactionOp::Treasury { faction, caps } => {
            db.execute("INSERT OR REPLACE INTO faction_treasury (faction, caps) VALUES (?1, ?2)", params![faction, caps])?;
        }
        FactionOp::Point(p) => {
            db.execute("INSERT OR REPLACE INTO capture_point (point, faction, since, loot_at, waiting) VALUES (?1, ?2, ?3, ?4, ?5)", params![p.point, p.faction, p.since, p.loot_at, p.waiting])?;
        }
        FactionOp::PointFree { point } => {
            db.execute("DELETE FROM capture_point WHERE point = ?1", params![point])?;
        }
        FactionOp::Member(m) => {
            db.execute("INSERT OR REPLACE INTO faction_member (character, faction, rank, joined, name) VALUES (?1, ?2, ?3, ?4, ?5)", params![m.character, m.faction, m.rank, m.joined, m.name])?;
        }
        FactionOp::Out { character } => {
            db.execute("DELETE FROM faction_member WHERE character = ?1", params![character])?;
        }
        FactionOp::Log { faction, character, action, detail } => {
            db.execute("INSERT INTO faction_log (faction, at, character, action, detail) VALUES (?1, ?2, ?3, ?4, ?5)", params![faction, now(), character, action, detail])?;
        }
    }
    Ok(())
}

/// [`Store::property`] on any connection.
pub fn property_in(db: &Connection, op: &PropertyOp) -> Result<(), Error> {
    match op {
        PropertyOp::Put(r) => {
            db.execute("INSERT OR REPLACE INTO property (def, kind, owner, since, paid_until, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![r.def, r.kind, r.owner, r.since, r.paid_until, r.state])?;
        }
        PropertyOp::Free { def } => {
            db.execute("DELETE FROM property WHERE def = ?1", params![def])?;
            db.execute("DELETE FROM property_access WHERE property = ?1", params![def])?;
        }
        PropertyOp::Access { def, character, role: Some(role), by } => {
            db.execute("INSERT OR REPLACE INTO property_access (property, character, role, by, since) VALUES (?1, ?2, ?3, ?4, ?5)", params![def, character, role, by, now()])?;
        }
        PropertyOp::Access { def, character, role: None, .. } => {
            db.execute("DELETE FROM property_access WHERE property = ?1 AND character = ?2", params![def, character])?;
        }
        PropertyOp::Log { def, character, action, detail } => {
            db.execute("INSERT INTO property_log (property, at, character, action, detail) VALUES (?1, ?2, ?3, ?4, ?5)", params![def, now(), character, action, detail])?;
        }
        PropertyOp::Lost { character, until: Some(until) } => {
            db.execute("INSERT OR REPLACE INTO property_lost (character, until) VALUES (?1, ?2)", params![character, until])?;
        }
        PropertyOp::Lost { character, until: None } => {
            db.execute("DELETE FROM property_lost WHERE character = ?1", params![character])?;
        }
    }
    Ok(())
}

/// The last `n` lines of property `def`'s log, newest first, on any connection (a read on
/// the store's thread, [`StoreThread::read`]).
pub fn property_log_in(db: &Connection, def: &str, n: usize) -> Result<Vec<PropertyLogRow>, Error> {
    let mut st = db.prepare_cached("SELECT at, character, action, detail FROM property_log WHERE property = ?1 ORDER BY id DESC LIMIT ?2")?;
    let rows = st.query_map(params![def, n as i64], |r| Ok(PropertyLogRow { at: r.get(0)?, character: r.get(1)?, action: r.get(2)?, detail: r.get(3)? }))?;
    rows.collect()
}

/// A server's operation on items as kept ([`Store::commit`]): its key (unique), what it
/// was, by whom, and the rows of every container (`0x` and eight hex digits) and character
/// (by name) it changed, as they are after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Operation {
    pub op: String,
    pub kind: String,
    pub who: String,
    pub detail: String,
    pub containers: Vec<(String, Vec<ItemRow>)>,
    pub characters: Vec<(String, Vec<ItemRow>)>,
    /// Loose references as they are after it (a drop's, a pickup's), and those no longer
    /// kept (a dropped item picked up: gone with its reference).
    pub loose: Vec<LooseRow>,
    pub loose_gone: Vec<u32>,
    /// Stakes up after it, and those no longer up (won, lost).
    pub stakes: Vec<StakeRow>,
    pub stakes_gone: Vec<String>,
    /// The run-time containers among `containers`, kept as placed with them (§26.46).
    pub placed: Vec<PlacedRow>,
    /// Bank accounts' rows as they are after it, by the character's public id (§26.59).
    pub banks: Vec<(u32, Vec<ItemRow>)>,
    /// Vaults' rows as they are after it, by owner (`<public id>:<bank>`, §26.83).
    pub vaults: Vec<(String, Vec<ItemRow>)>,
    /// The accounts' journal lines it writes (once: only when the operation is new).
    pub ledger: Vec<LedgerRow>,
    /// Rows of the scripts' stores it writes: package, key, value (none: deleted).
    pub scripts: Vec<(String, String, Option<String>)>,
}

/// How an operation was kept: new, or its key was kept before (its rows written again).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Committed {
    Saved,
    Again,
}

/// The answer to an [`Op::Commit`], once its batch is committed (or why it was not).
pub type CommitAnswer = Result<Committed, String>;

/// An online server's database (module notes).
pub struct Store {
    db: Connection,
    /// What opening the file changed in it, a line each (a schema step that says more than
    /// its number: schema 11's conversion).
    notes: Vec<String>,
    /// The file (none in memory): the account checks open it for reading on threads of
    /// their own ([`StoreThread`]).
    path: Option<std::path::PathBuf>,
    /// The writes that failed since the last flush was answered (the newest
    /// [`UNFLUSHED_MAX`]), which the next flush answers with ([`StoreThread::flush`]).
    unflushed: Vec<String>,
}

/// How many failed writes a flush names at most.
const UNFLUSHED_MAX: usize = 32;

impl Store {
    /// Open (or make) the database at `path` and bring its schema up to date. A file of an
    /// older schema is first copied beside it as `<name>.bak-<YYYY-MM-DD>` ([`backup_name`];
    /// `-2`, `-3`... after it when a copy of that day is there already: every schema change
    /// has its own copy, and an older copy is never overwritten), so a step that goes wrong
    /// loses nothing.
    pub fn open(path: &Path) -> Result<Store, Error> {
        if path.exists() {
            let version: i64 = Connection::open(path)?.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if (version as usize) < MIGRATIONS.len() {
                let day = backup_name(path, now());
                let bak = std::iter::once(day.clone())
                    .chain((2..).map(|n| {
                        let mut s = day.as_os_str().to_os_string();
                        s.push(format!("-{n}"));
                        std::path::PathBuf::from(s)
                    }))
                    .find(|p| !p.exists())
                    .expect("a free name");
                {
                    std::fs::copy(path, &bak).map_err(|e| Error::InvalidParameterName(format!("the database could not be copied to {} before its schema changed: {e}", bak.display())))?;
                    // Its write-ahead log too, which holds the commits not yet in the file.
                    let mut wal = path.as_os_str().to_os_string();
                    wal.push("-wal");
                    if Path::new(&wal).exists() {
                        let mut to = bak.as_os_str().to_os_string();
                        to.push("-wal");
                        let _ = std::fs::copy(Path::new(&wal), Path::new(&to));
                    }
                }
            }
        }
        let mut s = Self::with(Connection::open(path)?)?;
        s.path = Some(path.to_path_buf());
        Ok(s)
    }

    /// A database in memory, for tests.
    pub fn in_memory() -> Result<Store, Error> {
        Self::with(Connection::open_in_memory()?)
    }

    fn with(mut db: Connection) -> Result<Store, Error> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        let version: i64 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version as usize > MIGRATIONS.len() {
            return Err(Error::InvalidParameterName(format!("the database is of schema version {version}, newer than this build's {}", MIGRATIONS.len())));
        }
        let mut notes = Vec::new();
        for (i, step) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = db.transaction()?;
            tx.execute_batch(step)?;
            if i == RENAME_STEP {
                notes.extend(rename_world(&tx)?);
            }
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(Store { db, notes, path: None, unflushed: Vec::new() })
    }

    /// What opening the file changed in it (schema 11's conversion), a line each.
    pub fn opened_notes(&self) -> &[String] {
        &self.notes
    }

    /// The schema version of the open file.
    pub fn version(&self) -> Result<i64, Error> {
        self.db.pragma_query_value(None, "user_version", |r| r.get(0))
    }

    /// Keep character `name` (a new row, or the row and its items replaced), in one
    /// transaction.
    pub fn save_character(&mut self, name: &str, row: &CharacterRow) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        save_character_in(&tx, name, row)?;
        tx.commit()
    }

    /// Character `name`, if one is kept.
    pub fn load_character(&self, name: &str) -> Result<Option<CharacterRow>, Error> {
        load_character_in(&self.db, name)
    }

    /// The names of the characters kept, by name.
    pub fn characters(&self) -> Result<Vec<String>, Error> {
        let mut st = self.db.prepare("SELECT name FROM characters ORDER BY name COLLATE NOCASE")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    /// Append to the audit log.
    pub fn audit(&mut self, kind: &str, who: &str, detail: &str) -> Result<(), Error> {
        audit_in(&self.db, kind, who, detail)
    }

    /// Keep `items` as everything `owner` of `owner_kind` holds (its rows replaced), in one
    /// transaction.
    pub fn save_items(&mut self, owner_kind: &str, owner: &str, items: &[ItemRow]) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        save_items_in(&tx, owner_kind, owner, items)?;
        tx.commit()
    }

    /// Keep a snapshot of the world (the engine's save file's bytes) holding revision `rev`
    /// and every fact of it and before (those facts go), dropping all but the newest
    /// [`WORLD_KEPT`] snapshots, in one transaction.
    pub fn save_world(&mut self, bytes: &[u8], rev: i64) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        save_world_in(&tx, bytes, rev)?;
        tx.commit()
    }

    /// The newest snapshot's revision (0: one kept before schema 9), if any.
    pub fn newest_world_rev(&self) -> Result<Option<i64>, Error> {
        self.db.query_row("SELECT rev FROM world ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).optional()
    }

    /// Keep world fact `f` (§26.54).
    pub fn fact(&mut self, f: &FactRow) -> Result<(), Error> {
        fact_in(&self.db, f)
    }

    /// The facts kept, in the order kept.
    pub fn facts(&self) -> Result<Vec<FactRow>, Error> {
        let mut st = self.db.prepare("SELECT ref, kind, rev, detail FROM facts ORDER BY id")?;
        let rows = st.query_map([], |r| Ok(FactRow { reference: r.get(0)?, kind: r.get(1)?, rev: r.get(2)?, detail: r.get(3)? }))?;
        rows.collect()
    }

    /// The highest revision the database names (a snapshot's or a fact's), 0 with none: a
    /// server starting goes on from the next.
    pub fn top_rev(&self) -> Result<i64, Error> {
        let w: Option<i64> = self.db.query_row("SELECT MAX(rev) FROM world", [], |r| r.get(0))?;
        let f: Option<i64> = self.db.query_row("SELECT MAX(rev) FROM facts", [], |r| r.get(0))?;
        Ok(w.unwrap_or(0).max(f.unwrap_or(0)))
    }

    /// Keep the store's own fact `key` as `value`.
    pub fn set_meta(&mut self, key: &str, value: &str) -> Result<(), Error> {
        set_meta_in(&self.db, key, value)
    }

    /// Items that changed owner between a container and characters: the container's rows
    /// now (`owner_kind` and `owner`), and each character's change by form (count above 0:
    /// it took them, below 0: it put them in), in one transaction. A character not kept
    /// (none saved yet) takes no change. One kept with fewer than it put in is an error,
    /// and nothing of the move is kept.
    pub fn move_items(&mut self, owner_kind: &str, owner: &str, rows: &[ItemRow], moved: &[(String, Vec<(u32, i32)>)]) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        move_items_in(&tx, owner_kind, owner, rows, moved)?;
        tx.commit()
    }

    /// Keep operation `op` (module notes) in a transaction of its own. A character not
    /// kept (none saved yet) takes no rows: its first save carries them.
    pub fn commit(&mut self, op: &Operation) -> Result<Committed, Error> {
        let tx = self.db.transaction()?;
        let c = commit_in(&tx, op)?;
        tx.commit()?;
        Ok(c)
    }

    /// The operations kept, oldest first: (key, kind, who, detail).
    pub fn operations(&self) -> Result<Vec<(String, String, String, String)>, Error> {
        let mut st = self.db.prepare("SELECT op, kind, who, detail FROM operations ORDER BY id")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        rows.collect()
    }

    /// The loose references kept (schema 7), by reference.
    pub fn loose(&self) -> Result<Vec<LooseRow>, Error> {
        let mut st = self.db.prepare("SELECT ref, lies, form, count, condition, mods, cell, x, y, z, rx, ry, rz FROM loose ORDER BY ref")?;
        let rows = st.query_map([], |r| {
            Ok(LooseRow { reference: r.get(0)?, lies: r.get(1)?, form: r.get(2)?, count: r.get(3)?, condition: r.get(4)?, mods: r.get(5)?, cell: r.get(6)?, pos: [r.get(7)?, r.get(8)?, r.get(9)?], rot: [r.get(10)?, r.get(11)?, r.get(12)?] })
        })?;
        rows.collect()
    }

    /// Loose references kept anew (`put`, replacing a row of the same reference) and no
    /// longer (`gone`), the gone first, in one transaction; with `seeded`, the loose rows
    /// are marked filled from the world ([`META_LOOSE_SEEDED`]).
    pub fn set_loose(&mut self, put: &[LooseRow], gone: &[u32], seeded: bool) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        set_loose_in(&tx, put, gone, seeded)?;
        tx.commit()
    }

    /// The placed containers kept (schema 8), by reference.
    pub fn placed(&self) -> Result<Vec<PlacedRow>, Error> {
        let mut st = self.db.prepare("SELECT ref, form, cell, x, y, z, rx, ry, rz FROM placed ORDER BY ref")?;
        let rows = st.query_map([], |r| Ok(PlacedRow { reference: r.get(0)?, form: r.get(1)?, cell: r.get(2)?, pos: [r.get(3)?, r.get(4)?, r.get(5)?], rot: [r.get(6)?, r.get(7)?, r.get(8)?] }))?;
        rows.collect()
    }

    /// Placed containers kept anew (`put`: the row, and its contents when given, replacing
    /// what was kept of that number) and gone (`gone`: the row and its contents' rows), the
    /// gone first, in one transaction; with `seeded`, marked filled from the world
    /// ([`META_PLACED_SEEDED`]).
    pub fn set_placed(&mut self, put: &[(PlacedRow, Option<Vec<ItemRow>>)], gone: &[u32], seeded: bool) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        set_placed_in(&tx, put, gone, seeded)?;
        tx.commit()
    }

    /// Reserve the run-time references' numbers below `next` ([`META_NEXT_REF`]): the mark
    /// only goes up.
    pub fn reserve_refs(&mut self, next: u32) -> Result<(), Error> {
        reserve_refs_in(&self.db, next)
    }

    /// The lowest number a new run-time reference may take after a restart (§26.46): above
    /// the reserved mark and above every run-time number the database names (a placed
    /// container, a loose item, a container's rows), so none is given twice.
    pub fn refs_from(&self) -> Result<u32, Error> {
        let mark: u32 = self.meta(META_NEXT_REF)?.and_then(|v| v.parse().ok()).unwrap_or(0);
        let placed: Option<u32> = self.db.query_row("SELECT MAX(ref) FROM placed", [], |r| r.get(0))?;
        let loose: Option<u32> = self.db.query_row("SELECT MAX(ref) FROM loose WHERE ref >= ?1", params![RUN_TIME_REFS], |r| r.get(0))?;
        let mut st = self.db.prepare("SELECT DISTINCT owner FROM items WHERE owner_kind = ?1 AND owner LIKE '0x%'")?;
        let owners = st.query_map(params![OWNER_CONTAINER], |r| r.get::<_, String>(0))?;
        let mut top = placed.into_iter().chain(loose).max().unwrap_or(0);
        for o in owners {
            if let Some(n) = o?.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()) {
                top = top.max(n);
            }
        }
        Ok(mark.max(top.saturating_add(1)).max(RUN_TIME_REFS))
    }

    /// The store's own fact `key`, if kept.
    pub fn meta(&self, key: &str) -> Result<Option<String>, Error> {
        self.db.query_row("SELECT value FROM meta WHERE key = ?1", params![key], |r| r.get(0)).optional()
    }

    /// The script packages' stores (schema 13, §26.63): package, key, value (JSON).
    pub fn script_rows(&self) -> Result<Vec<(String, String, String)>, Error> {
        let mut st = self.db.prepare("SELECT package, key, value FROM script_kv ORDER BY package, key")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }

    /// The properties with an owner (schema 14, §26.104).
    pub fn properties(&self) -> Result<Vec<PropertyRow>, Error> {
        let mut st = self.db.prepare("SELECT def, kind, owner, since, paid_until, state FROM property ORDER BY def")?;
        let rows = st.query_map([], |r| Ok(PropertyRow { def: r.get(0)?, kind: r.get(1)?, owner: r.get(2)?, since: r.get(3)?, paid_until: r.get(4)?, state: r.get(5)? }))?;
        rows.collect()
    }

    /// Who else may come into each property: the property, the character's public id, its role.
    pub fn property_access(&self) -> Result<Vec<(String, u32, String)>, Error> {
        let mut st = self.db.prepare("SELECT property, character, role FROM property_access ORDER BY property, character")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }

    /// Until when each character's lost and found is kept: its public id, seconds since 1970.
    pub fn property_lost(&self) -> Result<Vec<(u32, i64)>, Error> {
        let mut st = self.db.prepare("SELECT character, until FROM property_lost ORDER BY character")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// The last `n` lines of property `def`'s log, newest first.
    pub fn property_log(&self, def: &str, n: usize) -> Result<Vec<PropertyLogRow>, Error> {
        property_log_in(&self.db, def, n)
    }

    /// A change to the properties' tables.
    pub fn property(&mut self, op: &PropertyOp) -> Result<(), Error> {
        property_in(&self.db, op)
    }

    /// The players' factions (schema 15, §26.123), by number, with what they did against
    /// other players (schema 17, §26.293; none yet: zeros).
    pub fn factions(&self) -> Result<Vec<FactionRow>, Error> {
        let mut st = self.db.prepare("SELECT id, name, founded, kills, deaths, COALESCE(loners, 0), COALESCE(rivals, 0), COALESCE(captures, 0) FROM faction LEFT JOIN faction_score ON faction_score.faction = faction.id ORDER BY id")?;
        let rows = st.query_map([], |r| {
            let n = |i: usize| r.get::<_, i64>(i).map(|v| v.max(0) as u64);
            Ok(FactionRow { id: r.get(0)?, name: r.get(1)?, founded: r.get(2)?, kills: n(3)?, deaths: n(4)?, loners: n(5)?, rivals: n(6)?, captures: n(7)? })
        })?;
        rows.collect()
    }

    /// The capture points held (schema 17, §26.293), by name.
    pub fn capture_points(&self) -> Result<Vec<PointRow>, Error> {
        let mut st = self.db.prepare("SELECT point, faction, since, loot_at, waiting FROM capture_point ORDER BY point")?;
        let rows = st.query_map([], |r| Ok(PointRow { point: r.get(0)?, faction: r.get(1)?, since: r.get(2)?, loot_at: r.get(3)?, waiting: r.get(4)? }))?;
        rows.collect()
    }

    /// Every faction's members, by character.
    pub fn faction_members(&self) -> Result<Vec<FactionMemberRow>, Error> {
        let mut st = self.db.prepare("SELECT character, faction, rank, joined, name FROM faction_member ORDER BY character")?;
        let rows = st.query_map([], |r| Ok(FactionMemberRow { character: r.get(0)?, faction: r.get(1)?, rank: r.get(2)?, joined: r.get(3)?, name: r.get(4)? }))?;
        rows.collect()
    }

    /// The last `n` lines of faction `id`'s log, newest first: when, who, what, its detail.
    pub fn faction_log(&self, id: u32, n: usize) -> Result<Vec<PropertyLogRow>, Error> {
        let mut st = self.db.prepare_cached("SELECT at, character, action, detail FROM faction_log WHERE faction = ?1 ORDER BY id DESC LIMIT ?2")?;
        let rows = st.query_map(params![id, n as i64], |r| Ok(PropertyLogRow { at: r.get(0)?, character: r.get(1)?, action: r.get(2)?, detail: r.get(3)? }))?;
        rows.collect()
    }

    /// The caps in each faction's treasury (schema 16, §26.129), by faction.
    pub fn faction_treasuries(&self) -> Result<Vec<(u32, i64)>, Error> {
        let mut st = self.db.prepare("SELECT faction, caps FROM faction_treasury ORDER BY faction")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// The last `n` lines of faction `id`'s log that are its treasury's (`deposit`,
    /// `withdraw`), newest first.
    pub fn faction_ledger(&self, id: u32, n: usize) -> Result<Vec<PropertyLogRow>, Error> {
        let mut st = self.db.prepare_cached("SELECT at, character, action, detail FROM faction_log WHERE faction = ?1 AND action IN ('deposit', 'withdraw') ORDER BY id DESC LIMIT ?2")?;
        let rows = st.query_map(params![id, n as i64], |r| Ok(PropertyLogRow { at: r.get(0)?, character: r.get(1)?, action: r.get(2)?, detail: r.get(3)? }))?;
        rows.collect()
    }

    /// A change to the factions' tables.
    pub fn faction(&mut self, op: &FactionOp) -> Result<(), Error> {
        faction_in(&self.db, op)
    }

    /// A script package's value kept, or deleted (`None`).
    pub fn set_script(&mut self, package: &str, key: &str, value: Option<&str>) -> Result<(), Error> {
        set_script_in(&self.db, package, key, value)
    }

    /// The stakes up (schema 7), by id.
    pub fn stakes(&self) -> Result<Vec<StakeRow>, Error> {
        let mut st = self.db.prepare("SELECT id, character, form, count, detail FROM stakes ORDER BY id")?;
        let rows = st.query_map([], |r| Ok(StakeRow { id: r.get(0)?, character: r.get(1)?, form: r.get(2)?, count: r.get(3)?, detail: r.get(4)? }))?;
        rows.collect()
    }

    /// A server starting with stakes up (it stopped, or fell, with a game open): each is
    /// given back to its character, `count` of `form` on its items, and taken out of the
    /// book, all in one transaction, so it is given back once (§26.45). A stake whose
    /// character is not kept is dropped. What was given back: (character, form, count).
    pub fn return_stakes(&mut self) -> Result<Vec<(String, u32, i32)>, Error> {
        let tx = self.db.transaction()?;
        let stakes: Vec<StakeRow> = {
            let mut st = tx.prepare("SELECT id, character, form, count, detail FROM stakes ORDER BY id")?;
            let rows = st.query_map([], |r| Ok(StakeRow { id: r.get(0)?, character: r.get(1)?, form: r.get(2)?, count: r.get(3)?, detail: r.get(4)? }))?;
            rows.collect::<Result<_, _>>()?
        };
        let mut back = Vec::new();
        for s in stakes {
            let kept: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM characters WHERE name = ?1)", params![s.character], |r| r.get(0))?;
            if kept && s.count > 0 && s.form != 0 {
                tx.execute("INSERT INTO items (owner_kind, owner, form, count) VALUES (?1, ?2, ?3, ?4)", params![OWNER_CHARACTER, s.character, s.form, s.count])?;
                audit_in(&tx, "stake returned", &s.character, &format!("{} of {:#010X}: {} ({})", s.count, s.form, s.detail, s.id))?;
                back.push((s.character.clone(), s.form, s.count));
            } else {
                audit_in(&tx, "stake dropped", &s.character, &format!("{} of {:#010X}: {} ({}): no character kept", s.count, s.form, s.detail, s.id))?;
            }
            tx.execute("DELETE FROM stakes WHERE id = ?1", params![s.id])?;
        }
        tx.commit()?;
        Ok(back)
    }

    /// Everything `owner` of `owner_kind` holds, its rows in order (none: no row kept).
    pub fn items_of(&self, owner_kind: &str, owner: &str) -> Result<Vec<ItemRow>, Error> {
        let mut st = self.db.prepare_cached("SELECT form, count, condition, item_owner, equipped, mods, live FROM items WHERE owner_kind = ?1 AND owner = ?2 ORDER BY id")?;
        let rows = st.query_map(params![owner_kind, owner], |r| Ok(ItemRow { form: r.get(0)?, count: r.get(1)?, condition: r.get(2)?, owner: r.get(3)?, equipped: r.get(4)?, mods: r.get(5)?, live: r.get(6)? }))?;
        rows.collect()
    }

    /// The rows of `owner_kind` held by `owners` deleted, once the whole database is
    /// copied to `backup` (`VACUUM INTO`: a consistent copy of the open file, its
    /// write-ahead log included). Nothing is deleted when the copy fails, nor when a file is
    /// at `backup` already. An audit row of kind `forget-rows` names who asked (`who`) and
    /// how many rows went. The number of rows deleted.
    pub fn forget_owners_after_backup(&mut self, backup: &Path, owner_kind: &str, owners: &[String], who: &str) -> Result<usize, Error> {
        if backup.exists() {
            return Err(Error::InvalidParameterName(format!("{} is there already: no copy made, nothing deleted", backup.display())));
        }
        self.db.execute("VACUUM INTO ?1", params![backup.to_string_lossy()])?;
        let tx = self.db.transaction()?;
        let mut gone = 0;
        for owner in owners {
            gone += tx.execute("DELETE FROM items WHERE owner_kind = ?1 AND owner = ?2", params![owner_kind, owner])?;
        }
        audit_in(&tx, "forget-rows", who, &format!("{gone} rows of {} {owner_kind}s; copy before: {}", owners.len(), backup.display()))?;
        tx.commit()?;
        Ok(gone)
    }

    /// Make account `name` with `password` (the rules of [`valid_name`] and
    /// [`valid_password`]; a name taken ignoring case is refused).
    pub fn register(&mut self, name: &str, password: &str) -> Result<AccountAnswer, Error> {
        register_in(&self.db, name, password)
    }

    /// Log in to account `name` with `password`.
    pub fn log_in(&mut self, name: &str, password: &str) -> Result<AccountAnswer, Error> {
        log_in_in(&self.db, name, password)
    }

    /// The account a character belongs to, if it was made by one.
    pub fn character_account(&self, name: &str) -> Result<Option<String>, Error> {
        Ok(self.db.query_row("SELECT account FROM characters WHERE name = ?1", params![name], |r| r.get::<_, Option<String>>(0)).optional()?.flatten())
    }

    /// The newest world snapshot, if any.
    pub fn newest_world(&self) -> Result<Option<Vec<u8>>, Error> {
        self.db.query_row("SELECT bytes FROM world ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).optional()
    }

    /// Every owner of `owner_kind` with rows, and its rows, by owner.
    pub fn items_of_kind(&self, owner_kind: &str) -> Result<Vec<(String, Vec<ItemRow>)>, Error> {
        let mut st = self.db.prepare("SELECT owner, form, count, condition, item_owner, equipped, mods, live FROM items WHERE owner_kind = ?1 ORDER BY owner, id")?;
        let rows = st.query_map(params![owner_kind], |r| Ok((r.get::<_, String>(0)?, ItemRow { form: r.get(1)?, count: r.get(2)?, condition: r.get(3)?, owner: r.get(4)?, equipped: r.get(5)?, mods: r.get(6)?, live: r.get(7)? })))?;
        let mut out: Vec<(String, Vec<ItemRow>)> = Vec::new();
        for row in rows {
            let (owner, item) = row?;
            match out.last_mut() {
                Some((o, items)) if *o == owner => items.push(item),
                _ => out.push((owner, vec![item])),
            }
        }
        Ok(out)
    }

    /// Every bank account with rows (§26.59): its public id and its rows (an emptied
    /// account's marker row left out).
    pub fn banks(&self) -> Result<Vec<(u32, Vec<ItemRow>)>, Error> {
        banks_in(&self.db)
    }

    /// The newest `n` lines of `account`'s journal, newest first.
    pub fn bank_ledger(&self, account: u32, n: usize) -> Result<Vec<LedgerRow>, Error> {
        bank_ledger_in(&self.db, account, n)
    }

    /// The newest `n` lines of every account's journal, newest first, by account.
    pub fn bank_recent(&self, n: usize) -> Result<std::collections::BTreeMap<u32, Vec<LedgerRow>>, Error> {
        let mut st = self.db.prepare(
            "SELECT op, at, account, delta, balance_after, kind, other, detail FROM (SELECT *, ROW_NUMBER() OVER (PARTITION BY account ORDER BY id DESC) AS k FROM bank_ledger) WHERE k <= ?1 ORDER BY account, id DESC",
        )?;
        let rows = st.query_map(params![n as i64], ledger_row)?;
        let mut out: std::collections::BTreeMap<u32, Vec<LedgerRow>> = std::collections::BTreeMap::new();
        for r in rows {
            let r = r?;
            out.entry(r.account).or_default().push(r);
        }
        Ok(out)
    }

    /// Every account that has rows or journal lines: its balance by its rows against the sum
    /// of its lines (module notes).
    pub fn bank_check(&self) -> Result<Vec<BankCheck>, Error> {
        bank_check_in(&self.db)
    }

    /// Every journal line of kind `kind` written at or after `since` (seconds since 1970),
    /// oldest first: the transfers sent in the last day, for their limit after a restart
    /// (§26.61).
    pub fn bank_lines_since(&self, kind: &str, since: i64) -> Result<Vec<LedgerRow>, Error> {
        let mut st = self.db.prepare("SELECT op, at, account, delta, balance_after, kind, other, detail FROM bank_ledger WHERE kind = ?1 AND at >= ?2 ORDER BY id")?;
        let rows = st.query_map(params![kind, since], ledger_row)?;
        rows.collect()
    }

    /// The frozen accounts.
    pub fn bank_frozen(&self) -> Result<Vec<u32>, Error> {
        let mut st = self.db.prepare("SELECT account FROM bank_frozen ORDER BY account")?;
        let rows = st.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    /// Freeze `account` (`who` asked, `reason`), or thaw it; an audit line says so.
    pub fn set_frozen(&mut self, account: u32, frozen: bool, who: &str, reason: &str) -> Result<(), Error> {
        set_frozen_in(&self.db, account, frozen, who, reason)
    }

    /// Every kept character's public id and name.
    pub fn character_ids(&self) -> Result<Vec<(u32, String)>, Error> {
        let mut st = self.db.prepare("SELECT id, name FROM characters WHERE id IS NOT NULL ORDER BY id")?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// The last `n` audit entries, newest first: (kind, who, detail).
    pub fn recent_audit(&self, n: usize) -> Result<Vec<(String, String, String)>, Error> {
        let mut st = self.db.prepare("SELECT kind, who, detail FROM audit ORDER BY id DESC LIMIT ?1")?;
        let rows = st.query_map(params![n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }

    /// Run `ops` in one transaction, in order (a read sees the writes before it); each
    /// op's error is reported on its own and the others still go: each write is in a
    /// savepoint of its own, so one that fails keeps none of its steps. Readers and flushes
    /// are answered once the transaction is committed (or with the commit's error); a flush
    /// is answered with every write that failed since the flush before it, in this batch
    /// or an earlier one (but an operation answered on a reply of its own).
    pub fn apply(&mut self, ops: Vec<Op>) -> Vec<String> {
        let mut errors = Vec::new();
        let mut answers: Vec<(Sender<Loaded>, Loaded)> = Vec::new();
        // The failures whose asker is told on its own reply.
        let mut answered: Vec<String> = Vec::new();
        // Each with how many of `errors` were before it.
        let mut flushes: Vec<(Sender<Result<(), String>>, usize)> = Vec::new();
        let mut accounts: Vec<(Sender<AccountAnswer>, AccountAnswer)> = Vec::new();
        let mut commits: Vec<(Sender<CommitAnswer>, CommitAnswer)> = Vec::new();
        // `Op::ForgetOwners`, run after the commit.
        let mut forgets: Vec<Op> = Vec::new();
        let mut tx = match self.db.transaction() {
            Ok(tx) => tx,
            Err(e) => {
                errors.push(format!("a batch could not begin: {e}"));
                let failed = self.unflushed.iter().chain(&errors).cloned().collect::<Vec<_>>().join("; ");
                for op in ops {
                    match op {
                        Op::LoadCharacter { reply, .. } => drop(reply.send(Err(e.to_string()))),
                        Op::Flush(done) => drop(done.send(Err(failed.clone()))),
                        Op::Register { reply, .. } | Op::LogIn { reply, .. } => drop(reply.send(Err(format!("the database is not answering ({e})")))),
                        Op::Commit { reply: Some(reply), .. } => drop(reply.send(Err(format!("a batch could not begin: {e}")))),
                        Op::ForgetOwners { reply, .. } => drop(reply.send(Err(format!("a batch could not begin: {e}")))),
                        _ => {}
                    }
                }
                keep_unflushed(&mut self.unflushed, &errors);
                return errors;
            }
        };
        for op in ops {
            match op {
                Op::SaveCharacter { name, row } => {
                    if let Err(e) = alone(&mut tx, |tx| save_character_in(tx, &name, &row)) {
                        errors.push(format!("{name}'s character could not be kept: {e}"));
                    }
                }
                Op::SaveItems { owner_kind, owner, items } => {
                    if let Err(e) = alone(&mut tx, |tx| save_items_in(tx, &owner_kind, &owner, &items)) {
                        errors.push(format!("the items of {owner_kind} {owner} could not be kept: {e}"));
                    }
                }
                Op::ForgetItems { owner_kind, owner } => {
                    if let Err(e) = tx.execute("DELETE FROM items WHERE owner_kind = ?1 AND owner = ?2", params![owner_kind, owner]) {
                        errors.push(format!("the items of {owner_kind} {owner} could not be forgotten: {e}"));
                    }
                }
                Op::MoveItems { owner_kind, owner, rows, moved } => {
                    if let Err(e) = alone(&mut tx, |tx| move_items_in(tx, &owner_kind, &owner, &rows, &moved)) {
                        errors.push(format!("the move of items with {owner_kind} {owner} could not be kept: {e}"));
                    }
                }
                Op::SaveWorld { bytes, rev } => {
                    if let Err(e) = alone(&mut tx, |tx| save_world_in(tx, &bytes, rev)) {
                        errors.push(format!("a world snapshot of {} bytes (revision {rev}) could not be kept: {e}", bytes.len()));
                    }
                }
                Op::Fact(f) => {
                    if let Err(e) = alone(&mut tx, |tx| fact_in(tx, &f)) {
                        errors.push(format!("the world fact {} of {:#010X} could not be kept: {e}", f.kind, f.reference));
                    }
                }
                Op::Meta { key, value } => {
                    if let Err(e) = alone(&mut tx, |tx| set_meta_in(tx, &key, &value)) {
                        errors.push(format!("the store's {key} could not be kept: {e}"));
                    }
                }
                Op::Script { package, key, value } => {
                    if let Err(e) = alone(&mut tx, |tx| set_script_in(tx, &package, &key, value.as_deref())) {
                        errors.push(format!("script {package}'s {key} could not be kept: {e}"));
                    }
                }
                Op::AddAccount { name, hash, reply } => accounts.push((reply, add_account_in(&tx, &name, &hash).unwrap_or_else(|e| Err(format!("the account could not be made ({e})"))))),
                Op::Touch(name) => {
                    if let Err(e) = tx.execute("UPDATE accounts SET last_login = ?2 WHERE name = ?1", params![name, now()]) {
                        errors.push(format!("{name}'s log-in could not be noted: {e}"));
                    }
                }
                Op::Audit { kind, who, detail } => {
                    if let Err(e) = alone(&mut tx, |tx| audit_in(tx, &kind, &who, &detail)) {
                        errors.push(format!("the audit entry {kind} of {who} could not be kept: {e}"));
                    }
                }
                Op::SetLoose { put, gone, seeded } => {
                    if let Err(e) = alone(&mut tx, |tx| set_loose_in(tx, &put, &gone, seeded)) {
                        errors.push(format!("{} loose references could not be kept ({} gone): {e}", put.len(), gone.len()));
                    }
                }
                Op::SetPlaced { put, gone, seeded } => {
                    if let Err(e) = alone(&mut tx, |tx| set_placed_in(tx, &put, &gone, seeded)) {
                        errors.push(format!("{} placed containers could not be kept ({} gone): {e}", put.len(), gone.len()));
                    }
                }
                Op::ReserveRefs(next) => {
                    if let Err(e) = alone(&mut tx, |tx| reserve_refs_in(tx, next)) {
                        errors.push(format!("the run-time numbers below {next:#010X} could not be reserved: {e}"));
                    }
                }
                Op::BankFrozen { account, frozen, who, reason } => {
                    if let Err(e) = alone(&mut tx, |tx| set_frozen_in(tx, account, frozen, &who, &reason)) {
                        errors.push(format!("account {account} could not be {}: {e}", if frozen { "frozen" } else { "thawed" }));
                    }
                }
                Op::Property(p) => {
                    if let Err(e) = alone(&mut tx, |tx| property_in(tx, &p)) {
                        errors.push(format!("the property change {p:?} could not be kept: {e}"));
                    }
                }
                Op::Faction(f) => {
                    if let Err(e) = alone(&mut tx, |tx| faction_in(tx, &f)) {
                        errors.push(format!("the faction change {f:?} could not be kept: {e}"));
                    }
                }
                Op::Read(f) => f(&tx),
                Op::LoadCharacter { name, reply } => answers.push((reply, lookup_in(&tx, &name).map_err(|e| e.to_string()))),
                Op::Flush(done) => flushes.push((done, errors.len())),
                forget @ Op::ForgetOwners { .. } => forgets.push(forget),
                Op::Register { name, password, reply } => accounts.push((reply, register_in(&tx, &name, &password).unwrap_or_else(|e| Err(format!("the account could not be made ({e})"))))),
                Op::LogIn { name, password, reply } => accounts.push((reply, log_in_in(&tx, &name, &password).unwrap_or_else(|e| Err(format!("the log-in could not be checked ({e})"))))),
                Op::Commit { op, reply } => {
                    // A savepoint of its own: its failure keeps none of it, and nothing else.
                    let answer = match tx.savepoint() {
                        Ok(sp) => match commit_in(&sp, &op) {
                            Ok(c) => sp.commit().map(|()| c).map_err(|e| e.to_string()),
                            Err(e) => Err(e.to_string()),
                        },
                        Err(e) => Err(e.to_string()),
                    };
                    if let Err(e) = &answer {
                        // One whose asker is answered is no flush's news.
                        let told = if reply.is_some() { &mut answered } else { &mut errors };
                        told.push(format!("operation {} ({} of {}) could not be kept: {e}", op.op, op.kind, op.who));
                    }
                    if let Some(reply) = reply {
                        commits.push((reply, answer));
                    }
                }
            }
        }
        let committed = tx.commit();
        if let Err(e) = &committed {
            errors.push(format!("a batch could not be committed: {e}"));
        }
        for (reply, answer) in answers {
            let answer = match &committed {
                Ok(()) => answer,
                Err(e) => Err(e.to_string()),
            };
            let _ = reply.send(answer);
        }
        // A flush names what failed before it; a batch that was not committed failed whole.
        let mut told = 0;
        for (done, before) in flushes {
            let upto = if committed.is_ok() { before } else { errors.len() };
            let failed: Vec<String> = std::mem::take(&mut self.unflushed).into_iter().chain(errors[told.min(upto)..upto].iter().cloned()).collect();
            told = told.max(upto);
            let _ = done.send(if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) });
        }
        for (reply, answer) in accounts {
            let answer = match &committed {
                Ok(()) => answer,
                Err(e) => Err(format!("the database is not answering ({e})")),
            };
            let _ = reply.send(answer);
        }
        for (reply, answer) in commits {
            let answer = match &committed {
                Ok(()) => answer,
                Err(e) => Err(format!("the batch was not committed: {e}")),
            };
            let _ = reply.send(answer);
        }
        // The copies and deletes asked for, each after the batch's writes are committed.
        for forget in forgets {
            let Op::ForgetOwners { backup, owner_kind, owners, who, reply } = forget else { continue };
            let answer = self.forget_owners_after_backup(&backup, &owner_kind, &owners, &who).map_err(|e| e.to_string());
            if let Err(e) = &answer {
                errors.push(format!("the rows of {} {owner_kind}s were not deleted: {e}", owners.len()));
            }
            let _ = reply.send(answer);
        }
        keep_unflushed(&mut self.unflushed, &errors[told..]);
        errors.extend(answered);
        errors
    }
}

/// The failed writes no flush was told of yet, with `more`: the newest [`UNFLUSHED_MAX`].
fn keep_unflushed(unflushed: &mut Vec<String>, more: &[String]) {
    unflushed.extend(more.iter().cloned());
    let over = unflushed.len().saturating_sub(UNFLUSHED_MAX);
    unflushed.drain(..over);
}

/// One write of a batch in a savepoint of its own: when any step of it fails none of it is
/// kept (a character's row without its items, half of a container's rows), and the batch's
/// other writes stay.
fn alone<T>(tx: &mut rusqlite::Transaction, write: impl FnOnce(&Connection) -> Result<T, Error>) -> Result<T, Error> {
    let sp = tx.savepoint()?;
    let done = write(&sp)?;
    sp.commit()?;
    Ok(done)
}

fn save_character_in(db: &Connection, name: &str, row: &CharacterRow) -> Result<(), Error> {
    // A kept character keeps its public id; a new one takes the one reserved for it, or the
    // next.
    let id = match db.query_row("SELECT id FROM characters WHERE name = ?1", params![name], |r| r.get::<_, Option<u32>>(0)).optional()? {
        Some(Some(id)) => id,
        _ if row.id != 0 => row.id,
        _ => reserve_character_id_in(db)?,
    };
    db.execute(
        "INSERT INTO characters (name, state, created, updated, level, xp, account, rev, id) VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(name) DO UPDATE SET state = excluded.state, updated = excluded.updated, level = excluded.level, xp = excluded.xp, account = COALESCE(excluded.account, characters.account), rev = excluded.rev, id = excluded.id",
        params![name, row.state, now(), row.level, row.xp, row.account, row.rev, id],
    )?;
    save_items_in(db, OWNER_CHARACTER, name, &row.items)
}

/// An empty container keeps one row of form 0, so it is known as emptied rather than
/// never touched (its plugin contents would come back).
fn save_items_in(db: &Connection, owner_kind: &str, owner: &str, items: &[ItemRow]) -> Result<(), Error> {
    db.execute("DELETE FROM items WHERE owner_kind = ?1 AND owner = ?2", params![owner_kind, owner])?;
    let mut st = db.prepare_cached("INSERT INTO items (owner_kind, owner, form, count, condition, item_owner, equipped, mods, live) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?;
    if items.is_empty() && owner_kind != OWNER_CHARACTER {
        st.execute(params![owner_kind, owner, 0u32, 0i32, None::<f32>, None::<u32>, false, 0u8, false])?;
    }
    for i in items {
        st.execute(params![owner_kind, owner, i.form, i.count, i.condition, i.owner, i.equipped, i.mods, i.live])?;
    }
    Ok(())
}

fn move_items_in(db: &Connection, owner_kind: &str, owner: &str, rows: &[ItemRow], moved: &[(String, Vec<(u32, i32)>)]) -> Result<(), Error> {
    save_items_in(db, owner_kind, owner, rows)?;
    for (character, changes) in moved {
        let kept: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM characters WHERE name = ?1)", params![character], |r| r.get(0))?;
        if !kept {
            continue;
        }
        for &(form, n) in changes {
            if n > 0 {
                db.execute("INSERT INTO items (owner_kind, owner, form, count) VALUES (?1, ?2, ?3, ?4)", params![OWNER_CHARACTER, character, form, n])?;
                continue;
            }
            // Taken out of its stacks of that form, oldest first.
            let mut left = -n;
            let stacks: Vec<(i64, i32)> = {
                let mut st = db.prepare_cached("SELECT id, count FROM items WHERE owner_kind = ?1 AND owner = ?2 AND form = ?3 ORDER BY id")?;
                let rows = st.query_map(params![OWNER_CHARACTER, character, form], |r| Ok((r.get(0)?, r.get(1)?)))?;
                rows.collect::<Result<_, _>>()?
            };
            for (id, count) in stacks {
                if left <= 0 {
                    break;
                }
                if count <= left {
                    db.execute("DELETE FROM items WHERE id = ?1", params![id])?;
                    left -= count;
                } else {
                    db.execute("UPDATE items SET count = ?2 WHERE id = ?1", params![id, count - left])?;
                    left = 0;
                }
            }
            // It put in more than it is kept with: the move is not kept at all (its
            // caller's transaction or savepoint goes), rather than the container's side
            // and the other changes without this one (§26.192).
            if left > 0 {
                return Err(Error::InvalidParameterName(format!("{character} is kept with {} of form {form:#010X}, {left} short of the {} it put in", -n - left, -n)));
            }
        }
    }
    Ok(())
}

/// Make account `name` with a password hashed already (off the store's thread, §26.54),
/// unless its name is taken.
fn add_account_in(db: &Connection, name: &str, hash: &str) -> Result<AccountAnswer, Error> {
    let taken: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM accounts WHERE name = ?1)", params![name], |r| r.get(0))?;
    if taken {
        return Ok(Err("that name is taken".to_string()));
    }
    db.execute("INSERT INTO accounts (name, hash, created, last_login) VALUES (?1, ?2, ?3, ?3)", params![name, hash, now()])?;
    Ok(Ok(name.to_string()))
}

fn register_in(db: &Connection, name: &str, password: &str) -> Result<AccountAnswer, Error> {
    if let Err(why) = valid_name(name).and(valid_password(password)) {
        return Ok(Err(why.to_string()));
    }
    let taken: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM accounts WHERE name = ?1)", params![name], |r| r.get(0))?;
    if taken {
        return Ok(Err("that name is taken".to_string()));
    }
    let hash = match hash_password(password) {
        Ok(h) => h,
        Err(e) => return Ok(Err(format!("the password could not be kept ({e})"))),
    };
    db.execute("INSERT INTO accounts (name, hash, created, last_login) VALUES (?1, ?2, ?3, ?3)", params![name, hash, now()])?;
    Ok(Ok(name.to_string()))
}

fn log_in_in(db: &Connection, name: &str, password: &str) -> Result<AccountAnswer, Error> {
    let kept: Option<(String, String)> = db.query_row("SELECT name, hash FROM accounts WHERE name = ?1", params![name], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    // The same words for an unknown name and a wrong password: which it was is not told.
    let wrong = || Ok(Err("wrong name or password".to_string()));
    let Some((name, hash)) = kept else { return wrong() };
    if password.len() > PASSWORD_MAX || !password_matches(password, &hash) {
        return wrong();
    }
    db.execute("UPDATE accounts SET last_login = ?2 WHERE name = ?1", params![name, now()])?;
    Ok(Ok(name))
}

fn save_world_in(db: &Connection, bytes: &[u8], rev: i64) -> Result<(), Error> {
    db.execute("INSERT INTO world (at, bytes, rev) VALUES (?1, ?2, ?3)", params![now(), bytes, rev])?;
    db.execute("DELETE FROM world WHERE id NOT IN (SELECT id FROM world ORDER BY id DESC LIMIT ?1)", params![WORLD_KEPT])?;
    // The snapshot holds them now.
    db.execute("DELETE FROM facts WHERE rev <= ?1", params![rev])?;
    Ok(())
}

fn fact_in(db: &Connection, f: &FactRow) -> Result<(), Error> {
    db.execute("INSERT INTO facts (ref, kind, rev, at, detail) VALUES (?1, ?2, ?3, ?4, ?5)", params![f.reference, f.kind, f.rev, now(), f.detail])?;
    Ok(())
}

fn set_script_in(db: &Connection, package: &str, key: &str, value: Option<&str>) -> Result<(), Error> {
    match value {
        Some(v) => db.execute("INSERT OR REPLACE INTO script_kv (package, key, value, at) VALUES (?1, ?2, ?3, ?4)", params![package, key, v, now()])?,
        None => db.execute("DELETE FROM script_kv WHERE package = ?1 AND key = ?2", params![package, key])?,
    };
    Ok(())
}

fn set_meta_in(db: &Connection, key: &str, value: &str) -> Result<(), Error> {
    db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![key, value])?;
    Ok(())
}

/// The next character's public id, taken from the counter (schema 10): never given again.
fn reserve_character_id_in(db: &Connection) -> Result<u32, Error> {
    let kept: Option<u32> = db.query_row("SELECT value FROM meta WHERE key = ?1", params![META_NEXT_CHARACTER_ID], |r| r.get::<_, String>(0)).optional()?.and_then(|v| v.parse().ok());
    // No counter (it is made with schema 10; a file it was lost from): past every id kept.
    let next = match kept {
        Some(n) => n,
        None => db.query_row("SELECT COALESCE(MAX(id), 0) + 1 FROM characters", [], |r| r.get(0))?,
    }
    .max(1);
    let after = next.checked_add(1).ok_or_else(|| Error::InvalidParameterName("every character public id is given".into()))?;
    db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![META_NEXT_CHARACTER_ID, after.to_string()])?;
    Ok(next)
}

/// [`Op::LoadCharacter`]: the character kept, or a public id reserved for a new one.
fn lookup_in(db: &Connection, name: &str) -> Result<Lookup, Error> {
    match load_character_in(db, name)? {
        Some(row) => Ok(Lookup { id: row.id, row: Some(row) }),
        None => Ok(Lookup { row: None, id: reserve_character_id_in(db)? }),
    }
}

fn load_character_in(db: &Connection, name: &str) -> Result<Option<CharacterRow>, Error> {
    let Some((state, level, xp, account, rev, id)) = db.query_row("SELECT state, level, xp, account, rev, id FROM characters WHERE name = ?1", params![name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, Option<u32>>(5)?))).optional()? else {
        return Ok(None);
    };
    let mut st = db.prepare_cached("SELECT form, count, condition, item_owner, equipped, mods, live FROM items WHERE owner_kind = ?1 AND owner = ?2 ORDER BY id")?;
    let items = st
        .query_map(params![OWNER_CHARACTER, name], |r| Ok(ItemRow { form: r.get(0)?, count: r.get(1)?, condition: r.get(2)?, owner: r.get(3)?, equipped: r.get(4)?, mods: r.get(5)?, live: r.get(6)? }))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(CharacterRow { state, level, xp, items, account, rev, id: id.unwrap_or(0) }))
}

fn commit_in(db: &Connection, op: &Operation) -> Result<Committed, Error> {
    let new = db.execute("INSERT OR IGNORE INTO operations (op, at, kind, who, detail) VALUES (?1, ?2, ?3, ?4, ?5)", params![op.op, now(), op.kind, op.who, op.detail])? > 0;
    for (owner, rows) in &op.containers {
        save_items_in(db, OWNER_CONTAINER, owner, rows)?;
    }
    for (name, rows) in &op.characters {
        let kept: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM characters WHERE name = ?1)", params![name], |r| r.get(0))?;
        if kept {
            save_items_in(db, OWNER_CHARACTER, name, rows)?;
        }
    }
    set_loose_in(db, &op.loose, &op.loose_gone, false)?;
    put_placed_in(db, &op.placed)?;
    for (account, rows) in &op.banks {
        save_items_in(db, OWNER_BANK, &account.to_string(), rows)?;
    }
    for (owner, rows) in &op.vaults {
        save_items_in(db, OWNER_VAULT, owner, rows)?;
    }
    if new {
        let mut st = db.prepare_cached("INSERT INTO bank_ledger (op, at, account, delta, balance_after, kind, other, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)")?;
        for l in &op.ledger {
            st.execute(params![op.op, now(), l.account, l.delta, l.balance_after, l.kind, l.other, l.detail])?;
        }
    }
    for id in &op.stakes_gone {
        db.execute("DELETE FROM stakes WHERE id = ?1", params![id])?;
    }
    let mut st = db.prepare_cached("INSERT OR REPLACE INTO stakes (id, character, form, count, detail, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")?;
    for s in &op.stakes {
        st.execute(params![s.id, s.character, s.form, s.count, s.detail, now()])?;
    }
    for (package, key, value) in &op.scripts {
        set_script_in(db, package, key, value.as_deref())?;
    }
    if new {
        audit_in(db, &op.kind, &op.who, &op.detail)?;
    }
    Ok(if new { Committed::Saved } else { Committed::Again })
}

fn ledger_row(r: &rusqlite::Row) -> rusqlite::Result<LedgerRow> {
    Ok(LedgerRow { op: r.get(0)?, at: r.get(1)?, account: r.get(2)?, delta: r.get(3)?, balance_after: r.get(4)?, kind: r.get(5)?, other: r.get(6)?, detail: r.get(7)? })
}

/// [`Store::banks`] on any connection.
pub fn banks_in(db: &Connection) -> Result<Vec<(u32, Vec<ItemRow>)>, Error> {
    let mut st = db.prepare("SELECT owner, form, count, condition, item_owner, equipped, mods, live FROM items WHERE owner_kind = ?1 AND form != 0 ORDER BY owner, id")?;
    let rows = st.query_map(params![OWNER_BANK], |r| Ok((r.get::<_, String>(0)?, ItemRow { form: r.get(1)?, count: r.get(2)?, condition: r.get(3)?, owner: r.get(4)?, equipped: r.get(5)?, mods: r.get(6)?, live: r.get(7)? })))?;
    let mut out: Vec<(u32, Vec<ItemRow>)> = Vec::new();
    for row in rows {
        let (owner, item) = row?;
        let Ok(account) = owner.parse::<u32>() else { continue };
        match out.last_mut() {
            Some((a, items)) if *a == account => items.push(item),
            _ => out.push((account, vec![item])),
        }
    }
    Ok(out)
}

/// [`Store::bank_ledger`] on any connection (a read on the store's thread, [`StoreThread::read`]).
pub fn bank_ledger_in(db: &Connection, account: u32, n: usize) -> Result<Vec<LedgerRow>, Error> {
    let mut st = db.prepare_cached("SELECT op, at, account, delta, balance_after, kind, other, detail FROM bank_ledger WHERE account = ?1 ORDER BY id DESC LIMIT ?2")?;
    let rows = st.query_map(params![account, n as i64], ledger_row)?;
    rows.collect()
}

/// [`Store::bank_check`] on any connection.
pub fn bank_check_in(db: &Connection) -> Result<Vec<BankCheck>, Error> {
    let mut st = db.prepare(
        "SELECT a, COALESCE((SELECT SUM(count) FROM items WHERE owner_kind = ?1 AND owner = CAST(a AS TEXT) AND form = ?2), 0), COALESCE((SELECT SUM(delta) FROM bank_ledger WHERE account = a), 0), (SELECT COUNT(*) FROM bank_ledger WHERE account = a)
         FROM (SELECT CAST(owner AS INTEGER) AS a FROM items WHERE owner_kind = ?1 UNION SELECT account FROM bank_ledger) ORDER BY a",
    )?;
    let rows = st.query_map(params![OWNER_BANK, BANK_CAPS], |r| Ok(BankCheck { account: r.get(0)?, balance: r.get(1)?, ledger: r.get(2)?, lines: r.get(3)? }))?;
    rows.collect()
}

fn set_frozen_in(db: &Connection, account: u32, frozen: bool, who: &str, reason: &str) -> Result<(), Error> {
    if frozen {
        db.execute("INSERT OR REPLACE INTO bank_frozen (account, at, who, reason) VALUES (?1, ?2, ?3, ?4)", params![account, now(), who, reason])?;
    } else {
        db.execute("DELETE FROM bank_frozen WHERE account = ?1", params![account])?;
    }
    audit_in(db, if frozen { "bank freeze" } else { "bank unfreeze" }, who, &format!("account {account}: {reason}"))
}

fn put_loose_in(db: &Connection, put: &[LooseRow]) -> Result<(), Error> {
    let mut st = db.prepare_cached(
        "INSERT OR REPLACE INTO loose (ref, lies, form, count, condition, mods, cell, x, y, z, rx, ry, rz, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
    )?;
    for l in put {
        st.execute(params![l.reference, l.lies, l.form, l.count, l.condition, l.mods, l.cell, l.pos[0], l.pos[1], l.pos[2], l.rot[0], l.rot[1], l.rot[2], now()])?;
    }
    Ok(())
}

/// The first run-time reference's number (as the engine numbers them).
pub const RUN_TIME_REFS: u32 = 0xFF00_0000;

fn put_placed_in(db: &Connection, put: &[PlacedRow]) -> Result<(), Error> {
    let mut st = db.prepare_cached("INSERT OR REPLACE INTO placed (ref, form, cell, x, y, z, rx, ry, rz, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)")?;
    for p in put {
        st.execute(params![p.reference, p.form, p.cell, p.pos[0], p.pos[1], p.pos[2], p.rot[0], p.rot[1], p.rot[2], now()])?;
    }
    Ok(())
}

fn set_placed_in(db: &Connection, put: &[(PlacedRow, Option<Vec<ItemRow>>)], gone: &[u32], seeded: bool) -> Result<(), Error> {
    for r in gone {
        db.execute("DELETE FROM placed WHERE ref = ?1", params![r])?;
        db.execute("DELETE FROM items WHERE owner_kind = ?1 AND owner = ?2", params![OWNER_CONTAINER, container_owner(*r)])?;
    }
    for (p, items) in put {
        put_placed_in(db, std::slice::from_ref(p))?;
        if let Some(items) = items {
            save_items_in(db, OWNER_CONTAINER, &container_owner(p.reference), items)?;
        }
    }
    if seeded {
        db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')", params![META_PLACED_SEEDED])?;
    }
    Ok(())
}

fn reserve_refs_in(db: &Connection, next: u32) -> Result<(), Error> {
    let mark: u32 = db.query_row("SELECT value FROM meta WHERE key = ?1", params![META_NEXT_REF], |r| r.get::<_, String>(0)).optional()?.and_then(|v| v.parse().ok()).unwrap_or(0);
    if next > mark {
        db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", params![META_NEXT_REF, next.to_string()])?;
    }
    Ok(())
}

fn set_loose_in(db: &Connection, put: &[LooseRow], gone: &[u32], seeded: bool) -> Result<(), Error> {
    for r in gone {
        db.execute("DELETE FROM loose WHERE ref = ?1", params![r])?;
    }
    put_loose_in(db, put)?;
    if seeded {
        db.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')", params![META_LOOSE_SEEDED])?;
    }
    Ok(())
}

fn audit_in(db: &Connection, kind: &str, who: &str, detail: &str) -> Result<(), Error> {
    db.execute("INSERT INTO audit (at, kind, who, detail) VALUES (?1, ?2, ?3, ?4)", params![now(), kind, who, detail])?;
    Ok(())
}

/// What [`StoreThread`] is asked to do.
pub enum Op {
    SaveCharacter { name: String, row: CharacterRow },
    /// [`Store::save_items`].
    SaveItems { owner_kind: String, owner: String, items: Vec<ItemRow> },
    /// No rows kept for `owner` of `owner_kind` any more (not even an emptied one's): a
    /// container the world made anew (online-server.md §26.28).
    ForgetItems { owner_kind: String, owner: String },
    /// [`Store::save_world`].
    SaveWorld { bytes: Vec<u8>, rev: i64 },
    /// [`Store::fact`].
    Fact(FactRow),
    /// [`Store::set_meta`].
    Meta { key: String, value: String },
    /// [`Store::set_script`].
    Script { package: String, key: String, value: Option<String> },
    /// An account whose password was hashed off this thread ([`StoreThread::register`]):
    /// made unless its name is taken, answered once committed.
    AddAccount { name: String, hash: String, reply: Sender<AccountAnswer> },
    /// A log-in checked off this thread: its time noted.
    Touch(String),
    /// [`Store::move_items`].
    MoveItems { owner_kind: String, owner: String, rows: Vec<ItemRow>, moved: Vec<(String, Vec<(u32, i32)>)> },
    Audit { kind: String, who: String, detail: String },
    /// Answered on `reply` once its batch is committed.
    LoadCharacter { name: String, reply: Sender<Loaded> },
    /// Answered once everything queued before it is committed.
    /// with the writes that failed since the flush before it (none: `Ok`).
    Flush(Sender<Result<(), String>>),
    /// [`Store::register`] and [`Store::log_in`], answered on `reply` once committed.
    Register { name: String, password: String, reply: Sender<AccountAnswer> },
    LogIn { name: String, password: String, reply: Sender<AccountAnswer> },
    /// [`Store::commit`], answered on `reply` (if any) once its batch is committed.
    Commit { op: Box<Operation>, reply: Option<Sender<CommitAnswer>> },
    /// [`Store::set_loose`].
    SetLoose { put: Vec<LooseRow>, gone: Vec<u32>, seeded: bool },
    /// [`Store::set_placed`].
    SetPlaced { put: Vec<(PlacedRow, Option<Vec<ItemRow>>)>, gone: Vec<u32>, seeded: bool },
    /// [`Store::reserve_refs`].
    ReserveRefs(u32),
    /// [`Store::set_frozen`].
    BankFrozen { account: u32, frozen: bool, who: String, reason: String },
    /// [`Store::property`].
    Property(PropertyOp),
    /// [`Store::faction`].
    Faction(FactionOp),
    /// A read on the store's connection, after the ops queued before it ([`StoreThread::read`]).
    Read(Box<dyn FnOnce(&Connection) + Send>),
    /// [`Store::forget_owners_after_backup`], once the ops before it are committed (the copy
    /// is made outside any transaction); answered on `reply` with the rows deleted.
    ForgetOwners { backup: std::path::PathBuf, owner_kind: String, owners: Vec<String>, who: String, reply: Sender<Result<usize, String>> },
}

/// The most ops one batch takes [design: a frame's worth for 150 players, §16.1].
pub const BATCH_MAX: usize = 1024;

/// A [`Store`] on a thread of its own (module notes). Dropping it commits what is queued
/// and ends the thread.
pub struct StoreThread {
    ops: Option<Sender<Op>>,
    errors: Mutex<Receiver<String>>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The account checks' queue (§26.54): Argon2 runs on [`AUTH_THREADS`] threads of their
    /// own, each reading the file on its own connection, so a log-in never holds a batch of
    /// writes back, nor a batch a log-in. None for a store in memory (its thread checks).
    auth: Option<Sender<Auth>>,
    auth_threads: Vec<std::thread::JoinHandle<()>>,
}

/// The threads that check passwords (§26.54) [design: two log-ins at once; Argon2's
/// default takes some tens of milliseconds each].
pub const AUTH_THREADS: usize = 2;

/// An account check for the auth threads.
enum Auth {
    Register { name: String, password: String, reply: Sender<AccountAnswer> },
    LogIn { name: String, password: String, reply: Sender<AccountAnswer> },
}

/// One auth thread: checks off the store's thread, writes through it.
fn auth_thread(path: std::path::PathBuf, jobs: std::sync::Arc<Mutex<Receiver<Auth>>>, ops: Sender<Op>) {
    let db = Connection::open_with_flags(&path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok();
    loop {
        let job = match jobs.lock() {
            Ok(rx) => rx.recv(),
            Err(_) => return,
        };
        let Ok(job) = job else { return };
        // No connection of its own: the store's thread checks, as before.
        let Some(db) = db.as_ref() else {
            let _ = ops.send(match job {
                Auth::Register { name, password, reply } => Op::Register { name, password, reply },
                Auth::LogIn { name, password, reply } => Op::LogIn { name, password, reply },
            });
            continue;
        };
        match job {
            Auth::Register { name, password, reply } => {
                if let Err(why) = valid_name(&name).and(valid_password(&password)) {
                    let _ = reply.send(Err(why.to_string()));
                    continue;
                }
                match db.query_row("SELECT EXISTS (SELECT 1 FROM accounts WHERE name = ?1)", params![name], |r| r.get::<_, bool>(0)) {
                    Ok(true) => {
                        let _ = reply.send(Err("that name is taken".to_string()));
                        continue;
                    }
                    Ok(false) => {}
                    Err(e) => {
                        let _ = reply.send(Err(format!("the account could not be made ({e})")));
                        continue;
                    }
                }
                match hash_password(&password) {
                    // Made on the store's thread (the name checked again there), answered once
                    // committed.
                    Ok(hash) => drop(ops.send(Op::AddAccount { name, hash, reply })),
                    Err(e) => drop(reply.send(Err(format!("the password could not be kept ({e})")))),
                }
            }
            Auth::LogIn { name, password, reply } => {
                let kept: Result<Option<(String, String)>, Error> = db.query_row("SELECT name, hash FROM accounts WHERE name = ?1", params![name], |r| Ok((r.get(0)?, r.get(1)?))).optional();
                let answer = match kept {
                    Err(e) => Err(format!("the log-in could not be checked ({e})")),
                    // The same words for an unknown name and a wrong password.
                    Ok(None) => Err("wrong name or password".to_string()),
                    Ok(Some((name, hash))) => {
                        if password.len() <= PASSWORD_MAX && password_matches(&password, &hash) {
                            let _ = ops.send(Op::Touch(name.clone()));
                            Ok(name)
                        } else {
                            Err("wrong name or password".to_string())
                        }
                    }
                };
                let _ = reply.send(answer);
            }
        }
    }
}

impl StoreThread {
    pub fn spawn(mut store: Store) -> StoreThread {
        let (ops, queue) = channel::<Op>();
        let path = store.path.clone();
        let (report, errors) = channel::<String>();
        let thread = std::thread::Builder::new()
            .name("nvf-store".into())
            .spawn(move || {
                while let Ok(first) = queue.recv() {
                    let mut batch = vec![first];
                    while batch.len() < BATCH_MAX {
                        match queue.try_recv() {
                            Ok(op) => batch.push(op),
                            Err(_) => break,
                        }
                    }
                    for e in store.apply(batch) {
                        let _ = report.send(e);
                    }
                }
            })
            .ok();
        let (mut auth, mut auth_threads) = (None, Vec::new());
        if let Some(path) = path {
            let (jobs_tx, jobs) = channel::<Auth>();
            let jobs = std::sync::Arc::new(Mutex::new(jobs));
            for i in 0..AUTH_THREADS {
                let (path, jobs, ops) = (path.clone(), jobs.clone(), ops.clone());
                if let Ok(t) = std::thread::Builder::new().name(format!("nvf-auth-{i}")).spawn(move || auth_thread(path, jobs, ops)) {
                    auth_threads.push(t);
                }
            }
            if !auth_threads.is_empty() {
                auth = Some(jobs_tx);
            }
        }
        StoreThread { ops: Some(ops), errors: Mutex::new(errors), thread, auth, auth_threads }
    }

    fn send(&self, op: Op) {
        if let Some(ops) = &self.ops {
            let _ = ops.send(op);
        }
    }

    pub fn save_character(&self, name: &str, row: CharacterRow) {
        self.send(Op::SaveCharacter { name: name.to_string(), row });
    }

    pub fn save_items(&self, owner_kind: &str, owner: &str, items: Vec<ItemRow>) {
        self.send(Op::SaveItems { owner_kind: owner_kind.to_string(), owner: owner.to_string(), items });
    }

    /// [`Op::ForgetItems`].
    pub fn forget_items(&self, owner_kind: &str, owner: &str) {
        self.send(Op::ForgetItems { owner_kind: owner_kind.to_string(), owner: owner.to_string() });
    }

    pub fn move_items(&self, owner_kind: &str, owner: &str, rows: Vec<ItemRow>, moved: Vec<(String, Vec<(u32, i32)>)>) {
        self.send(Op::MoveItems { owner_kind: owner_kind.to_string(), owner: owner.to_string(), rows, moved });
    }

    /// [`Store::save_world`].
    pub fn save_world(&self, bytes: Vec<u8>, rev: i64) {
        self.send(Op::SaveWorld { bytes, rev });
    }

    /// [`Store::fact`].
    pub fn fact(&self, f: FactRow) {
        self.send(Op::Fact(f));
    }

    /// [`Store::set_meta`].
    pub fn set_meta(&self, key: &str, value: String) {
        self.send(Op::Meta { key: key.to_string(), value });
    }

    /// [`Store::set_script`], queued.
    pub fn set_script(&self, package: &str, key: &str, value: Option<String>) {
        self.send(Op::Script { package: package.to_string(), key: key.to_string(), value });
    }

    pub fn audit(&self, kind: &str, who: &str, detail: &str) {
        self.send(Op::Audit { kind: kind.to_string(), who: who.to_string(), detail: detail.to_string() });
    }

    /// Character `name`, answered on the receiver once read (after every write queued
    /// before it).
    pub fn load_character(&self, name: &str) -> Receiver<Loaded> {
        let (reply, answer) = channel();
        self.send(Op::LoadCharacter { name: name.to_string(), reply });
        answer
    }

    /// Register account `name`, answered on the receiver: the hash is made on an auth
    /// thread, the account on the store's thread (answered once committed).
    pub fn register(&self, name: &str, password: &str) -> Receiver<AccountAnswer> {
        let (reply, answer) = channel();
        match &self.auth {
            Some(auth) => {
                if let Err(std::sync::mpsc::SendError(Auth::Register { name, password, reply } | Auth::LogIn { name, password, reply })) = auth.send(Auth::Register { name: name.to_string(), password: password.to_string(), reply }) {
                    self.send(Op::Register { name, password, reply });
                }
            }
            None => self.send(Op::Register { name: name.to_string(), password: password.to_string(), reply }),
        }
        answer
    }

    /// Log in to account `name`, answered on the receiver (checked on an auth thread).
    pub fn log_in(&self, name: &str, password: &str) -> Receiver<AccountAnswer> {
        let (reply, answer) = channel();
        match &self.auth {
            Some(auth) => {
                if let Err(std::sync::mpsc::SendError(Auth::Register { name, password, reply } | Auth::LogIn { name, password, reply })) = auth.send(Auth::LogIn { name: name.to_string(), password: password.to_string(), reply }) {
                    self.send(Op::LogIn { name, password, reply });
                }
            }
            None => self.send(Op::LogIn { name: name.to_string(), password: password.to_string(), reply }),
        }
        answer
    }

    /// Keep operation `op` ([`Store::commit`]): answered on the receiver once its batch is
    /// committed, or with why it was not kept.
    pub fn commit(&self, op: Operation) -> Receiver<CommitAnswer> {
        let (reply, answer) = channel();
        self.send(Op::Commit { op: Box::new(op), reply: Some(reply) });
        answer
    }

    /// [`Op::SetLoose`].
    pub fn set_loose(&self, put: Vec<LooseRow>, gone: Vec<u32>, seeded: bool) {
        self.send(Op::SetLoose { put, gone, seeded });
    }

    /// [`Op::SetPlaced`].
    pub fn set_placed(&self, put: Vec<(PlacedRow, Option<Vec<ItemRow>>)>, gone: Vec<u32>, seeded: bool) {
        self.send(Op::SetPlaced { put, gone, seeded });
    }

    /// [`Op::ReserveRefs`].
    /// [`Store::set_frozen`], on the thread.
    pub fn set_frozen(&self, account: u32, frozen: bool, who: &str, reason: &str) {
        self.send(Op::BankFrozen { account, frozen, who: who.to_string(), reason: reason.to_string() });
    }

    /// [`Store::property`], on the thread.
    pub fn property(&self, op: PropertyOp) {
        self.send(Op::Property(op));
    }

    /// [`Store::faction`], on the thread.
    pub fn faction(&self, op: FactionOp) {
        self.send(Op::Faction(op));
    }

    /// Run `f` on the store's connection after everything queued before it (a read: what
    /// it sees includes those writes). Its answer is `f`'s to send.
    pub fn read(&self, f: impl FnOnce(&Connection) + Send + 'static) {
        self.send(Op::Read(Box::new(f)));
    }

    pub fn reserve_refs(&self, next: u32) {
        self.send(Op::ReserveRefs(next));
    }

    /// [`Op::ForgetOwners`]: answered on the receiver with the rows deleted.
    pub fn forget_owners_after_backup(&self, backup: std::path::PathBuf, owner_kind: &str, owners: Vec<String>, who: &str) -> Receiver<Result<usize, String>> {
        let (reply, answer) = channel();
        self.send(Op::ForgetOwners { backup, owner_kind: owner_kind.to_string(), owners, who: who.to_string(), reply });
        answer
    }

    /// Wait until everything queued so far is committed. An error when any write since the
    /// flush before this one was not kept (it names them), the batch was not committed, or
    /// the database's thread is gone: what was queued may not be in the file.
    pub fn flush(&self) -> Result<(), String> {
        let (done, wait) = channel();
        self.send(Op::Flush(done));
        wait.recv().unwrap_or_else(|_| Err("the database's thread is gone".to_string()))
    }

    /// The errors the thread met since last asked.
    pub fn errors(&self) -> Vec<String> {
        self.errors.lock().map(|r| r.try_iter().collect()).unwrap_or_default()
    }
}

impl Drop for StoreThread {
    fn drop(&mut self) {
        // The auth threads first: what they send the store goes before it ends.
        self.auth = None;
        for t in self.auth_threads.drain(..) {
            let _ = t.join();
        }
        self.ops = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A copy before a schema change is named by its day.
    #[test]
    fn a_backup_is_named_by_its_day() {
        assert_eq!(backup_name(Path::new("home/server.sqlite3"), 0), Path::new("home/server.sqlite3.bak-1970-01-01"));
        // 2026-12-01 12:00 UTC.
        assert_eq!(backup_name(Path::new("server.sqlite3"), 1_796_126_400), Path::new("server.sqlite3.bak-2026-12-01"));
    }

    /// Rows of owners named go only after a copy of the whole database is made, and not at
    /// all when a file is where the copy would go; other owners' rows stay.
    #[test]
    fn owners_rows_go_only_after_a_copy() {
        let dir = std::env::temp_dir().join(format!("nvf-store-forget-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.sqlite3");
        let row = |form| ItemRow { form, count: 2, ..ItemRow::default() };
        let mut s = Store::open(&path).unwrap();
        s.save_items(OWNER_CONTAINER, "0xFF000008", &[row(15)]).unwrap();
        s.save_items(OWNER_CONTAINER, "0xFF000009", &[row(16), row(17)]).unwrap();
        s.save_items(OWNER_CONTAINER, "0x0001234A", &[row(18)]).unwrap();
        let bak = dir.join("server.sqlite3.bak-orphans");
        let owners = vec!["0xFF000008".to_string(), "0xFF000009".to_string()];
        assert_eq!(s.forget_owners_after_backup(&bak, OWNER_CONTAINER, &owners, "test").unwrap(), 3);
        assert!(s.items_of(OWNER_CONTAINER, "0xFF000009").unwrap().is_empty());
        assert_eq!(s.items_of(OWNER_CONTAINER, "0x0001234A").unwrap().len(), 1);
        // The copy holds them still.
        let copy = Store::open(&bak).unwrap();
        assert_eq!(copy.items_of(OWNER_CONTAINER, "0xFF000009").unwrap().len(), 2);
        drop(copy);
        // A copy there already: nothing deleted.
        s.save_items(OWNER_CONTAINER, "0xFF000008", &[row(15)]).unwrap();
        assert!(s.forget_owners_after_backup(&bak, OWNER_CONTAINER, &owners, "test").is_err());
        assert_eq!(s.items_of(OWNER_CONTAINER, "0xFF000008").unwrap().len(), 1);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A save of container 1 as a build before stage 9 wrote it (a server's world snapshot).
    fn old_world(player: &str) -> Vec<u8> {
        let head = format!(
            r#"{{"format":"nvf.save.header/1","kind":"manual","nvforever_version":"0","saved_unix":0,"play_seconds":0.0,"game_year":0,"game_month":0,"game_day":0,"game_hour":0.0,"player_name":"","level":1,"location":"","place":{{"world":null,"interior":null,"feet":[0.0,0.0,0.0],"heading_deg":0.0,"pitch_deg":0.0}},"plugins":[],"coop":[{{"slot":2,"name":"{player}","level":4}}]}}"#
        );
        let body = r#"{"format":"nvf.save.body/1","game":{"refs":[1,2,3]},"engine":{"format":"nvf.engine.state/1","extra":{}}}"#;
        let mut b = b"NVFSAVE\0".to_vec();
        b.extend_from_slice(&1u32.to_le_bytes());
        for part in [head.as_bytes(), b"", body.as_bytes()] {
            b.extend_from_slice(&(part.len() as u32).to_le_bytes());
            b.extend_from_slice(part);
        }
        b
    }

    /// Schema 10 → 11 (online stage 9): the world's snapshots converted to container 2 with
    /// their players kept, one that cannot be converted dropped alone; characters, items and
    /// accounts as they were.
    #[test]
    fn schema_11_converts_the_world_snapshots() {
        let dir = std::env::temp_dir().join(format!("nvf-store-s11-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.sqlite3");
        {
            let db = Connection::open(&path).unwrap();
            for step in &MIGRATIONS[..RENAME_STEP] {
                db.execute_batch(step).unwrap();
            }
            db.pragma_update(None, "user_version", RENAME_STEP as i64).unwrap();
            db.execute("INSERT INTO world (at, bytes, rev) VALUES (1, ?1, 3)", [old_world("Boone")]).unwrap();
            db.execute("INSERT INTO world (at, bytes, rev) VALUES (2, ?1, 4)", [b"NVFSAVE\0\x01\0\0\0broken".to_vec()]).unwrap();
            db.execute("INSERT INTO accounts (name, hash, created) VALUES ('ana', 'h', 1)", []).unwrap();
            db.execute("INSERT INTO characters (name, state, created, updated, account, id) VALUES ('Ana', X'7B7D', 1, 1, 'ana', 1)", []).unwrap();
            db.execute("INSERT INTO items (owner_kind, owner, form, count) VALUES ('character', 'Ana', 15, 3)", []).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap() as usize, MIGRATIONS.len());
        assert_eq!(s.opened_notes().len(), 2, "{:?}", s.opened_notes());
        assert!(s.opened_notes()[1].contains("dropped"));
        let world = s.newest_world().unwrap().unwrap();
        let f = fnv_save::decode(std::path::Path::new("w"), &world, true).unwrap();
        assert_eq!(f.header.online[0].name, "Boone");
        assert_eq!(s.newest_world_rev().unwrap(), Some(3));
        assert_eq!(s.characters().unwrap(), ["Ana"]);
        assert_eq!(s.db.query_row("SELECT COUNT(*) FROM items", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        assert_eq!(s.db.query_row("SELECT COUNT(*) FROM accounts", [], |r| r.get::<_, i64>(0)).unwrap(), 1);
        drop(s);
        // Opened again: nothing more to do.
        assert!(Store::open(&path).unwrap().opened_notes().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A database of an older schema is copied beside it before it changes; a new one is not.
    #[test]
    fn an_older_database_is_copied_before_it_changes() {
        let dir = std::env::temp_dir().join(format!("nvf-store-bak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.sqlite3");
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(MIGRATIONS[0]).unwrap();
            db.pragma_update(None, "user_version", 1).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap() as usize, MIGRATIONS.len());
        drop(s);
        let baks: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().contains(".bak-")).collect();
        assert_eq!(baks.len(), 1);
        // A second schema change the same day gets a copy of its own; the first is kept.
        let first = std::fs::read(baks[0].path()).unwrap();
        {
            let db = Connection::open(&path).unwrap();
            db.pragma_update(None, "user_version", MIGRATIONS.len() as i64 - 1).unwrap();
        }
        drop(Store::open(&path).unwrap());
        let mut baks: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains(".bak-") && !n.ends_with("-wal") && !n.ends_with("-shm")).collect();
        baks.sort();
        assert_eq!(baks.len(), 2, "{baks:?}");
        assert!(baks[1].ends_with("-2"), "{baks:?}");
        assert_eq!(std::fs::read(dir.join(&baks[0])).unwrap(), first, "the first copy is untouched");
        let fresh = dir.join("fresh.sqlite3");
        drop(Store::open(&fresh).unwrap());
        assert!(!std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().starts_with("fresh.sqlite3.bak")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn row(state: &[u8], items: Vec<ItemRow>) -> CharacterRow {
        CharacterRow { state: state.to_vec(), level: 3, xp: 450.0, items, account: None, rev: CHARACTER_REV, id: 0 }
    }

    fn temp(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nvf-store-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_character_is_kept_by_name_ignoring_case_and_replaced_with_its_items() {
        let mut s = Store::in_memory().unwrap();
        assert_eq!(s.version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(s.load_character("Courier").unwrap(), None);
        let pistol = ItemRow { form: 0x0000_0E3D, count: 1, condition: Some(0.5), owner: None, equipped: true, mods: 3, live: false };
        let caps = ItemRow { form: 0x0000_000F, count: 120, ..Default::default() };
        s.save_character("Courier", &row(b"one", vec![pistol.clone(), caps.clone()])).unwrap();
        assert_eq!(s.load_character("courier").unwrap(), Some(CharacterRow { id: 1, ..row(b"one", vec![pistol, caps.clone()]) }));
        s.save_character("COURIER", &row(b"two", vec![caps.clone()])).unwrap();
        assert_eq!(s.load_character("Courier").unwrap(), Some(CharacterRow { id: 1, ..row(b"two", vec![caps]) }));
        assert_eq!(s.characters().unwrap(), vec!["Courier".to_string()]);
    }

    #[test]
    fn a_file_survives_reopening_and_keeps_its_schema() {
        let dir = temp("reopen");
        let path = dir.join("server.sqlite3");
        {
            let mut s = Store::open(&path).unwrap();
            s.save_character("Benny", &row(b"checkered", vec![ItemRow { form: 0x0015_9E04, count: 1, ..Default::default() }])).unwrap();
            s.audit("join", "Benny", "from 127.0.0.1").unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.load_character("benny").unwrap().map(|r| (r.state, r.items.len())), Some((b"checkered".to_vec(), 1)));
        assert_eq!(s.recent_audit(5).unwrap(), vec![("join".to_string(), "Benny".to_string(), "from 127.0.0.1".to_string())]);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_version_1_file_is_brought_up_keeping_its_characters() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(MIGRATIONS[0]).unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();
        db.execute("INSERT INTO characters (name, state, created, updated) VALUES ('Benny', x'01', 0, 0)", []).unwrap();
        let s = Store::with(db).unwrap();
        assert_eq!(s.version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(s.load_character("Benny").unwrap(), Some(CharacterRow { state: vec![1], level: 0, xp: 0.0, items: Vec::new(), account: None, rev: 0, id: 1 }));
    }

    #[test]
    fn a_containers_items_are_kept_by_owner_and_an_emptied_one_is_known() {
        let mut s = Store::in_memory().unwrap();
        let caps = ItemRow { form: 0x0F, count: 30, ..Default::default() };
        s.save_items(OWNER_CONTAINER, "0x00104C40", std::slice::from_ref(&caps)).unwrap();
        s.save_items(OWNER_CONTAINER, "0x00104C41", &[]).unwrap();
        s.save_character("Benny", &row(b"x", vec![ItemRow { form: 0x0E3D, count: 1, ..Default::default() }])).unwrap();
        let kept = s.items_of_kind(OWNER_CONTAINER).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(kept[0], ("0x00104C40".to_string(), vec![caps]));
        assert_eq!(kept[1].1, vec![ItemRow::default()], "an emptied container keeps one empty row");
        // The character's items are not a container's.
        assert_eq!(s.load_character("Benny").unwrap().unwrap().items.len(), 1);
    }

    #[test]
    fn a_move_keeps_the_container_and_the_character_together() {
        let mut s = Store::in_memory().unwrap();
        let caps = |n| ItemRow { form: 0x0F, count: n, ..Default::default() };
        s.save_character("Benny", &row(b"x", vec![caps(10), caps(5)])).unwrap();
        s.save_items(OWNER_CONTAINER, "0x00104C40", &[caps(30)]).unwrap();
        // Benny takes 20 of the 30, then puts 12 back.
        s.move_items(OWNER_CONTAINER, "0x00104C40", &[caps(10)], &[("Benny".into(), vec![(0x0F, 20)])]).unwrap();
        let held = |s: &Store| s.load_character("Benny").unwrap().unwrap().items.iter().map(|i| i.count).sum::<i32>();
        assert_eq!(held(&s), 35);
        s.move_items(OWNER_CONTAINER, "0x00104C40", &[caps(22)], &[("Benny".into(), vec![(0x0F, -12)])]).unwrap();
        assert_eq!(held(&s), 23);
        assert_eq!(s.items_of_kind(OWNER_CONTAINER).unwrap()[0].1, vec![caps(22)]);
        // More put in than Benny is kept with (and caps given for it): none of it is kept.
        assert!(s.move_items(OWNER_CONTAINER, "0x00104C40", &[caps(99)], &[("Benny".into(), vec![(0x0F, 5), (0x1F, -1)])]).is_err());
        assert!(s.move_items(OWNER_CONTAINER, "0x00104C40", &[caps(99)], &[("Benny".into(), vec![(0x0F, -24)])]).is_err());
        assert_eq!(held(&s), 23);
        assert_eq!(s.items_of_kind(OWNER_CONTAINER).unwrap()[0].1, vec![caps(22)]);
        // A character not kept takes nothing; the container is kept all the same.
        s.move_items(OWNER_CONTAINER, "0x00104C40", &[caps(21)], &[("Nobody".into(), vec![(0x0F, 1)])]).unwrap();
        assert_eq!(s.load_character("Nobody").unwrap(), None);
        assert_eq!(s.items_of_kind(OWNER_CONTAINER).unwrap()[0].1, vec![caps(21)]);
    }

    #[test]
    fn the_newest_world_snapshots_are_kept() {
        let mut s = Store::in_memory().unwrap();
        assert_eq!(s.newest_world().unwrap(), None);
        for (i, b) in [b"one", b"two", b"thr"].into_iter().enumerate() {
            s.save_world(b, i as i64).unwrap();
        }
        assert_eq!(s.newest_world().unwrap().as_deref(), Some(&b"thr"[..]));
        let n: i64 = s.db.query_row("SELECT COUNT(*) FROM world", [], |r| r.get(0)).unwrap();
        assert_eq!(n, WORLD_KEPT);
    }

    #[test]
    fn an_account_is_made_once_and_its_password_is_a_hash() {
        let mut s = Store::in_memory().unwrap();
        assert_eq!(s.register("Ca", "longenough").unwrap(), Err("a name is 3 to 24 characters".into()));
        assert_eq!(s.register("Cass Ice", "longenough").unwrap(), Err("a name is letters, digits, _ and - only".into()));
        assert_eq!(s.register("Cass", "short").unwrap(), Err("a password is at least 8 characters".into()));
        assert_eq!(s.register("Cass", "whiskey-sour").unwrap(), Ok("Cass".into()));
        assert_eq!(s.register("CASS", "another-one").unwrap(), Err("that name is taken".into()));
        let hash: String = s.db.query_row("SELECT hash FROM accounts WHERE name = 'cass'", [], |r| r.get(0)).unwrap();
        assert!(hash.starts_with("$argon2id$") && !hash.contains("whiskey"), "{hash}");
        // Log-ins: the right password; a wrong one and an unknown name in the same words.
        assert_eq!(s.log_in("cass", "whiskey-sour").unwrap(), Ok("Cass".into()));
        assert_eq!(s.log_in("Cass", "whiskey-SOUR").unwrap(), Err("wrong name or password".into()));
        assert_eq!(s.log_in("Nobody", "whiskey-sour").unwrap(), Err("wrong name or password".into()));
    }

    #[test]
    fn the_thread_registers_and_logs_in_and_a_character_keeps_its_account() {
        let t = StoreThread::spawn(Store::in_memory().unwrap());
        assert_eq!(t.register("Veronica", "brotherhood").recv().unwrap(), Ok("Veronica".into()));
        assert_eq!(t.log_in("veronica", "brotherhood").recv().unwrap(), Ok("Veronica".into()));
        t.save_character("Veronica", CharacterRow { account: Some("Veronica".into()), ..row(b"x", Vec::new()) });
        // A later save without an account keeps the one it had.
        t.save_character("Veronica", row(b"y", Vec::new()));
        let back = t.load_character("Veronica").recv().unwrap().unwrap().row.unwrap();
        assert_eq!((back.state, back.account), (b"y".to_vec(), Some("Veronica".into())));
    }

    #[test]
    fn a_newer_schema_is_refused_not_changed() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "user_version", 99).unwrap();
        assert!(Store::with(db).is_err());
    }

    #[test]
    fn the_thread_reads_what_was_queued_before_and_commits_before_it_ends() {
        let dir = temp("thread");
        let path = dir.join("server.sqlite3");
        {
            let t = StoreThread::spawn(Store::open(&path).unwrap());
            for i in 0..50 {
                t.save_character("Benny", row(format!("v{i}").as_bytes(), vec![ItemRow { form: 0x0F, count: i, ..Default::default() }]));
                t.audit("save", "Benny", &format!("{i}"));
            }
            // Queued after the writes: sees the last.
            let last = t.load_character("benny").recv().unwrap().unwrap().row.unwrap();
            assert_eq!((last.state, last.items[0].count), (b"v49".to_vec(), 49));
            assert_eq!(t.load_character("Nobody").recv().unwrap().map(|l| l.row), Ok(None));
            t.save_character("Cass", row(b"whiskey", Vec::new()));
            assert!(t.errors().is_empty());
        }
        // Dropped: what was queued is in the file.
        let s = Store::open(&path).unwrap();
        assert_eq!(s.load_character("Cass").unwrap().map(|r| r.state), Some(b"whiskey".to_vec()));
        assert_eq!(s.recent_audit(100).unwrap().len(), 50);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn op(key: &str, container: Vec<ItemRow>, character: Vec<ItemRow>) -> Operation {
        Operation { op: key.into(), kind: "take".into(), who: "Benny".into(), detail: "1 of 0x0F".into(), containers: vec![("0x00104C40".into(), container)], characters: vec![("Benny".into(), character)], ..Default::default() }
    }

    /// An operation keeps both sides as they are after it, and its key once.
    #[test]
    fn an_operation_keeps_both_sides_and_its_key_once() {
        let mut s = Store::in_memory().unwrap();
        let caps = |n| ItemRow { form: 0x0F, count: n, ..Default::default() };
        s.save_character("Benny", &row(b"x", vec![caps(5)])).unwrap();
        assert_eq!(s.commit(&op("r1:s1:1", vec![caps(20)], vec![caps(15)])).unwrap(), Committed::Saved);
        assert_eq!(s.items_of(OWNER_CONTAINER, "0x00104C40").unwrap(), vec![caps(20)]);
        assert_eq!(s.items_of(OWNER_CHARACTER, "benny").unwrap(), vec![caps(15)]);
        // The same key again: its rows written again, its line and audit kept once.
        assert_eq!(s.commit(&op("r1:s1:1", vec![caps(20)], vec![caps(15)])).unwrap(), Committed::Again);
        assert_eq!(s.operations().unwrap().len(), 1);
        assert_eq!(s.recent_audit(10).unwrap().len(), 1);
        // A character not kept takes nothing.
        let mut other = op("r1:s2:1", vec![caps(19)], vec![caps(1)]);
        other.characters[0].0 = "Nobody".into();
        s.commit(&other).unwrap();
        assert_eq!(s.load_character("Nobody").unwrap(), None);
        assert_eq!(s.items_of(OWNER_CONTAINER, "0x00104C40").unwrap(), vec![caps(19)]);
    }

    /// A schema 5 file (before operations) opens as the newest schema with its characters,
    /// a copy of it beside.
    #[test]
    fn a_schema_5_file_gains_operations_and_keeps_its_characters() {
        let dir = temp("schema5");
        let path = dir.join("server.sqlite3");
        {
            let mut db = Connection::open(&path).unwrap();
            for (i, step) in MIGRATIONS.iter().take(5).enumerate() {
                let tx = db.transaction().unwrap();
                tx.execute_batch(step).unwrap();
                tx.pragma_update(None, "user_version", (i + 1) as i64).unwrap();
                tx.commit().unwrap();
            }
            // As a schema 5 build kept it (no public id then).
            db.execute("INSERT INTO characters (name, state, created, updated, level, xp, rev) VALUES ('Benny', x'78', 0, 0, 3, 450.0, ?1)", params![CHARACTER_REV]).unwrap();
            save_items_in(&db, OWNER_CHARACTER, "Benny", &[ItemRow { form: 0x0F, count: 7, ..Default::default() }]).unwrap();
        }
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap(), MIGRATIONS.len() as i64);
        let benny = s.load_character("Benny").unwrap().unwrap();
        assert_eq!((benny.items[0].count, benny.id), (7, 1));
        s.commit(&op("k", Vec::new(), Vec::new())).unwrap();
        assert_eq!(s.operations().unwrap().len(), 1);
        drop(s);
        assert!(std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().contains(".bak-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A character's save that fails on any of its items (the first, a middle one, the
    /// last) keeps none of it: the level, state and items of the save before stay, and the
    /// batch's other writes are kept. The flush after it says so, once.
    #[test]
    fn a_failed_save_of_a_character_keeps_the_one_before_whole() {
        let item = |form| ItemRow { form, count: 1, ..Default::default() };
        for refused in [21u32, 22, 23] {
            let dir = temp(&format!("save-fail-{refused}"));
            let path = dir.join("server.sqlite3");
            let t = StoreThread::spawn(Store::open(&path).unwrap());
            t.save_character("Benny", CharacterRow { level: 1, ..row(b"old", vec![item(11), item(12)]) });
            assert_eq!(t.flush(), Ok(()));
            // The database refuses one item (as a full disk would), from another connection.
            let side = Connection::open(&path).unwrap();
            side.execute_batch(&format!("CREATE TRIGGER no_item BEFORE INSERT ON items WHEN NEW.form = {refused} BEGIN SELECT RAISE(ABORT, 'disk full'); END;")).unwrap();
            t.save_character("Benny", CharacterRow { level: 2, ..row(b"new", vec![item(21), item(22), item(23)]) });
            t.audit("join", "Cass", "");
            let told = t.flush().expect_err("the flush names the failed save");
            assert!(told.contains("Benny"), "{told}");
            assert_eq!(t.flush(), Ok(()), "told once");
            drop(t);
            let look = Store::open(&path).unwrap();
            let kept = look.load_character("Benny").unwrap().unwrap();
            assert_eq!((kept.level, kept.state.as_slice()), (1, b"old".as_slice()), "refused item {refused}");
            assert_eq!(kept.items, vec![item(11), item(12)], "refused item {refused}");
            assert_eq!(look.recent_audit(5).unwrap().len(), 1, "the rest of the batch kept");
            drop((look, side));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// A container's rows replaced by a save that fails midway stay as they were.
    #[test]
    fn a_failed_save_of_items_keeps_the_rows_before() {
        let item = |form| ItemRow { form, count: 1, ..Default::default() };
        let dir = temp("items-fail");
        let path = dir.join("server.sqlite3");
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        t.save_items(OWNER_CONTAINER, "0x00104C40", vec![item(11), item(12)]);
        assert_eq!(t.flush(), Ok(()));
        let side = Connection::open(&path).unwrap();
        side.execute_batch("CREATE TRIGGER no_item BEFORE INSERT ON items WHEN NEW.form = 22 BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        t.save_items(OWNER_CONTAINER, "0x00104C40", vec![item(21), item(22)]);
        t.move_items(OWNER_CONTAINER, "0x00104C40", vec![item(21), item(22)], Vec::new());
        assert!(t.flush().is_err());
        drop(t);
        let look = Store::open(&path).unwrap();
        assert_eq!(look.items_of(OWNER_CONTAINER, "0x00104C40").unwrap(), vec![item(11), item(12)]);
        drop((look, side));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A move in the queue that takes more from a character than it is kept with keeps
    /// neither side, and the flush says so.
    #[test]
    fn a_queued_move_that_falls_short_keeps_neither_side() {
        let caps = |n| ItemRow { form: 0x0F, count: n, ..Default::default() };
        let mut s = Store::in_memory().unwrap();
        s.save_character("Benny", &row(b"x", vec![caps(10)])).unwrap();
        s.save_items(OWNER_CONTAINER, "0x00104C40", &[caps(30)]).unwrap();
        let (done, wait) = channel();
        let moved = vec![("Benny".to_string(), vec![(0x0F, 5), (0x1F, -1)])];
        let errors = s.apply(vec![Op::MoveItems { owner_kind: OWNER_CONTAINER.into(), owner: "0x00104C40".into(), rows: vec![caps(25)], moved }, Op::Flush(done)]);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(wait.recv().unwrap().is_err());
        assert_eq!(s.load_character("Benny").unwrap().unwrap().items, vec![caps(10)]);
        assert_eq!(s.items_of(OWNER_CONTAINER, "0x00104C40").unwrap(), vec![caps(30)]);
    }

    /// A flush is answered with a write that failed in a batch before its own, and with
    /// an error when the database's thread is gone.
    #[test]
    fn a_flush_tells_of_a_failure_in_an_earlier_batch() {
        let mut s = Store::in_memory().unwrap();
        s.db.execute_batch("CREATE TRIGGER no_item BEFORE INSERT ON items BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        let item = ItemRow { form: 0x0F, count: 1, ..Default::default() };
        assert_eq!(s.apply(vec![Op::SaveItems { owner_kind: OWNER_CONTAINER.into(), owner: "0x00104C40".into(), items: vec![item] }]).len(), 1);
        let (done, wait) = channel();
        assert!(s.apply(vec![Op::Flush(done)]).is_empty());
        assert!(wait.recv().unwrap().is_err_and(|e| e.contains("0x00104C40")));
        let (done, wait) = channel();
        s.apply(vec![Op::Flush(done)]);
        assert_eq!(wait.recv().unwrap(), Ok(()));
        let t = StoreThread { ops: None, errors: Mutex::new(channel().1), thread: None, auth: None, auth_threads: Vec::new() };
        assert!(t.flush().is_err());
    }

    /// A write that fails keeps none of its operation, nothing else of the batch is lost,
    /// and the same operation sent again once the database writes again is kept.
    #[test]
    fn a_failed_operation_keeps_nothing_and_is_kept_when_sent_again() {
        let dir = temp("fail");
        let path = dir.join("server.sqlite3");
        let caps = |n| ItemRow { form: 0x0F, count: n, ..Default::default() };
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        t.save_character("Benny", row(b"x", vec![caps(5)]));
        t.flush().unwrap();
        // The database refuses operations (as a full disk would), from another connection.
        let side = Connection::open(&path).unwrap();
        side.execute_batch("CREATE TRIGGER no_ops BEFORE INSERT ON operations BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        let answer = t.commit(op("r1:s1:7", vec![caps(20)], vec![caps(15)]));
        t.audit("join", "Cass", "");
        assert!(answer.recv().unwrap().is_err());
        assert!(t.errors().iter().any(|e| e.contains("r1:s1:7")));
        let look = Store::open(&path).unwrap();
        assert_eq!(look.items_of(OWNER_CONTAINER, "0x00104C40").unwrap(), Vec::new(), "none of it kept");
        assert_eq!(look.items_of(OWNER_CHARACTER, "Benny").unwrap(), vec![caps(5)]);
        assert_eq!(look.recent_audit(5).unwrap().len(), 1, "the rest of the batch kept");
        side.execute_batch("DROP TRIGGER no_ops;").unwrap();
        assert_eq!(t.commit(op("r1:s1:7", vec![caps(20)], vec![caps(15)])).recv().unwrap(), Ok(Committed::Saved));
        assert_eq!(look.items_of(OWNER_CONTAINER, "0x00104C40").unwrap(), vec![caps(20)]);
        assert_eq!(look.items_of(OWNER_CHARACTER, "Benny").unwrap(), vec![caps(15)]);
        drop((t, look, side));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A drop is kept with its character's side in one operation, a pickup takes its row
    /// away with it; a schema 6 file gains the tables (§26.45) and is not yet seeded.
    #[test]
    fn loose_items_go_with_their_operation() {
        let dir = temp("loose");
        let path = dir.join("server.sqlite3");
        {
            let mut db = Connection::open(&path).unwrap();
            for (i, step) in MIGRATIONS.iter().take(6).enumerate() {
                let tx = db.transaction().unwrap();
                tx.execute_batch(step).unwrap();
                tx.pragma_update(None, "user_version", (i + 1) as i64).unwrap();
                tx.commit().unwrap();
            }
        }
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!(s.meta(META_LOOSE_SEEDED).unwrap(), None, "a schema 6 file's world is read once first");
        let caps = |n| ItemRow { form: 0x0F, count: n, ..Default::default() };
        s.save_character("Benny", &row(b"x", vec![caps(5)])).unwrap();
        let lying = LooseRow { reference: 0xFF00_0010, lies: true, form: 0x0F, count: 3, condition: None, mods: 0, cell: 0x1234, pos: [1.0, 2.0, 3.0], rot: [0.0; 3] };
        let dropped = Operation { op: "d".into(), kind: "drop".into(), characters: vec![("Benny".into(), vec![caps(2)])], loose: vec![lying.clone()], ..Default::default() };
        s.commit(&dropped).unwrap();
        assert_eq!(s.loose().unwrap(), vec![lying.clone()]);
        assert_eq!(s.items_of(OWNER_CHARACTER, "Benny").unwrap(), vec![caps(2)]);
        let pick = Operation { op: "p".into(), kind: "pickup".into(), characters: vec![("Benny".into(), vec![caps(5)])], loose_gone: vec![lying.reference], ..Default::default() };
        s.commit(&pick).unwrap();
        assert_eq!(s.loose().unwrap(), Vec::new());
        s.set_loose(&[LooseRow { lies: false, ..lying.clone() }], &[], true).unwrap();
        assert_eq!(s.meta(META_LOOSE_SEEDED).unwrap().as_deref(), Some("1"));
        assert!(!s.loose().unwrap()[0].lies);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stakes up when the server stops are given back once, each to its character, in one
    /// transaction with their rows taken out (§26.45).
    #[test]
    fn stakes_up_are_given_back_once() {
        let mut s = Store::in_memory().unwrap();
        let caps = |n| ItemRow { form: 0x0F, count: n, ..Default::default() };
        s.save_character("Benny", &row(b"x", vec![caps(100)])).unwrap();
        let stake = StakeRow { id: "r:1".into(), character: "Benny".into(), form: 0x0F, count: 40, detail: "caravan".into() };
        let ghost = StakeRow { id: "r:2".into(), character: "Nobody".into(), ..stake.clone() };
        let up = Operation { op: "s".into(), kind: "stake".into(), characters: vec![("Benny".into(), vec![caps(60)])], stakes: vec![stake.clone(), ghost], ..Default::default() };
        s.commit(&up).unwrap();
        assert_eq!(s.stakes().unwrap().len(), 2);
        assert_eq!(s.return_stakes().unwrap(), vec![("Benny".to_string(), 0x0F, 40)]);
        let total = |s: &Store| s.items_of(OWNER_CHARACTER, "Benny").unwrap().iter().map(|r| r.count).sum::<i32>();
        assert_eq!(total(&s), 100, "given back");
        assert_eq!(s.return_stakes().unwrap(), Vec::new(), "once");
        assert_eq!(total(&s), 100);
        assert!(s.stakes().unwrap().is_empty());
        // A stake won is out of the book with the win, in one operation.
        s.commit(&Operation { op: "s2".into(), stakes: vec![stake.clone()], characters: vec![("Benny".into(), vec![caps(60)])], ..Default::default() }).unwrap();
        s.commit(&Operation { op: "w".into(), stakes_gone: vec![stake.id.clone()], characters: vec![("Benny".into(), vec![caps(140)])], ..Default::default() }).unwrap();
        assert_eq!(s.return_stakes().unwrap(), Vec::new());
        assert_eq!(total(&s), 140);
    }

    /// A placed container is kept with its contents and goes with them; an operation on
    /// it keeps its row; the numbers reserved only go up, and a restart's first number is
    /// above every run-time number named; a schema 7 file gains the table (§26.46).
    #[test]
    fn placed_containers_and_their_numbers() {
        let dir = temp("placed");
        let path = dir.join("server.sqlite3");
        {
            let mut db = Connection::open(&path).unwrap();
            for (i, step) in MIGRATIONS.iter().take(7).enumerate() {
                let tx = db.transaction().unwrap();
                tx.execute_batch(step).unwrap();
                tx.pragma_update(None, "user_version", (i + 1) as i64).unwrap();
                tx.commit().unwrap();
            }
            // An old box's rows, of a number no world keeps (§26.44).
            db.execute("INSERT INTO items (owner_kind, owner, form, count) VALUES ('container', '0xFF000123', 15, 4)", []).unwrap();
        }
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap(), MIGRATIONS.len() as i64);
        assert_eq!((s.placed().unwrap(), s.meta(META_PLACED_SEEDED).unwrap()), (Vec::new(), None));
        assert_eq!(s.refs_from().unwrap(), 0xFF00_0124, "above the old box's rows");
        let caps = |n| ItemRow { form: 0x0F, count: n, ..Default::default() };
        let bx = PlacedRow { reference: 0xFF00_0200, form: 0x000F_E2F6, cell: 0x1234, pos: [1.0, 2.0, 3.0], rot: [0.0, 0.0, 1.5] };
        s.set_placed(&[(bx.clone(), Some(vec![caps(3)]))], &[], true).unwrap();
        assert_eq!(s.placed().unwrap(), vec![bx.clone()]);
        assert_eq!(s.items_of(OWNER_CONTAINER, "0xFF000200").unwrap(), vec![caps(3)]);
        assert_eq!(s.meta(META_PLACED_SEEDED).unwrap().as_deref(), Some("1"));
        assert_eq!(s.refs_from().unwrap(), 0xFF00_0201);
        // An operation on it keeps its row (were it lost) with its items.
        s.set_placed(&[], &[bx.reference], false).unwrap();
        s.commit(&Operation { op: "o".into(), containers: vec![(container_owner(bx.reference), vec![caps(9)])], placed: vec![bx.clone()], ..Default::default() }).unwrap();
        assert_eq!((s.placed().unwrap(), s.items_of(OWNER_CONTAINER, "0xFF000200").unwrap()), (vec![bx.clone()], vec![caps(9)]));
        // Gone: its row and its contents.
        s.set_placed(&[], &[bx.reference], false).unwrap();
        assert_eq!((s.placed().unwrap(), s.items_of(OWNER_CONTAINER, "0xFF000200").unwrap()), (Vec::new(), Vec::new()));
        // The mark only goes up.
        s.reserve_refs(0xFF00_1000).unwrap();
        s.reserve_refs(0xFF00_0800).unwrap();
        assert_eq!(s.refs_from().unwrap(), 0xFF00_1000);
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_flush_waits_for_what_is_queued() {
        let dir = temp("flush");
        let path = dir.join("server.sqlite3");
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        t.save_character("Veronica", row(b"scribe", Vec::new()));
        t.flush().unwrap();
        // Another connection sees it: committed, not only queued.
        assert!(Store::open(&path).unwrap().load_character("Veronica").unwrap().is_some());
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The world's facts (schema 9, §26.54): kept in order with their revision; a snapshot
    /// of a revision takes those of it and before away in its own transaction, the later
    /// stay; the highest revision named is where a server goes on from.
    #[test]
    fn facts_go_with_the_snapshot_that_holds_them() {
        let dir = temp("facts");
        let path = dir.join("server.sqlite3");
        let mut s = Store::open(&path).unwrap();
        assert_eq!((s.version().unwrap(), s.top_rev().unwrap(), s.newest_world_rev().unwrap()), (MIGRATIONS.len() as i64, 0, None));
        let fact = |r, kind: &str, rev| FactRow { reference: r, kind: kind.into(), rev, detail: String::new() };
        s.save_world(b"w1", 1).unwrap();
        s.fact(&fact(0x10, "died", 2)).unwrap();
        s.fact(&fact(0x11, "unlocked", 2)).unwrap();
        s.fact(&fact(0x10, "reset:died", 3)).unwrap();
        assert_eq!(s.facts().unwrap().iter().map(|f| (f.reference, f.kind.as_str(), f.rev)).collect::<Vec<_>>(), vec![(0x10, "died", 2), (0x11, "unlocked", 2), (0x10, "reset:died", 3)]);
        assert_eq!(s.top_rev().unwrap(), 3);
        // A snapshot of revision 2: the facts of 2 are in it, the reset of 3 is not.
        s.save_world(b"w2", 2).unwrap();
        assert_eq!(s.facts().unwrap(), vec![fact(0x10, "reset:died", 3)]);
        assert_eq!((s.newest_world().unwrap().as_deref(), s.newest_world_rev().unwrap()), (Some(&b"w2"[..]), Some(2)));
        // Through the thread, in its queue's order, and on the file after a reopen.
        drop(s);
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        t.fact(fact(0x12, "died", 4));
        t.save_world(b"w3".to_vec(), 3);
        t.set_meta(META_WORLD_DAYS, "12.5".into());
        drop(t);
        let s = Store::open(&path).unwrap();
        assert_eq!(s.facts().unwrap(), vec![fact(0x12, "died", 4)]);
        assert_eq!((s.top_rev().unwrap(), s.meta(META_WORLD_DAYS).unwrap().as_deref()), (4, Some("12.5")));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A schema 8 file gains the revisions: its snapshots are of revision 0, its rows stay.
    #[test]
    fn a_schema_8_file_gains_revisions_and_keeps_its_world() {
        let dir = temp("schema8");
        let path = dir.join("server.sqlite3");
        {
            let db = Connection::open(&path).unwrap();
            for m in &MIGRATIONS[..8] {
                db.execute_batch(m).unwrap();
            }
            db.pragma_update(None, "user_version", 8).unwrap();
            db.execute("INSERT INTO world (at, bytes) VALUES (1, x'0102')", []).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap() as usize, MIGRATIONS.len());
        assert_eq!((s.newest_world().unwrap(), s.newest_world_rev().unwrap(), s.top_rev().unwrap()), (Some(vec![1, 2]), Some(0), 0));
        drop(s);
        assert!(std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".bak-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Schema 9 to 10 (§26.57): the characters kept get public ids, one each, and the
    /// counter goes on past them; the rows stay as they were.
    #[test]
    fn a_schema_9_file_gives_its_characters_public_ids() {
        let dir = temp("schema9");
        let path = dir.join("server.sqlite3");
        {
            let mut s = Store::open(&path).unwrap();
            s.save_character("Boone", &row(b"b", vec![ItemRow { form: 0x0F, count: 7, ..Default::default() }])).unwrap();
            s.save_character("Cass", &row(b"c", Vec::new())).unwrap();
            drop(s);
            // Back to schema 9 as the owner's files are: no id column, no counter.
            let db = Connection::open(&path).unwrap();
            db.execute_batch("DROP INDEX characters_by_id; ALTER TABLE characters DROP COLUMN id; DELETE FROM meta WHERE key = 'next-character-id';").unwrap();
            db.pragma_update(None, "user_version", 9).unwrap();
        }
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap() as usize, MIGRATIONS.len());
        let (b, c) = (s.load_character("Boone").unwrap().unwrap(), s.load_character("Cass").unwrap().unwrap());
        assert!(b.id != 0 && c.id != 0 && b.id != c.id, "one id each: {} {}", b.id, c.id);
        assert_eq!((b.state, b.items.len(), c.state), (b"b".to_vec(), 1, b"c".to_vec()), "the rows as they were");
        s.save_character("Raul", &row(b"r", Vec::new())).unwrap();
        assert!(s.load_character("Raul").unwrap().unwrap().id > b.id.max(c.id), "the counter goes on past them");
        drop(s);
        assert!(std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".bak-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A public id is given once (§26.57): a lookup for a new character reserves one, which
    /// its first save keeps; a kept character keeps its own over saves, reopening and a save
    /// that names another; one deleted is never given again.
    #[test]
    fn a_public_id_is_given_once_and_kept() {
        let dir = temp("ids");
        let path = dir.join("server.sqlite3");
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        let first = t.load_character("Veronica").recv().unwrap().unwrap();
        assert_eq!(first.row, None);
        let again = t.load_character("Veronica").recv().unwrap().unwrap();
        assert!(again.id != first.id, "a lookup reserves a new one each time: none is given twice");
        t.save_character("Veronica", CharacterRow { id: first.id, ..row(b"v", Vec::new()) });
        let kept = t.load_character("veronica").recv().unwrap().unwrap();
        assert_eq!((kept.id, kept.row.map(|r| r.id)), (first.id, Some(first.id)));
        t.save_character("Veronica", CharacterRow { id: 9999, ..row(b"v2", Vec::new()) });
        assert_eq!(t.load_character("Veronica").recv().unwrap().unwrap().id, first.id, "a kept character keeps its own");
        drop(t);
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.load_character("Veronica").unwrap().unwrap().id, first.id, "and after a restart");
        s.db.execute("DELETE FROM characters WHERE name = 'Veronica'", []).unwrap();
        s.save_character("Arcade", &row(b"a", Vec::new())).unwrap();
        let arcade = s.load_character("Arcade").unwrap().unwrap().id;
        assert!(arcade > again.id, "never one given before");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A crash in the middle of a batch (the process gone with its transaction open): none
    /// of the batch is in the file, an operation's two sides neither; one committed before it
    /// is all there.
    #[test]
    fn a_crash_in_the_middle_of_a_batch_keeps_no_half_of_an_operation() {
        let dir = temp("crash");
        let path = dir.join("server.sqlite3");
        let caps = |count| ItemRow { form: 0x0F, count, ..ItemRow::default() };
        let mut s = Store::open(&path).unwrap();
        s.save_character("Cass", &row(b"c", vec![caps(10)])).unwrap();
        s.save_items(OWNER_CONTAINER, "0x00001234", &[caps(5)]).unwrap();
        let op = |key: &str, box_n, cass_n| Operation { op: key.into(), kind: "take".into(), who: "Cass".into(), containers: vec![("0x00001234".into(), vec![caps(box_n)])], characters: vec![("Cass".into(), vec![caps(cass_n)])], ..Default::default() };
        s.commit(&op("a", 3, 12)).unwrap();
        // The next: its two sides written, then the process ends before the commit.
        {
            let tx = s.db.transaction().unwrap();
            commit_in(&tx, &op("b", 0, 15)).unwrap();
            fact_in(&tx, &FactRow { reference: 1, kind: "died".into(), rev: 1, detail: String::new() }).unwrap();
            // A killed process commits nothing: the open transaction is all lost.
            std::mem::forget(tx);
        }
        std::mem::forget(s);
        // The file as the next start finds it (another connection, the first never closed).
        let s = Store::open(&path).unwrap();
        assert_eq!(s.items_of(OWNER_CONTAINER, "0x00001234").unwrap(), vec![caps(3)]);
        assert_eq!(s.load_character("Cass").unwrap().unwrap().items, vec![caps(12)]);
        assert_eq!(s.operations().unwrap().iter().map(|o| o.0.as_str()).collect::<Vec<_>>(), vec!["a"]);
        assert!(s.facts().unwrap().is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Passwords are checked off the store's thread (§26.54): writes queued behind log-ins
    /// are committed while the hashes are still being worked; every answer comes; a name
    /// registered twice at once is made once.
    #[test]
    fn log_ins_do_not_hold_the_writes_back() {
        let dir = temp("auth");
        let path = dir.join("server.sqlite3");
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        assert_eq!(t.register("Arcade", "followers").recv().unwrap(), Ok("Arcade".into()));
        let answers: Vec<_> = (0..8).map(|i| if i % 2 == 0 { t.log_in("arcade", "followers") } else { t.log_in("arcade", "wrong-one!") }).collect();
        let started = std::time::Instant::now();
        t.save_character("Arcade", row(b"a", Vec::new()));
        t.flush().unwrap();
        let flushed = started.elapsed();
        let early: Vec<Option<AccountAnswer>> = answers.iter().map(|a| a.try_recv().ok()).collect();
        let pending = early.iter().filter(|a| a.is_none()).count();
        let got: Vec<AccountAnswer> = answers.iter().zip(early).map(|(a, e)| e.unwrap_or_else(|| a.recv().unwrap())).collect();
        let all = started.elapsed();
        assert!(pending > 0 && flushed < all, "the write waited for the log-ins: flushed in {flushed:?}, all answered in {all:?}");
        assert_eq!(got.iter().filter(|a| a.is_ok()).count(), 4);
        assert!(got.iter().all(|a| a == &Ok("Arcade".into()) || a == &Err("wrong name or password".into())));
        // Two registrations of one name at once: one made.
        let (a, b) = (t.register("Boone", "first-recon"), t.register("BOONE", "first-recon"));
        let made = [a.recv().unwrap(), b.recv().unwrap()];
        assert_eq!(made.iter().filter(|m| m.is_ok()).count(), 1, "{made:?}");
        assert!(made.contains(&Err("that name is taken".into())));
        drop(t);
        let s = Store::open(&path).unwrap();
        let last: Option<i64> = s.db.query_row("SELECT last_login FROM accounts WHERE name = 'Arcade'", [], |r| r.get(0)).unwrap();
        assert!(last.is_some());
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A bank operation (§26.59): the character's rows, the account's rows and its journal
    /// lines in one transaction; heard again, the rows are written again but the lines are not
    /// doubled; a failed one keeps neither side nor a line; the check finds every account's
    /// lines summing to its balance.
    #[test]
    fn a_bank_operation_keeps_both_sides_and_its_lines_once() {
        let dir = temp("bank");
        let path = dir.join("server.sqlite3");
        let caps = |n| ItemRow { form: BANK_CAPS, count: n, ..Default::default() };
        let deposit = |key: &str, held: i32, balance: i32, n: i64| Operation {
            op: key.into(),
            kind: "bank:deposit".into(),
            who: "Benny".into(),
            characters: vec![("Benny".into(), vec![caps(held)])],
            banks: vec![(7, vec![caps(balance)])],
            ledger: vec![LedgerRow { account: 7, delta: n, balance_after: i64::from(balance), kind: "deposit".into(), other: "0xFF000100".into(), detail: format!("deposit {n}"), ..Default::default() }],
            ..Default::default()
        };
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        t.save_character("Benny", row(b"x", vec![caps(100)]));
        assert_eq!(t.commit(deposit("r:1", 60, 40, 40)).recv().unwrap(), Ok(Committed::Saved));
        assert_eq!(t.commit(deposit("r:1", 60, 40, 40)).recv().unwrap(), Ok(Committed::Again));
        // The database refuses the next (a full disk): neither side, no line.
        let side = Connection::open(&path).unwrap();
        side.execute_batch("CREATE TRIGGER no_ops BEFORE INSERT ON operations BEGIN SELECT RAISE(ABORT, 'disk full'); END;").unwrap();
        assert!(t.commit(deposit("r:2", 50, 50, 10)).recv().unwrap().is_err());
        let look = Store::open(&path).unwrap();
        assert_eq!((look.items_of(OWNER_CHARACTER, "Benny").unwrap(), look.banks().unwrap()), (vec![caps(60)], vec![(7, vec![caps(40)])]));
        assert_eq!(look.bank_ledger(7, 10).unwrap().len(), 1, "one line, not two");
        side.execute_batch("DROP TRIGGER no_ops;").unwrap();
        assert_eq!(t.commit(deposit("r:2", 50, 50, 10)).recv().unwrap(), Ok(Committed::Saved));
        let lines = look.bank_ledger(7, 10).unwrap();
        assert_eq!(lines.iter().map(|l| (l.op.as_str(), l.delta, l.balance_after)).collect::<Vec<_>>(), [("r:2", 10, 50), ("r:1", 40, 40)], "newest first");
        assert_eq!(look.bank_check().unwrap(), vec![BankCheck { account: 7, balance: 50, ledger: 50, lines: 2 }]);
        assert_eq!(look.bank_recent(1).unwrap()[&7].len(), 1);
        // Freezing is kept, and thawing; an emptied account keeps a marker row, not read.
        t.set_frozen(7, true, "admin", "a test");
        t.set_frozen(9, true, "admin", "a test");
        t.set_frozen(9, false, "admin", "a test");
        let (tx, rx) = std::sync::mpsc::channel();
        t.read(move |db| drop(tx.send(bank_check_in(db).map_err(|e| e.to_string()))));
        assert_eq!(rx.recv().unwrap().unwrap().len(), 1, "a read on the thread sees the writes queued before it");
        t.flush().unwrap();
        assert_eq!(look.bank_frozen().unwrap(), vec![7]);
        let mut empty = deposit("r:3", 100, 0, -50);
        empty.banks = vec![(7, Vec::new())];
        t.commit(empty).recv().unwrap().unwrap();
        assert_eq!(look.banks().unwrap(), Vec::new());
        assert_eq!(look.bank_check().unwrap(), vec![BankCheck { account: 7, balance: 0, ledger: 0, lines: 3 }]);
        assert_eq!(look.character_ids().unwrap(), vec![(1, "Benny".to_string())]);
        drop((t, look, side));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A schema 11 file gains the bank's tables (§26.59), copied beside first, its
    /// characters kept.
    #[test]
    fn a_schema_11_file_gains_the_bank() {
        let dir = temp("schema11");
        let path = dir.join("server.sqlite3");
        {
            let mut s = Store::open(&path).unwrap();
            s.save_character("Cass", &row(b"c", vec![ItemRow { form: 0x0F, count: 9, ..Default::default() }])).unwrap();
            drop(s);
            let db = Connection::open(&path).unwrap();
            db.execute_batch("DROP TABLE bank_ledger; DROP TABLE bank_frozen;").unwrap();
            db.pragma_update(None, "user_version", 11).unwrap();
        }
        let s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap() as usize, MIGRATIONS.len());
        assert_eq!(s.load_character("Cass").unwrap().unwrap().items.len(), 1);
        assert_eq!((s.bank_check().unwrap(), s.bank_frozen().unwrap()), (Vec::new(), Vec::new()));
        drop(s);
        assert!(std::fs::read_dir(&dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".bak-")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Schema 14 (§26.104): a property is kept with its owner, its guests and its log; freed,
    /// its row and its guests go, its log stays.
    #[test]
    fn a_property_is_kept_with_its_guests_and_its_log() {
        let mut s = Store::in_memory().unwrap();
        assert_eq!(s.version().unwrap() as usize, MIGRATIONS.len());
        let row = PropertyRow { def: "Shack".into(), kind: "house".into(), owner: 7, since: 100, paid_until: 200, state: "owned".into() };
        s.property(&PropertyOp::Put(row.clone())).unwrap();
        s.property(&PropertyOp::Put(PropertyRow { paid_until: 300, ..row.clone() })).unwrap();
        s.property(&PropertyOp::Access { def: "shack".into(), character: 8, role: Some("guest".into()), by: 7 }).unwrap();
        s.property(&PropertyOp::Access { def: "shack".into(), character: 9, role: Some("guest".into()), by: 7 }).unwrap();
        s.property(&PropertyOp::Access { def: "shack".into(), character: 9, role: None, by: 7 }).unwrap();
        s.property(&PropertyOp::Log { def: "Shack".into(), character: 7, action: "buy".into(), detail: "5000 caps".into() }).unwrap();
        s.property(&PropertyOp::Lost { character: 7, until: Some(900) }).unwrap();
        assert_eq!(s.properties().unwrap(), vec![PropertyRow { paid_until: 300, ..row }]);
        assert_eq!(s.property_access().unwrap(), vec![("shack".to_string(), 8, "guest".to_string())]);
        assert_eq!(s.property_lost().unwrap(), vec![(7, 900)]);
        s.property(&PropertyOp::Free { def: "SHACK".into() }).unwrap();
        s.property(&PropertyOp::Lost { character: 7, until: None }).unwrap();
        assert!(s.properties().unwrap().is_empty() && s.property_access().unwrap().is_empty() && s.property_lost().unwrap().is_empty());
        let log = s.property_log("shack", 10).unwrap();
        assert_eq!((log.len(), log[0].character, log[0].action.as_str()), (1, 7, "buy"));
    }

    /// Schema 16 (§26.129): a faction's treasury is kept as its newest figure, its ins and
    /// outs are read back from its log newest first, and it goes with its faction.
    #[test]
    fn a_factions_treasury_is_kept_and_goes_with_it() {
        let mut s = Store::in_memory().unwrap();
        s.faction(&FactionOp::Put(FactionRow { id: 1, name: "Khans".into(), founded: 100, ..Default::default() })).unwrap();
        assert!(s.faction_treasuries().unwrap().is_empty());
        s.faction(&FactionOp::Treasury { faction: 1, caps: 500 }).unwrap();
        s.faction(&FactionOp::Log { faction: 1, character: 7, action: "deposit".into(), detail: "500 caps, Ann".into() }).unwrap();
        s.faction(&FactionOp::Log { faction: 1, character: 7, action: "rank".into(), detail: "Bob is Officer".into() }).unwrap();
        s.faction(&FactionOp::Treasury { faction: 1, caps: 350 }).unwrap();
        s.faction(&FactionOp::Log { faction: 1, character: 8, action: "withdraw".into(), detail: "150 caps, Bob".into() }).unwrap();
        assert_eq!(s.faction_treasuries().unwrap(), vec![(1, 350)]);
        let ledger = s.faction_ledger(1, 10).unwrap();
        assert_eq!(ledger.iter().map(|l| (l.character, l.action.as_str())).collect::<Vec<_>>(), [(8, "withdraw"), (7, "deposit")]);
        assert_eq!(s.faction_ledger(1, 1).unwrap().len(), 1);
        s.faction(&FactionOp::Drop { id: 1 }).unwrap();
        assert!(s.faction_treasuries().unwrap().is_empty());
    }

    /// Schema 17 (§26.293): what a faction did against players is kept with its row, the
    /// points it holds beside it, and both go with it.
    #[test]
    fn a_factions_score_and_its_points_are_kept_and_go_with_it() {
        let mut s = Store::in_memory().unwrap();
        let row = FactionRow { id: 1, name: "Khans".into(), founded: 100, kills: 4, deaths: 1, loners: 3, rivals: 2, captures: 5 };
        s.faction(&FactionOp::Put(row.clone())).unwrap();
        assert_eq!(s.factions().unwrap(), vec![row.clone()]);
        // A faction of an older file has no row of its score: zeros.
        s.db.execute("DELETE FROM faction_score", []).unwrap();
        assert_eq!(s.factions().unwrap(), vec![FactionRow { loners: 0, rivals: 0, captures: 0, ..row }]);
        let dam = PointRow { point: "hoover-dam".into(), faction: 1, since: 200, loot_at: 5600, waiting: 0 };
        s.faction(&FactionOp::Point(dam.clone())).unwrap();
        s.faction(&FactionOp::Point(PointRow { waiting: 2, ..dam.clone() })).unwrap();
        s.faction(&FactionOp::Point(PointRow { point: "nellis".into(), ..dam.clone() })).unwrap();
        s.faction(&FactionOp::PointFree { point: "Nellis".into() }).unwrap();
        assert_eq!(s.capture_points().unwrap(), vec![PointRow { waiting: 2, ..dam }]);
        s.faction(&FactionOp::Drop { id: 1 }).unwrap();
        assert!(s.factions().unwrap().is_empty() && s.capture_points().unwrap().is_empty());
    }

    /// Schema 15 (§26.123): a faction is kept with its members and its log; dropped, its
    /// row and its members go, its log stays; a name is one faction's whatever its case.
    #[test]
    fn a_faction_is_kept_with_its_members_and_its_log() {
        let mut s = Store::in_memory().unwrap();
        let row = FactionRow { id: 1, name: "Desert Rangers".into(), founded: 100, ..Default::default() };
        s.faction(&FactionOp::Put(row.clone())).unwrap();
        s.faction(&FactionOp::Put(FactionRow { kills: 3, deaths: 1, ..row.clone() })).unwrap();
        assert!(s.faction(&FactionOp::Put(FactionRow { id: 2, name: "desert rangers".into(), ..row.clone() })).is_err());
        let ann = FactionMemberRow { character: 7, faction: 1, rank: 2, joined: 100, name: "Ann".into() };
        s.faction(&FactionOp::Member(ann.clone())).unwrap();
        s.faction(&FactionOp::Member(FactionMemberRow { character: 8, faction: 1, rank: 0, joined: 150, name: "Bob".into() })).unwrap();
        s.faction(&FactionOp::Member(FactionMemberRow { character: 9, faction: 1, rank: 0, joined: 160, name: "Cy".into() })).unwrap();
        s.faction(&FactionOp::Member(FactionMemberRow { character: 8, faction: 1, rank: 1, joined: 150, name: "Bob".into() })).unwrap();
        s.faction(&FactionOp::Out { character: 9 }).unwrap();
        s.faction(&FactionOp::Log { faction: 1, character: 7, action: "found".into(), detail: "5000 caps".into() }).unwrap();
        assert_eq!(s.factions().unwrap(), vec![FactionRow { kills: 3, deaths: 1, ..row }]);
        assert_eq!(s.faction_members().unwrap(), vec![ann, FactionMemberRow { character: 8, faction: 1, rank: 1, joined: 150, name: "Bob".into() }]);
        s.faction(&FactionOp::Drop { id: 1 }).unwrap();
        assert!(s.factions().unwrap().is_empty() && s.faction_members().unwrap().is_empty());
        let log = s.faction_log(1, 10).unwrap();
        assert_eq!((log.len(), log[0].character, log[0].action.as_str()), (1, 7, "found"));
    }
}
