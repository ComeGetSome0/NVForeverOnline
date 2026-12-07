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
//! - **Audit** ([`Store::audit`]): an append-only log of what happened, for support.
//! - **Accounts** ([`Store::register`], [`Store::log_in`]): a name (the rules of
//!   [`valid_name`], unique ignoring case) and its password as an Argon2id hash with its
//!   own salt, never the password (§17.2); hashing runs on the store's thread, off the
//!   frame. A character belongs to the account it was made by.
//! - **The world** ([`Store::save_world`], [`Store::newest_world`]): snapshots of the
//!   server's world in the engine's save format (§16.2), the newest [`WORLD_KEPT`] kept.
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
];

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
}

/// The answer to a [`Op::LoadCharacter`]: the character, none kept, or the error.
pub type Loaded = Result<Option<CharacterRow>, String>;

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
}

impl Store {
    /// Open (or make) the database at `path` and bring its schema up to date. A file of an
    /// older schema is first copied beside it as `<name>.bak-<YYYY-MM-DD>` ([`backup_name`]),
    /// once a day, so a step that goes wrong loses nothing.
    pub fn open(path: &Path) -> Result<Store, Error> {
        if path.exists() {
            let version: i64 = Connection::open(path)?.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if (version as usize) < MIGRATIONS.len() {
                let bak = backup_name(path, now());
                if !bak.exists() {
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
        Self::with(Connection::open(path)?)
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
        for (i, step) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = db.transaction()?;
            tx.execute_batch(step)?;
            tx.pragma_update(None, "user_version", (i + 1) as i64)?;
            tx.commit()?;
        }
        Ok(Store { db })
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

    /// Keep a snapshot of the world (the engine's save file's bytes), dropping all but the
    /// newest [`WORLD_KEPT`].
    pub fn save_world(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let tx = self.db.transaction()?;
        save_world_in(&tx, bytes)?;
        tx.commit()
    }

    /// Items that changed owner between a container and characters: the container's rows
    /// now (`owner_kind` and `owner`), and each character's change by form (count above 0:
    /// it took them, below 0: it put them in), in one transaction. A character not kept
    /// (none saved yet) takes no change.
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

    /// Everything `owner` of `owner_kind` holds, its rows in order (none: no row kept).
    pub fn items_of(&self, owner_kind: &str, owner: &str) -> Result<Vec<ItemRow>, Error> {
        let mut st = self.db.prepare_cached("SELECT form, count, condition, item_owner, equipped, mods, live FROM items WHERE owner_kind = ?1 AND owner = ?2 ORDER BY id")?;
        let rows = st.query_map(params![owner_kind, owner], |r| Ok(ItemRow { form: r.get(0)?, count: r.get(1)?, condition: r.get(2)?, owner: r.get(3)?, equipped: r.get(4)?, mods: r.get(5)?, live: r.get(6)? }))?;
        rows.collect()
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

    /// The last `n` audit entries, newest first: (kind, who, detail).
    pub fn recent_audit(&self, n: usize) -> Result<Vec<(String, String, String)>, Error> {
        let mut st = self.db.prepare("SELECT kind, who, detail FROM audit ORDER BY id DESC LIMIT ?1")?;
        let rows = st.query_map(params![n as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect()
    }

    /// Run `ops` in one transaction, in order (a read sees the writes before it); each
    /// op's error is reported on its own and the others still go. Readers and flushes are
    /// answered once the transaction is committed (or with the commit's error).
    pub fn apply(&mut self, ops: Vec<Op>) -> Vec<String> {
        let mut errors = Vec::new();
        let mut answers: Vec<(Sender<Loaded>, Loaded)> = Vec::new();
        let mut flushes: Vec<Sender<()>> = Vec::new();
        let mut accounts: Vec<(Sender<AccountAnswer>, AccountAnswer)> = Vec::new();
        let mut commits: Vec<(Sender<CommitAnswer>, CommitAnswer)> = Vec::new();
        let mut tx = match self.db.transaction() {
            Ok(tx) => tx,
            Err(e) => {
                errors.push(format!("a batch could not begin: {e}"));
                for op in ops {
                    match op {
                        Op::LoadCharacter { reply, .. } => drop(reply.send(Err(e.to_string()))),
                        Op::Flush(done) => drop(done.send(())),
                        Op::Register { reply, .. } | Op::LogIn { reply, .. } => drop(reply.send(Err(format!("the database is not answering ({e})")))),
                        Op::Commit { reply: Some(reply), .. } => drop(reply.send(Err(format!("a batch could not begin: {e}")))),
                        _ => {}
                    }
                }
                return errors;
            }
        };
        for op in ops {
            match op {
                Op::SaveCharacter { name, row } => {
                    if let Err(e) = save_character_in(&tx, &name, &row) {
                        errors.push(format!("{name}'s character could not be kept: {e}"));
                    }
                }
                Op::SaveItems { owner_kind, owner, items } => {
                    if let Err(e) = save_items_in(&tx, &owner_kind, &owner, &items) {
                        errors.push(format!("the items of {owner_kind} {owner} could not be kept: {e}"));
                    }
                }
                Op::ForgetItems { owner_kind, owner } => {
                    if let Err(e) = tx.execute("DELETE FROM items WHERE owner_kind = ?1 AND owner = ?2", params![owner_kind, owner]) {
                        errors.push(format!("the items of {owner_kind} {owner} could not be forgotten: {e}"));
                    }
                }
                Op::MoveItems { owner_kind, owner, rows, moved } => {
                    if let Err(e) = move_items_in(&tx, &owner_kind, &owner, &rows, &moved) {
                        errors.push(format!("the move of items with {owner_kind} {owner} could not be kept: {e}"));
                    }
                }
                Op::SaveWorld { bytes } => {
                    if let Err(e) = save_world_in(&tx, &bytes) {
                        errors.push(format!("a world snapshot of {} bytes could not be kept: {e}", bytes.len()));
                    }
                }
                Op::Audit { kind, who, detail } => {
                    if let Err(e) = audit_in(&tx, &kind, &who, &detail) {
                        errors.push(format!("the audit entry {kind} of {who} could not be kept: {e}"));
                    }
                }
                Op::LoadCharacter { name, reply } => answers.push((reply, load_character_in(&tx, &name).map_err(|e| e.to_string()))),
                Op::Flush(done) => flushes.push(done),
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
                        errors.push(format!("operation {} ({} of {}) could not be kept: {e}", op.op, op.kind, op.who));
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
        for done in flushes {
            let _ = done.send(());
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
        errors
    }
}

fn save_character_in(db: &Connection, name: &str, row: &CharacterRow) -> Result<(), Error> {
    db.execute(
        "INSERT INTO characters (name, state, created, updated, level, xp, account, rev) VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT(name) DO UPDATE SET state = excluded.state, updated = excluded.updated, level = excluded.level, xp = excluded.xp, account = COALESCE(excluded.account, characters.account), rev = excluded.rev",
        params![name, row.state, now(), row.level, row.xp, row.account, row.rev],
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
        }
    }
    Ok(())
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

fn save_world_in(db: &Connection, bytes: &[u8]) -> Result<(), Error> {
    db.execute("INSERT INTO world (at, bytes) VALUES (?1, ?2)", params![now(), bytes])?;
    db.execute("DELETE FROM world WHERE id NOT IN (SELECT id FROM world ORDER BY id DESC LIMIT ?1)", params![WORLD_KEPT])?;
    Ok(())
}

fn load_character_in(db: &Connection, name: &str) -> Result<Option<CharacterRow>, Error> {
    let Some((state, level, xp, account, rev)) = db.query_row("SELECT state, level, xp, account, rev FROM characters WHERE name = ?1", params![name], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).optional()? else {
        return Ok(None);
    };
    let mut st = db.prepare_cached("SELECT form, count, condition, item_owner, equipped, mods, live FROM items WHERE owner_kind = ?1 AND owner = ?2 ORDER BY id")?;
    let items = st
        .query_map(params![OWNER_CHARACTER, name], |r| Ok(ItemRow { form: r.get(0)?, count: r.get(1)?, condition: r.get(2)?, owner: r.get(3)?, equipped: r.get(4)?, mods: r.get(5)?, live: r.get(6)? }))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Some(CharacterRow { state, level, xp, items, account, rev }))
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
    if new {
        audit_in(db, &op.kind, &op.who, &op.detail)?;
    }
    Ok(if new { Committed::Saved } else { Committed::Again })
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
    SaveWorld { bytes: Vec<u8> },
    /// [`Store::move_items`].
    MoveItems { owner_kind: String, owner: String, rows: Vec<ItemRow>, moved: Vec<(String, Vec<(u32, i32)>)> },
    Audit { kind: String, who: String, detail: String },
    /// Answered on `reply` once its batch is committed.
    LoadCharacter { name: String, reply: Sender<Loaded> },
    /// Answered once everything queued before it is committed.
    Flush(Sender<()>),
    /// [`Store::register`] and [`Store::log_in`], answered on `reply` once committed.
    Register { name: String, password: String, reply: Sender<AccountAnswer> },
    LogIn { name: String, password: String, reply: Sender<AccountAnswer> },
    /// [`Store::commit`], answered on `reply` (if any) once its batch is committed.
    Commit { op: Operation, reply: Option<Sender<CommitAnswer>> },
}

/// The most ops one batch takes [design: a frame's worth for 150 players, §16.1].
pub const BATCH_MAX: usize = 1024;

/// A [`Store`] on a thread of its own (module notes). Dropping it commits what is queued
/// and ends the thread.
pub struct StoreThread {
    ops: Option<Sender<Op>>,
    errors: Mutex<Receiver<String>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl StoreThread {
    pub fn spawn(mut store: Store) -> StoreThread {
        let (ops, queue) = channel::<Op>();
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
        StoreThread { ops: Some(ops), errors: Mutex::new(errors), thread }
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

    pub fn save_world(&self, bytes: Vec<u8>) {
        self.send(Op::SaveWorld { bytes });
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

    /// Register account `name`, answered on the receiver (the hash is made on the store's
    /// thread).
    pub fn register(&self, name: &str, password: &str) -> Receiver<AccountAnswer> {
        let (reply, answer) = channel();
        self.send(Op::Register { name: name.to_string(), password: password.to_string(), reply });
        answer
    }

    /// Log in to account `name`, answered on the receiver.
    pub fn log_in(&self, name: &str, password: &str) -> Receiver<AccountAnswer> {
        let (reply, answer) = channel();
        self.send(Op::LogIn { name: name.to_string(), password: password.to_string(), reply });
        answer
    }

    /// Keep operation `op` ([`Store::commit`]): answered on the receiver once its batch is
    /// committed, or with why it was not kept.
    pub fn commit(&self, op: Operation) -> Receiver<CommitAnswer> {
        let (reply, answer) = channel();
        self.send(Op::Commit { op, reply: Some(reply) });
        answer
    }

    /// Wait until everything queued so far is committed.
    pub fn flush(&self) {
        let (done, wait) = channel();
        self.send(Op::Flush(done));
        let _ = wait.recv();
    }

    /// The errors the thread met since last asked.
    pub fn errors(&self) -> Vec<String> {
        self.errors.lock().map(|r| r.try_iter().collect()).unwrap_or_default()
    }
}

impl Drop for StoreThread {
    fn drop(&mut self) {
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
        let fresh = dir.join("fresh.sqlite3");
        drop(Store::open(&fresh).unwrap());
        assert!(!std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().starts_with("fresh.sqlite3.bak")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn row(state: &[u8], items: Vec<ItemRow>) -> CharacterRow {
        CharacterRow { state: state.to_vec(), level: 3, xp: 450.0, items, account: None, rev: CHARACTER_REV }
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
        assert_eq!(s.load_character("courier").unwrap(), Some(row(b"one", vec![pistol, caps.clone()])));
        s.save_character("COURIER", &row(b"two", vec![caps.clone()])).unwrap();
        assert_eq!(s.load_character("Courier").unwrap(), Some(row(b"two", vec![caps])));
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
        assert_eq!(s.load_character("Benny").unwrap(), Some(CharacterRow { state: vec![1], level: 0, xp: 0.0, items: Vec::new(), account: None, rev: 0 }));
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
        // A character not kept takes nothing; the container is kept all the same.
        s.move_items(OWNER_CONTAINER, "0x00104C40", &[caps(21)], &[("Nobody".into(), vec![(0x0F, 1)])]).unwrap();
        assert_eq!(s.load_character("Nobody").unwrap(), None);
        assert_eq!(s.items_of_kind(OWNER_CONTAINER).unwrap()[0].1, vec![caps(21)]);
    }

    #[test]
    fn the_newest_world_snapshots_are_kept() {
        let mut s = Store::in_memory().unwrap();
        assert_eq!(s.newest_world().unwrap(), None);
        for b in [b"one", b"two", b"thr"] {
            s.save_world(b).unwrap();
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
        let back = t.load_character("Veronica").recv().unwrap().unwrap().unwrap();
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
            let last = t.load_character("benny").recv().unwrap().unwrap().unwrap();
            assert_eq!((last.state, last.items[0].count), (b"v49".to_vec(), 49));
            assert_eq!(t.load_character("Nobody").recv().unwrap(), Ok(None));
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
        Operation { op: key.into(), kind: "take".into(), who: "Benny".into(), detail: "1 of 0x0F".into(), containers: vec![("0x00104C40".into(), container)], characters: vec![("Benny".into(), character)] }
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

    /// A schema 5 file (before operations) opens as schema 6 with its characters, a copy
    /// of it beside.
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
            let mut s = Store { db };
            s.save_character("Benny", &row(b"x", vec![ItemRow { form: 0x0F, count: 7, ..Default::default() }])).unwrap();
        }
        let mut s = Store::open(&path).unwrap();
        assert_eq!(s.version().unwrap(), 6);
        assert_eq!(s.load_character("Benny").unwrap().unwrap().items[0].count, 7);
        s.commit(&op("k", Vec::new(), Vec::new())).unwrap();
        assert_eq!(s.operations().unwrap().len(), 1);
        drop(s);
        assert!(std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).any(|e| e.file_name().to_string_lossy().contains(".bak-")));
        let _ = std::fs::remove_dir_all(&dir);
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
        t.flush();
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

    #[test]
    fn a_flush_waits_for_what_is_queued() {
        let dir = temp("flush");
        let path = dir.join("server.sqlite3");
        let t = StoreThread::spawn(Store::open(&path).unwrap());
        t.save_character("Veronica", row(b"scribe", Vec::new()));
        t.flush();
        // Another connection sees it: committed, not only queued.
        assert!(Store::open(&path).unwrap().load_character("Veronica").unwrap().is_some());
        drop(t);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
