//! Who may send each message and who hears it (docs/design/online-server.md §26.164, the
//! owner's "flags" after FOnline's property flags): one row per kind of [`Progress`] and per
//! kind of reliable item ([`crate::repl::kind`]), so a new kind cannot be added without
//! saying which side sends it. The link ([`crate::net`]) drops a client's message of a kind
//! only the server sends and counts it ([`crate::net::GuardCounts::wrong_way`]); the
//! server's gate (`engine/nvforever/src/online/server/gate.rs`) drops a reliable item of
//! such a kind the same way. What a message may *do* (reach, holdings, price) stays with
//! the system that takes it.

use crate::net::Progress;
use crate::repl::kind;

/// Which side sends a kind of message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Only the server (a client's is dropped).
    Server,
    /// Only a client (the server's own is never sent).
    Client,
    /// Both ways.
    Both,
}

impl Side {
    /// Whether a client may send it.
    pub const fn from_client(self) -> bool {
        matches!(self, Side::Client | Side::Both)
    }
}

/// Who hears a client's message besides the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Relay {
    /// Nobody: the server's alone (it may answer or tell others itself).
    None,
    /// The other players, passed on by the link as the client sent it.
    Others,
}

/// The row of one kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flow {
    /// A short name, for the log.
    pub name: &'static str,
    pub from: Side,
    pub relay: Relay,
}

const fn flow(name: &'static str, from: Side, relay: Relay) -> Flow {
    Flow { name, from, relay }
}

/// The row of a kind of [`Progress`].
pub fn progress(p: &Progress) -> Flow {
    use Relay::None as Mine;
    use Side::{Client, Server};
    match p {
        Progress::KillCredit { .. } => flow("kill credit", Server, Mine),
        Progress::HitCredit { .. } => flow("hit credit", Server, Mine),
        Progress::OnlineReward { .. } => flow("event reward", Server, Mine),
        Progress::TalkStart { .. } => flow("talk start", Client, Mine),
        Progress::TalkChoose { .. } => flow("talk choice", Client, Mine),
        Progress::TalkLeave => flow("talk leave", Client, Mine),
        Progress::TalkView { .. } => flow("talk view", Server, Mine),
        Progress::PlayerChange { .. } => flow("player change", Server, Mine),
        // A client's character to keep; the server's answer the character it keeps.
        Progress::CharacterPart { .. } => flow("character part", Side::Both, Mine),
        Progress::CharSync { .. } => flow("character sync", Server, Mine),
        Progress::CharDelta { .. } => flow("character delta", Server, Mine),
        Progress::Intents { .. } => flow("item intents", Client, Mine),
        Progress::InvCheck { .. } => flow("inventory check", Client, Mine),
        Progress::Gain { .. } => flow("gain", Client, Mine),
        Progress::Hurt { .. } => flow("hurt", Client, Mine),
        Progress::LevelUp { .. } => flow("level up", Client, Mine),
        Progress::Special { .. } => flow("special point", Client, Mine),
    }
}

/// The row of a reliable item by its first byte ([`crate::repl::kind`]); `None` for a kind
/// no build sends.
pub fn item(k: u8) -> Option<Flow> {
    use Relay::None as Mine;
    use Side::{Both, Client, Server};
    Some(match k {
        kind::CHANGES => flow("world changes", Server, Mine),
        kind::DIGEST => flow("digest", Client, Mine),
        // The server's script effects; a client's syncing ask and grass fire it saw land.
        kind::EFFECTS => flow("effects", Both, Mine),
        kind::CARRY => flow("object carried", Client, Mine),
        kind::LOOSE => flow("item dropped or taken", Both, Mine),
        kind::STASH => flow("container", Both, Mine),
        kind::LIFE => flow("death or respawn", Both, Mine),
        kind::ACCOUNT => flow("account", Both, Mine),
        kind::NOTICE => flow("notice", Server, Mine),
        kind::TRADE => flow("barter or crafting", Both, Mine),
        kind::CHAT => flow("chat", Both, Mine),
        kind::WAGER => flow("wager", Client, Mine),
        kind::GM => flow("game master", Both, Mine),
        kind::TERM => flow("terminal", Both, Mine),
        kind::WINDOW => flow("script window", Both, Mine),
        kind::PARTY => flow("party", Both, Mine),
        kind::HOUSE => flow("house", Both, Mine),
        kind::FACTION => flow("faction", Both, Mine),
        _ => return None,
    })
}

/// The row of a reliable item (its first byte); `None` for an empty one or one of no kind.
pub fn item_of(bytes: &[u8]) -> Option<Flow> {
    bytes.first().copied().and_then(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reliable_kind_has_a_row_and_no_other_does() {
        // The kinds are numbered from 1 with no gap (`repl::kind`): a new one past the last
        // fails here until it has its row.
        let last = kind::FACTION;
        for k in 1..=last {
            assert!(item(k).is_some(), "reliable kind {k} has no row in rules::item");
        }
        assert!(item(0).is_none() && item(last + 1).is_none() && item(u8::MAX).is_none());
        let names: Vec<&str> = (1..=last).filter_map(item).map(|f| f.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), names.len(), "two kinds share a name: {names:?}");
    }

    #[test]
    fn the_server_only_kinds_are_the_ones_the_server_writes_alone() {
        for k in [kind::CHANGES, kind::NOTICE] {
            assert!(!item(k).unwrap().from.from_client(), "kind {k}");
        }
        for k in [kind::DIGEST, kind::CARRY, kind::WAGER, kind::CHAT, kind::ACCOUNT, kind::EFFECTS] {
            assert!(item(k).unwrap().from.from_client(), "kind {k}");
        }
    }

    #[test]
    fn a_clients_progress_is_the_servers_alone() {
        let client = [
            Progress::TalkStart { npc: 1 },
            Progress::TalkChoose { index: 0 },
            Progress::TalkLeave,
            Progress::CharacterPart { to: 0, serial: 1, index: 0, total: 1, bytes: Vec::new() },
            Progress::Intents { serial: 1, list: Vec::new() },
            Progress::InvCheck { serial: 1, sum: 0 },
            Progress::Gain { serial: 1, reference: 1, form: 1, count: 1 },
            Progress::Hurt { cause: 0, amount: 1.0 },
            Progress::LevelUp { serial: 1, bytes: Vec::new() },
            Progress::Special { serial: 1, code: 0 },
        ];
        for p in &client {
            let f = progress(p);
            assert!(f.from.from_client() && f.relay == Relay::None, "{}", f.name);
        }
        let server = [
            Progress::KillCredit { to: 1, target: 1, target_base: 1, npc: true, xp: 1, karma: 0, killer: true, infamy: Vec::new() },
            Progress::CharSync { to: 1, serial: 1, index: 0, total: 1, bytes: Vec::new() },
            Progress::CharDelta { to: 1, items: Vec::new(), health: None, xp: None },
        ];
        for p in &server {
            assert_eq!(progress(p).from, Side::Server, "{}", progress(p).name);
        }
    }
}
