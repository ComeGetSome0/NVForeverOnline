//! An online server's log-in gate (private fork, docs/design/online-server.md §25, server
//! authority, stage 0): until a player is logged in to an account
//! (`coop::accounts`), the server takes from it only the link's own messages and its
//! account's; every action (chat, a dropped or picked-up item, a shared container, a
//! barter, a death, a shot or hit, an unlock, a door, a character's parts...) is dropped,
//! logged at most once a second a player. One table ([`admitted`]) for every system, so
//! no system has to check the account itself.
//!
//! Admitted before log-in [design]: the handshake and presence (joining, losing and
//! regaining the link, leaving, its name), and its movement (its state, look and
//! steps): the server places and checks a player's actor from its state
//! (`coop::authority`), and holding it back would only leave the actor out of the world
//! while the log-in screen is up; nothing a player gains comes through them.

use nvf_coop::net::Event;
use nvf_coop::repl;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// How often a player's dropped messages are logged.
pub const LOG_EVERY: Duration = Duration::from_secs(1);

/// What the gate makes of a message from a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// The link's own, presence and movement: taken from anyone.
    Link,
    /// The player's account (log in, register, a new character's sheet): taken from anyone.
    Account,
    /// Anything else: taken only from a player logged in.
    Action,
}

/// The sender of `e` and its class; `None` for one no player sends (the host's own, on a
/// client).
pub fn class(e: &Event) -> Option<(u8, Class)> {
    Some(match e {
        Event::Joined { id, .. } | Event::State { id, .. } | Event::Lost(id) | Event::Back(id) | Event::Left(id) | Event::Named { id, .. } | Event::Look { id, .. } | Event::Inputs { id, .. } | Event::RelReset { id } => (*id, Class::Link),
        Event::Reliable { id, item } => (*id, if item.first() == Some(&repl::kind::ACCOUNT) { Class::Account } else { Class::Action }),
        Event::Hit { id, .. } | Event::Unlocked { id, .. } | Event::Door { id, .. } | Event::Campfire { id, .. } | Event::Table { id, .. } | Event::Anim { id, .. } | Event::Progress { id, .. } => (*id, Class::Action),
        Event::Welcomed(_)
        | Event::Refused
        | Event::HostLost
        | Event::HostBack
        | Event::HostGone
        | Event::HostKey { .. }
        | Event::HostKeyChanged { .. }
        | Event::Npcs(_)
        | Event::Clock(_)
        | Event::Level(_)
        | Event::Lines(_)
        | Event::Presence { .. }
        | Event::Wear(_)
        | Event::Revived { .. }
        | Event::Actors { .. }
        | Event::MoveAck(_) => return None,
    })
}

/// Whether `e` is taken when its sender is `logged_in` (or is no player).
pub fn admitted(e: &Event, logged_in: impl Fn(u8) -> bool) -> bool {
    match class(e) {
        None | Some((_, Class::Link | Class::Account)) => true,
        Some((id, Class::Action)) => logged_in(id),
    }
}

/// A short name of `e`'s kind, for the log.
fn kind_name(e: &Event) -> &'static str {
    match e {
        Event::Reliable { item, .. } => match item.first().copied() {
            Some(repl::kind::CHAT) => "chat",
            Some(repl::kind::LOOSE) => "item dropped or taken",
            Some(repl::kind::STASH) => "container",
            Some(repl::kind::TRADE) => "barter or crafting",
            Some(repl::kind::LIFE) => "death or respawn",
            Some(repl::kind::CARRY) => "object carried",
            Some(repl::kind::DIGEST) => "digest",
            _ => "reliable item",
        },
        Event::Hit { .. } => "hit",
        Event::Unlocked { .. } => "unlock",
        Event::Door { .. } => "door",
        Event::Campfire { .. } => "campfire",
        Event::Table { .. } => "table game",
        Event::Anim { .. } => "animation",
        Event::Progress { .. } => "progress",
        _ => "message",
    }
}

/// The gate's log state: per player, what was dropped since its last line.
#[derive(Default)]
pub struct Gate {
    dropped: BTreeMap<u8, Dropped>,
}

struct Dropped {
    logged: Option<Instant>,
    count: u32,
    kinds: Vec<&'static str>,
}

impl Gate {
    /// Whether the server takes `e` (module notes); a dropped one is counted for the log.
    pub fn admit(&mut self, e: &Event, logged_in: impl Fn(u8) -> bool, now: Instant) -> bool {
        if admitted(e, logged_in) {
            return true;
        }
        let Some((id, _)) = class(e) else { return true };
        let d = self.dropped.entry(id).or_insert(Dropped { logged: None, count: 0, kinds: Vec::new() });
        d.count += 1;
        let k = kind_name(e);
        if !d.kinds.contains(&k) {
            d.kinds.push(k);
        }
        if d.logged.is_none_or(|t| now.duration_since(t) >= LOG_EVERY) {
            bevy::log::info!("gate: player {} is logged in to no account: {} message(s) dropped ({})", id + 1, d.count, d.kinds.join(", "));
            d.logged = Some(now);
            d.count = 0;
            d.kinds.clear();
        }
        false
    }

    /// Forget players no longer here.
    pub fn keep(&mut self, here: impl Fn(u8) -> bool) {
        self.dropped.retain(|id, _| here(*id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_coop::net::Progress;

    fn chat() -> Event {
        Event::Reliable { id: 2, item: repl::pack_chat(&repl::Chat::Say { channel: repl::chat_channel::GLOBAL, text: "hi".into() }) }
    }

    /// A player not logged in has only its link, movement and account taken; once
    /// logged in, everything.
    #[test]
    fn a_player_not_logged_in_is_heard_only_for_its_account() {
        let out = |_| false;
        let account = Event::Reliable { id: 2, item: repl::pack_account(&repl::Account::LogIn { name: "six".into(), password: "pw".into() }) };
        for e in [Event::Joined { id: 2, name: "Six".into() }, Event::Left(2), Event::RelReset { id: 2 }, account] {
            assert!(admitted(&e, out), "{e:?}");
        }
        let ask = Event::Progress { id: 2, what: Progress::CharacterPart { to: 0, serial: 0, index: 0, total: 0, bytes: Vec::new() } };
        let hit = Event::Hit { id: 2, hit: vec![1, 2, 3] };
        let door = Event::Door { id: 2, reference: 0x1234, open: true };
        for e in [chat(), ask, hit, door] {
            assert!(!admitted(&e, out), "{e:?}");
            assert!(admitted(&e, |id| id == 2), "logged in: {e:?}");
            assert!(!admitted(&e, |id| id == 3), "another player's log-in is not its");
        }
        // The host's own messages (on a client) are no player's.
        assert!(admitted(&Event::HostGone, out));
    }

    #[test]
    fn the_gate_drops_and_counts() {
        let mut g = Gate::default();
        let t = Instant::now();
        assert!(!g.admit(&chat(), |_| false, t));
        assert!(!g.admit(&chat(), |_| false, t));
        assert_eq!(g.dropped[&2].count, 1, "the first was logged, the second waits");
        assert!(g.admit(&chat(), |_| true, t));
        g.keep(|_| false);
        assert!(g.dropped.is_empty());
    }
}
