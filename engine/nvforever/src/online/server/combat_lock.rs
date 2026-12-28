//! The server's side of a player's combat (online-server.md §26.223; the player's game's is
//! `nvf_play::online::combat_lock`): a player is in combat for
//! [`nvf_play::online::combat_lock::SECONDS`] after the last hit the server sent it that
//! took health (an NPC's or another player's; not a hit effect's drain, not on a god).
//!
//! - **Doors**: while it lasts, a door to another place is no way there for that player
//!   (`authority::judge_place`'s `passable`): a trip its game made anyway is refused and
//!   the player put back.
//! - **Travel points and the bank** (`travel_points`, `terminals`' `no-combat`): the same
//!   rule. Before, they asked whether any NPC still had the player as its target
//!   (`Awareness::hunted`), which an NPC that lost the player but stayed in combat kept
//!   true without end (the owner, 2026-12-21: "an endless combat").
//! - Sent somewhere by the server (a respawn, `life::expect`), it ends.
//!
//! - **Who struck a player last** ([`struck_by`], [`foe`], §26.293): the player whose hit
//!   last took its health, while that hit still holds it in combat. A player that dies then
//!   was killed by that one, the factions' figures say (`factions`), whatever finished it
//!   (its bleeding, a fall): the server knows no better author of a death.
//!
//! Kept by session, on the server's clock (`Instant`). Log: `combat lock: ...`.

use bevy::prelude::*;
use nvf_net::sessions::SessionId;
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static UNTIL: Mutex<BTreeMap<SessionId, Instant>> = Mutex::new(BTreeMap::new());

fn until() -> std::sync::MutexGuard<'static, BTreeMap<SessionId, Instant>> {
    UNTIL.lock().unwrap_or_else(|e| e.into_inner())
}

/// Player `s` was hurt, or struck someone, now (`why`, for the log): in combat for the
/// rule's seconds from now.
pub(in crate::online) fn engaged(s: SessionId, why: &str) {
    let now = Instant::now();
    let mut u = until();
    if u.get(&s).is_none_or(|t| *t <= now) {
        info!("combat lock: {s} {why}: in combat for {:.0} s, no doors to other places", nvf_play::online::combat_lock::SECONDS);
    }
    u.insert(s, now + Duration::from_secs_f32(nvf_play::online::combat_lock::SECONDS));
    u.retain(|_, t| *t > now);
}

/// The player that last hurt each player, and when.
static FOES: Mutex<BTreeMap<SessionId, (SessionId, Instant)>> = Mutex::new(BTreeMap::new());

fn foes() -> std::sync::MutexGuard<'static, BTreeMap<SessionId, (SessionId, Instant)>> {
    FOES.lock().unwrap_or_else(|e| e.into_inner())
}

/// Player `by`'s hit took health off player `s` now.
pub(in crate::online) fn struck_by(s: SessionId, by: SessionId) {
    if s != by {
        foes().insert(s, (by, Instant::now()));
    }
}

/// The player that hurt `s` last, within the rule's seconds (module notes).
pub(in crate::online) fn foe(s: SessionId) -> Option<SessionId> {
    let mut f = foes();
    f.retain(|_, (_, at)| at.elapsed().as_secs_f32() <= nvf_play::online::combat_lock::SECONDS);
    f.get(&s).map(|(by, _)| *by)
}

/// Player `s`'s combat ends now (the server sent it somewhere: a respawn).
pub(in crate::online) fn clear(s: SessionId) {
    foes().remove(&s);
    if until().remove(&s).is_some_and(|t| t > Instant::now()) {
        info!("combat lock: {s}'s combat ends: the server sent it elsewhere");
    }
}

/// The seconds of combat player `s` has left, or none.
pub(in crate::online) fn left(s: SessionId) -> Option<f32> {
    until().get(&s).and_then(|t| t.checked_duration_since(Instant::now())).map(|d| d.as_secs_f32()).filter(|x| *x > 0.0)
}

/// Whether player `s` is in combat now.
pub(in crate::online) fn fighting(s: SessionId) -> bool {
    left(s).is_some()
}
