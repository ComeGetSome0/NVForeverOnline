//! A player's body stays in an online server's world after its game goes (private fork,
//! docs/design/online-server.md §26.125; the idea, not the code, is FOnline's: a character
//! is taken out of the world only some minutes after its player went and not before its
//! fight's timeout is over).
//!
//! Before, a player who closed its game (a goodbye) was out of the world that frame with
//! everything it carried, and one whose link went quiet (a pulled cable) after the link's
//! two minutes: leaving was the way out of a fight. Now [design]:
//!
//! - **Whose body stays**: a player in the world (its session playing) whose character
//!   lives. One at the log-in screen, one still synchronizing and a dead one (its bag is
//!   in the world already, `life`) go as before.
//! - **How long**: [`Settings::seconds`] from the moment its game was last heard
//!   (`offline-body-seconds`, 180 by default; 0 turns the whole rule off), and not while
//!   its fight's timeout runs: [`Settings::combat_seconds`] (`combat-timeout-seconds`, 60
//!   by default) from the last moment an NPC in combat had it as a target or an alarm's
//!   owner (`Awareness::hunted`), or it struck or was struck by another player
//!   (`hits::Hits::fought_lately`). The same in a safe zone and out of one.
//! - **What stays** is the player's stand-in, where it stood, as the others saw it last:
//!   the session is not closed, only *lost* (`nvf_net::net::Session::set_bodies`: the
//!   link does not drop it for its goodbye and tells nobody it left). NPCs and players
//!   hit it by the same rules as before; when its health is gone it dies the server's
//!   death (`life`): its things go to its bag, for whoever comes first.
//! - **Coming back** meanwhile is the log-in as it was: from the address the game left
//!   from, the old session is ended at once, the character is kept as its stand-in has it
//!   and the new game takes it up where it stands (`accounts`: "its account logged in
//!   again"); from another address the log-in waits for the body's time.
//! - **The end**: when the time is over the link drops the session, and everything goes
//!   the one way it always did (`sessions::release`; the character kept as the stand-in
//!   has it).
//!
//! Not yet [design]: the leaving player is not told that its body stays; a body is not
//! drawn lying or sleeping (the stand-in stands). Log: `offline body: ...`.

use bevy::prelude::*;
use nvf_net::sessions::{Phase, SessionId};
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;
use std::time::Duration;

/// The server's settings (module notes), as the command line gave them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// How long a body stays after its game was last heard, seconds; 0: bodies do not stay.
    pub seconds: u16,
    /// A fight's timeout, seconds: the body stays at least this long after its last fight.
    pub combat_seconds: u16,
}

impl Default for Settings {
    fn default() -> Self {
        // [design: the owner's three minutes (2026-12-13); a minute after a fight's last
        // blow or the last moment an NPC hunted it].
        Settings { seconds: 180, combat_seconds: 60 }
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

pub fn set_settings(set: Settings) {
    let _ = SETTINGS.set(set);
}

pub fn settings() -> Settings {
    SETTINGS.get().copied().unwrap_or_default()
}

/// What the link is to do with one player's body ([`Bodies::round`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::online) struct Seen {
    pub session: SessionId,
    pub phase: Option<Phase>,
    /// Whether its link is quiet (it left, or its connection was lost).
    pub away: bool,
    pub dead: bool,
    /// Whether it fights this frame (module notes).
    pub fighting: bool,
}

/// The server's count of its players' fights and what it told the link last.
#[derive(Default)]
pub(in crate::online) struct Bodies {
    /// When each session last fought (the server's seconds).
    fought: BTreeMap<SessionId, f32>,
    /// What the link holds: each slot's generation and its quiet limit.
    told: HashMap<u8, (u32, Duration)>,
    /// The sessions away whose bodies stand, and whether each is held by its fight (for
    /// the log).
    standing: BTreeMap<SessionId, bool>,
}

impl Bodies {
    /// This frame's word for the link: each body's slot, generation and how long its link
    /// may be quiet (never over while its fight's timeout runs); `None` when it is what
    /// the link holds already. `name` is for the log.
    pub(in crate::online) fn round(&mut self, set: Settings, seen: &[Seen], now: f32, name: impl Fn(SessionId) -> String) -> Option<HashMap<u8, (u32, Duration)>> {
        let mut bodies = HashMap::new();
        let mut standing = BTreeMap::new();
        for s in seen {
            if s.fighting {
                self.fought.insert(s.session, now);
            }
            if set.seconds == 0 || s.phase != Some(Phase::Playing) || s.dead {
                continue;
            }
            let held = self.fought.get(&s.session).is_some_and(|t| now - *t < f32::from(set.combat_seconds));
            bodies.insert(s.session.slot(), (s.session.generation, if held { Duration::MAX } else { Duration::from_secs(u64::from(set.seconds)) }));
            if s.away {
                standing.insert(s.session, held);
            }
        }
        self.fought.retain(|id, _| seen.iter().any(|s| s.session == *id));
        for (id, held) in &standing {
            match self.standing.get(id) {
                None => info!("offline body: {id} ({}) is away: its body stays for {} s{}", name(*id), set.seconds, if *held { format!(", and until {} s after its fight", set.combat_seconds) } else { String::new() }),
                Some(was) if was != held => info!("offline body: {id} ({})'s body {}", name(*id), if *held { format!("fights again: it stays until {} s after", set.combat_seconds) } else { "is out of its fight".to_string() }),
                _ => {}
            }
        }
        self.standing = standing;
        (bodies != self.told).then(|| {
            self.told = bodies.clone();
            bodies
        })
    }

    /// A closed session's share (`sessions::release`).
    pub(in crate::online) fn forget(&mut self, session: SessionId) {
        self.fought.remove(&session);
        if self.standing.remove(&session).is_some() {
            info!("offline body: {session}'s body is out of the world");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(away: bool, fighting: bool) -> Seen {
        Seen { session: SessionId::new(2, 7), phase: Some(Phase::Playing), away, dead: false, fighting }
    }

    #[test]
    fn a_body_stays_its_time_and_through_its_fight() {
        let set = Settings::default();
        let mut b = Bodies::default();
        let name = |_| String::from("Veronica");
        let plain = HashMap::from([(2, (7, Duration::from_secs(180)))]);
        let held = HashMap::from([(2, (7, Duration::MAX))]);
        assert_eq!(b.round(set, &[seen(false, false)], 1.0, name), Some(plain.clone()));
        // Nothing new: nothing told.
        assert_eq!(b.round(set, &[seen(false, false)], 2.0, name), None);
        // A fight holds it, and for its timeout after the last blow.
        assert_eq!(b.round(set, &[seen(false, true)], 10.0, name), Some(held));
        assert_eq!(b.round(set, &[seen(true, false)], 69.0, name), None);
        assert_eq!(b.round(set, &[seen(true, false)], 70.5, name), Some(plain));
        // Dead, not yet playing, or the rule off: as before.
        assert_eq!(b.round(set, &[Seen { dead: true, ..seen(true, false) }], 71.0, name), Some(HashMap::new()));
        assert_eq!(b.round(set, &[Seen { phase: Some(Phase::Synchronizing), ..seen(false, true) }], 72.0, name), None);
        assert_eq!(b.round(Settings { seconds: 0, ..set }, &[seen(false, true)], 73.0, name), None);
    }
}
