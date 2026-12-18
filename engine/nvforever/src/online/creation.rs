//! Making a character on an online server (private fork, docs/design/online-server.md
//! §17.3, phase A1): a player logged in to an account the server keeps no character for
//! makes one in the engine's own menus, opened one after another without the opening's
//! quest, and the server checks the sheet by the menus' rules before it keeps anything.
//!
//! - **The client** (`online::characters` tells it none is kept) opens the race menu (the
//!   character creator, 1036, drawn in its studio: not in the world it has not joined
//!   yet), a plain S.P.E.C.I.A.L. window (`nvf_play::special_window`,
//!   in place of the Vigor Tester's menu 1074: the owner, 2026-12-01), the tag skills
//!   (1048) and the traits (1084), each once the one before it closed; then it sends the
//!   sheet (`fnv_game::chargen::Sheet`, in parts) and waits. No name menu: the character
//!   has its account's name (§26.10), which the server puts on the sheet itself. Taken: its character is kept
//!   from then on. Refused: it is told why and the menus open again.
//! - **The server** takes a sheet only from a player logged in to an account with no
//!   character, checks it (`Sheet::check_in`: attributes 1 to 10 adding up to 40, three
//!   different taggable skills, at most the load order's number of traits, a name, a
//!   playable adult race of the actor records), and answers. A taken sheet's character is
//!   made on the server and written to the database first; once it is read back the player
//!   is answered and let in (§26.196), its character kept from then on
//!   (`characters::Kept::made_here`) and brought to the first-join point with the starting
//!   kit (`online::life`); a refused one is in the audit.
//!
//! Test aid `NVF_ONLINE_TEST_SHEET=<JSON>`: what the sheet says in place of the menus'
//! (any of `special`, `tags`, `traits`), put on the player before it is sent; a
//! refused one is not made again.
//!
//! Not yet [design]: a later character's values checked against its sheet (P6: the
//! server holds the character), several characters an account. Log: `creation: ...`.


/// Both sides' state (module notes).
#[derive(Default)]
pub struct Creation {
    /// The client: the menu step, whether its menu is open, the sheet sent (its serial),
    /// and a refused test aid's sheet (not made again).
    pub(crate) step: usize,
    pub(crate) opened: bool,
    pub(crate) sent: bool,
    pub(crate) serial: u32,
    pub(crate) stopped: bool,
    /// The server: sheets in parts, by sender.
    pub(crate) parts: nvf_net::parts::Reassembly<nvf_net::sessions::SessionId>,
    /// The server: characters made from a taken sheet, on their way to the database.
    pub(crate) pending: Vec<Pending>,
}

/// A new character queued for the database: who made it, and where its read comes back
/// once the write before it is committed (`nvf_store::StoreThread::load_character`).
pub struct Pending {
    pub(crate) session: nvf_net::sessions::SessionId,
    pub(crate) account: String,
    pub(crate) answer: std::sync::Mutex<std::sync::mpsc::Receiver<nvf_store::Loaded>>,
}

impl Creation {
    /// A closed session's share (`server::sessions::release`): its sheet's parts.
    pub(in crate::online) fn forget(&mut self, slot: nvf_net::sessions::SessionId) {
        self.parts.retain(|id| id != slot);
        self.pending.retain(|p| p.session != slot);
    }
}
