//! Spent cases on an online server (docs/design/online-server.md §26.230): the cases, hulls
//! and drained cells the player's shots left it (`crate::combat`'s spent ammo item), told
//! to the server so that its copy of the player's items gets them too.
//!
//! The combat notes each one here ([`given`]); nvforever's watch over the player's items
//! takes them ([`take`]) and asks the server for them (`net::Progress::Gain`). Off a server
//! nobody takes them: at most [`KEPT`] kinds are kept.

use std::sync::Mutex;

/// The most kinds (an ammunition and its case) kept untaken.
pub const KEPT: usize = 64;

/// The ammunition, its case, how many.
static GIVEN: Mutex<Vec<(u32, u32, i32)>> = Mutex::new(Vec::new());

/// A shot of `ammo` left the player one `case`.
pub fn given(ammo: u32, case: u32) {
    let mut l = GIVEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(g) = l.iter_mut().find(|g| (g.0, g.1) == (ammo, case)) {
        g.2 = g.2.saturating_add(1);
    } else if l.len() < KEPT {
        l.push((ammo, case, 1));
    }
}

/// The cases left since the last call: the ammunition, its case, how many.
pub fn take() -> Vec<(u32, u32, i32)> {
    std::mem::take(&mut *GIVEN.lock().unwrap_or_else(|e| e.into_inner()))
}
