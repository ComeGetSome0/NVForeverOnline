//! Repairs on an online server (docs/design/online-server.md §26.199): what a player's
//! game tells of the repairs it made, for the server to make them on the player's
//! character there (its skill, the parts or the caps taken by the server).
//!
//! The Pip-Boy's repair (`crate::pipboy::repair`) and the repair services
//! (`crate::repair`) note each repair here ([`told`]); nvforever's watch over the
//! player's items takes them ([`take`]) and sends them (`intent::REPAIR`). Off a server
//! nobody takes them: the list keeps the newest [`KEPT`] and is dropped on taking.

use std::sync::Mutex;

/// What a repair was made with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum With {
    /// A like item's parts: the item used up and its condition.
    Part { item: u32, condition: f32 },
    /// A repair kit.
    Kit { item: u32 },
    /// A vendor's work, for `cost` caps.
    Vendor { vendor: u32, cost: u32 },
}

/// One repair made by the player's game: the item and its unit's condition before.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Told {
    pub item: u32,
    pub from: f32,
    pub with: With,
}

/// The most repairs kept untaken.
pub const KEPT: usize = 64;

static TOLD: Mutex<Vec<Told>> = Mutex::new(Vec::new());

/// The player's game made this repair.
pub fn told(t: Told) {
    let mut l = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    if l.len() >= KEPT {
        l.remove(0);
    }
    l.push(t);
}

/// The repairs made since the last call.
pub fn take() -> Vec<Told> {
    std::mem::take(&mut *TOLD.lock().unwrap_or_else(|e| e.into_inner()))
}
