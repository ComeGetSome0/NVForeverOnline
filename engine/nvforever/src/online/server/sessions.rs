//! An online server's sessions (docs/design/online-server.md §26.43): the one owner of a
//! player's life on the server, from its joining to the release of everything the server
//! kept for it (`nvf_net::sessions`: the identities and the phases).
//!
//! - **Every event goes through the table first** (`take_events`, [`Sessions::hear`]): a
//!   joining opens a session (the link's generation names it), a leaving closes it, and
//!   whatever a player sends is that slot's live session's or nobody's (a slot whose
//!   session is closing, or already closed, has its messages dropped by the gate). So a
//!   player leaving and a new one in its slot, in one frame's events, are two sessions,
//!   and nothing of the first is the second's.
//! - **One way out** ([`release`]): however a session ends (a goodbye, the grace run out,
//!   a kick, a newer session in its slot), the same function releases every system's
//!   share of it at once, before the next event: its account, its log-in under way, its
//!   character (saved as its stand-in has it, `characters::Kept::left`), the gate's
//!   buckets and its admission, its stakes, its containers watched, its chat, its plugins'
//!   parts, its replication stream's state and its messages not yet read.
//! - **The server ends a session** with [`kick`]: the session is *closing* at once (it
//!   takes nothing more, nobody is its admin, its account stays held until its character
//!   is saved), and the link drops that very session (`nvf_net::net::Link::kick_session`:
//!   never a newer player the link has meanwhile put in its slot).
//! - **What comes back later** carries its session: the database's answer to a log-in
//!   (`accounts`, a [`nvf_net::sessions::Ticket`]) and to a character's read
//!   (`characters`); each is taken only while that session is live.
//! - **What goes to one player** goes only to the session the server knows: the link
//!   is told them after each frame's events and at each kick
//!   (`nvf_net::net::Session::set_sessions`).
//!
//! Log: `sessions: ...`.

use crate::online::{OnlineState, Sessions};
use bevy::prelude::*;
use nvf_net::sessions::{Closed, Entry, SessionId};

/// The server ends session `s` (module notes): closing now, the link drops it, and its
/// share is released when its end is heard. Whether it was live.
pub(in crate::online) fn kick(online_state: &mut OnlineState, sessions: &mut Sessions, s: SessionId, why: &str) -> bool {
    if !sessions.closing(s, Closed::Kicked(why.to_string())) {
        return false;
    }
    let dropped = online_state.link.as_ref().is_some_and(|l| {
        // Nothing more meant for it goes, from this frame on.
        l.set_sessions(sessions.view());
        l.kick_session(s)
    });
    info!("sessions: {s} is sent away ({why}){}", if dropped { "" } else { ": its link had already ended" });
    true
}

/// Release every system's share of the closed session `entry` (module notes). The
/// player's stand-in and its body went before (`take_events`, which also hands its
/// character to `characters` to save).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn release(online_state: &mut OnlineState, vet: &mut crate::online::ServerChecks, srepl: &mut crate::online::ServerReplication, chars: &mut crate::online::ServerCharacters, sessions: &mut Sessions, persist: &mut crate::online::PersistenceQueue, entry: &Entry, why: &Closed) {
    let slot = entry.id.slot();
    let other_session = |s: SessionId| s != entry.id;
    sessions.accounts.forget(entry.id);
    sessions.gate.forget(entry.id);
    chars.characters.forget(entry.id);
    chars.creation.forget(entry.id);
    vet.checks.keep(other_session);
    vet.hits.keep(other_session);
    chars.needs.keep(other_session);
    vet.authority.keep(other_session);
    online_state.predict.keep(other_session);
    online_state.chats.forget(entry.id);
    online_state.gm.forget(entry.id);
    online_state.terminals.forget(entry.id);
    online_state.langs.remove(&entry.id);
    online_state.plugin_sync.forget(entry.id);
    chars.standing_sent.remove(&entry.id);
    online_state.stash.forget(entry.id);
    chars.ledger.forget(entry.id);
    persist.ops.forget(entry.id);
    online_state.zones.forget(entry.id);
    chars.life.forget(entry.id);
    online_state.campfires.forget(entry.id);
    online_state.repl.forget(entry.id);
    srepl.stream.forget(entry.id);
    srepl.areas.forget(entry.id);
    online_state.talk_in.retain(other_session);
    chars.cloaked.remove(&slot);
    online_state.doors_in.retain(|(id, _, _)| *id != entry.id);
    online_state.progress_in.retain(|(id, _)| *id != entry.id);
    let who = entry.name.as_deref().map_or(String::new(), |n| format!(" ({n})"));
    info!("sessions: {}{who} closed: {why}; was {}, open {:.0} s", entry.id, entry.phase.word(), entry.opened.elapsed().as_secs_f32());
}
