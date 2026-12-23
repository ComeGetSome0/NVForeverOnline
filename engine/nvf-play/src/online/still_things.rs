//! Things that do not move on an online server (docs/design/online-server.md §26.253; the
//! owner, 2026-12-23: containers physics can push suit no multiplayer, "a server setting, to
//! experiment with").
//!
//! A container or a piece of clutter physics can move is pushed by each player's game on its
//! own (a shove, a shot, a blast), and the server then puts it back: each saw it elsewhere for
//! a while. What the server's `still-things` names is fixed where it stands, on the server and
//! in every player's game ([`Still`]): its collision is the model's own, only its bodies do not
//! move (`crate::phys`'s `prepare::fix_still`). It is opened, picked up and shot as before.
//!
//! Never fixed: what players drop (it must fall), ragdolls, spent cases, and what a script or
//! the server moves (it stands still where it was moved to). Off a server nothing is.

use std::sync::atomic::{AtomicU8, Ordering};

/// Which things stand still.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Still {
    /// None: everything moves as in the game.
    #[default]
    Off = 0,
    /// Containers (CONT).
    Containers = 1,
    /// And the items lying in the world as its plugins placed them: tins, bottles, weapons.
    Items = 2,
    /// And the moveable statics (MSTT): barrels, carts, crates that hold nothing.
    All = 3,
}

impl Still {
    /// The setting's words (`still-things`), in the order of the kinds.
    pub const WORDS: [&'static str; 4] = ["off", "containers", "items", "all"];

    pub fn from_word(w: &str) -> Option<Still> {
        Self::WORDS.iter().position(|x| *x == w).map(|i| Still::from_u8(i as u8))
    }

    pub fn word(self) -> &'static str {
        Self::WORDS[self as usize]
    }

    /// As the wire carries it; a kind this game does not know is the most it knows.
    pub fn from_u8(v: u8) -> Still {
        match v {
            0 => Still::Off,
            1 => Still::Containers,
            2 => Still::Items,
            _ => Still::All,
        }
    }

    /// Whether a placed reference of a base with record type `sig` stands still.
    pub fn holds(self, sig: &[u8; 4]) -> bool {
        self >= Still::Containers && sig == b"CONT" || self >= Still::Items && crate::phys::is_item_base(sig) || self >= Still::All && sig == b"MSTT"
    }

    /// Whether a reference made while the game runs does: a container only (one an admin, a
    /// script or a house's owner placed); an item made is one dropped, which falls.
    pub fn holds_created(self, sig: &[u8; 4]) -> bool {
        sig == b"CONT" && self.holds(sig)
    }
}

static STILL: AtomicU8 = AtomicU8::new(0);

/// The server's setting: on the server at its start, in a player's game as the server says it
/// (nvforever's `online::standing`), `Off` when it leaves.
pub fn set(s: Still) {
    STILL.store(s as u8, Ordering::Relaxed);
}

/// What stands still now.
pub fn now() -> Still {
    Still::from_u8(STILL.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_holds_the_ones_before_it() {
        let held = |s: Still| [b"CONT", b"MISC", b"WEAP", b"MSTT", b"ACTI"].map(|sig| s.holds(sig));
        assert_eq!(held(Still::Off), [false; 5]);
        assert_eq!(held(Still::Containers), [true, false, false, false, false]);
        assert_eq!(held(Still::Items), [true, true, true, false, false]);
        assert_eq!(held(Still::All), [true, true, true, true, false]);
        assert!(Still::All.holds_created(b"CONT") && !Still::All.holds_created(b"MISC"), "a drop falls");
        assert!(!Still::Off.holds_created(b"CONT"));
    }

    #[test]
    fn the_words_and_the_wire_name_the_same_kinds() {
        for (i, w) in Still::WORDS.iter().enumerate() {
            let s = Still::from_word(w).unwrap();
            assert_eq!((s as usize, s.word()), (i, *w));
            assert_eq!(Still::from_u8(i as u8), s);
        }
        assert_eq!(Still::from_word("some"), None);
        assert_eq!(Still::from_u8(9), Still::All);
    }
}
