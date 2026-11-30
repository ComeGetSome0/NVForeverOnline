//! The syncing screen (queue item 186, the owner's addition of 2026-11-10) [design].
//!
//! A guest that has just joined sees a black screen with the Swift Learner picture and "Syncing..."
//! (`nvf_play::coop_downed::SyncingScreen`) until its game holds the host's world as it is
//! now, so it never sees what its own world had there (an NPC the server's scripts had
//! disabled still standing, NPCs where its own game left them).
//!
//! - **When.** The first time this run is welcomed by its server (a guest loads no save:
//!   a run that joins, also one the main menu's Join Server started, syncs).
//! - **The hand-shake.** Once its loading screen is down and it has stood in its place
//!   for [`ASK_AFTER`] (its place has gone to the host with its state), the guest asks
//!   the host (`Effect::Sync`, done false). The host sends that guest its whole area
//!   again at a sweep and answers on the same ordered stream after those changes
//!   (`replication`), so the answer means every enabled, disabled, moved and dead state
//!   of the area is applied here.
//! - **Then.** The screen holds until the host's whole presence list (the enabled flags
//!   all over its world) has come too, and, with the host in this player's place, until
//!   the host's NPCs have been placed as the host has them and this game's own actors
//!   the host lacks are hidden ([`HOLD_WITH_HOST`] after the host is settled here);
//!   elsewhere [`HOLD_AWAY`] after the answer, for the NPC poses to be drawn.
//! - **Never stuck.** It comes down after [`GIVE_UP`] whatever has come, and at once if
//!   the host is lost or the lobby ends (log lines say which).
//!
//! Log: `co-op: syncing: ...`.

use super::{at_main_menu, place_of, Coop, HIDE_AFTER, HOST_SETTLE};
use bevy::prelude::*;
use nvf_coop::net::Place;
use nvf_coop::repl::{self, Effect};
use nvf_play::coop_downed::SyncingScreen;
use nvf_play::loading::Loading;
use nvf_play::Location;

/// The guest asks this long (seconds) after its loading screen came down.
const ASK_AFTER: f32 = 0.5;
/// Asked again this often while no answer has come (a lost stream start).
const ASK_AGAIN: f32 = 5.0;
/// With the host in this place: held this long after the host has been settled here
/// (its NPCs placed as the host has them after [`HOST_SETTLE`], this game's own actors
/// the host lacks hidden after [`HIDE_AFTER`] more), with a little room.
const HOLD_WITH_HOST: f32 = HOST_SETTLE + HIDE_AFTER + 0.3;
/// The host elsewhere: held this long after the answer.
const HOLD_AWAY: f32 = 1.0;
/// Down after this long (seconds since this run was welcomed) whatever has come.
const GIVE_UP: f32 = 30.0;

/// Where the syncing screen is.
#[derive(Default)]
pub(super) struct Sync {
    /// Decided when this run is first welcomed: whether it syncs.
    decided: bool,
    up: bool,
    since: f32,
    /// Since when the loading screen has been down (None: up, or not yet seen).
    settled: Option<f32>,
    /// The serial asked, and when.
    asked: Option<(u32, f32)>,
    /// When this game's digest was asked to go before the ask.
    digest: Option<f32>,
    /// When the answer came.
    answered: Option<f32>,
}

/// Whether the screen may come down (pure, for the tests): the answer came, the whole
/// presence list too, and the hold after them is over.
fn ready(now: f32, answered: Option<f32>, presence: bool, host_here_since: Option<f32>) -> bool {
    let Some(at) = answered else { return false };
    presence
        && match host_here_since {
            Some(since) => now - since >= HOLD_WITH_HOST,
            None => now - at >= HOLD_AWAY,
        }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn syncing(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    loading: Option<Res<Loading>>,
    loc: Option<Res<Location>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    mut screen: ResMut<SyncingScreen>,
    mut st: Local<Sync>,
) {
    let now = time.elapsed_secs();
    let coop = &mut *coop;
    let welcomed = coop.is_guest() && coop.link.as_ref().and_then(|l| l.id()).is_some();
    if !st.decided {
        if !welcomed {
            return;
        }
        st.decided = true;
        info!("co-op: syncing: a first join: the syncing screen holds until this game has the host's world");
        st.up = true;
        st.since = now;
    }
    if !st.up {
        screen.0 = false;
        return;
    }
    let down = |st: &mut Sync, screen: &mut SyncingScreen, why: &str| {
        info!("co-op: syncing: {why}: the syncing screen comes down after {:.1} s", now - st.since);
        st.up = false;
        screen.0 = false;
    };
    if !welcomed || coop.host_lost || at_main_menu(main_menu.as_deref()) {
        down(&mut st, &mut screen, "the host is gone or the lobby ended");
        return;
    }
    screen.0 = true;
    if now - st.since >= GIVE_UP {
        let what = match (st.answered, coop.presence.complete) {
            (None, _) => "no answer from the host",
            (Some(_), false) => "the host's presence list not whole",
            _ => "the host's NPCs not settled",
        };
        down(&mut st, &mut screen, &format!("gave up ({what})"));
        return;
    }
    if loading.as_deref().is_some_and(|l| l.active()) || loc.is_none() {
        st.settled = None;
        return;
    }
    let settled = *st.settled.get_or_insert(now);
    // The answer to what was asked.
    if let (Some((serial, _)), Some(done)) = (st.asked, coop.repl.sync_done) {
        if done == serial && st.answered.is_none() {
            st.answered = Some(now);
            info!("co-op: syncing: the host's answer came {:.1} s after the ask", now - st.asked.map_or(now, |(_, at)| at));
        }
    }
    // A joining guest asks once it stands beside the host (`rejoin`): its own save's
    // place is not where it plays.
    if coop.join_trip {
        st.settled = None;
        return;
    }
    if st.answered.is_none() && now - settled >= ASK_AFTER && st.asked.is_none_or(|(_, at)| now - at >= ASK_AGAIN) {
        // This game's digest first (the host sends back what its own save changed here),
        // then, on a later frame, the ask behind it on the same stream.
        if st.digest.is_none_or(|at| st.asked.is_some_and(|(_, asked)| asked >= at)) {
            coop.repl.digest_now();
            st.digest = Some(now);
            return;
        }
        if st.digest.is_some_and(|at| at >= now) {
            return;
        }
        let serial = st.asked.map_or(1, |(s, _)| s + 1);
        if let Some(link) = coop.link.as_ref() {
            for item in repl::pack_effects(&[Effect::Sync { serial, done: false }], 1000) {
                link.send_reliable(None, item);
            }
            info!("co-op: syncing: asked the host for its world here ({serial})");
            st.asked = Some((serial, now));
        }
    }
    let here = loc.as_deref().map(place_of);
    let host_here_since = coop.host_place.filter(|(p, _)| Some(*p) == here).map(|(_, since)| since);
    if ready(now, st.answered, coop.presence.complete, host_here_since) {
        down(&mut st, &mut screen, &format!("synced ({})", if host_here_since.is_some() { "the host's NPCs placed here" } else { "the host elsewhere" }));
    }
}

/// Joining an online server as one flow (the owner, 2026-12-01: "log in, loading, make the
/// character, walk a little, loading again, taken to the spawn"): from the welcome until
/// the server has this character in its place, the world is not seen and nobody walks
/// (`nvf_play::joining::Joining`). First the backdrop under the log-in form and the
/// character's menus (the creator draws in its studio); once the character is ready, the
/// syncing screen over everything, the trip to its place behind it, until it has arrived
/// and the server's state of that place has come (or [`JOIN_PLACE_WAIT`] passed with no
/// place from the server: it stays where its game started).
pub(super) fn join_flow(
    time: Res<Time<Real>>,
    coop: Res<Coop>,
    loading: Option<Res<Loading>>,
    mut joining: ResMut<nvf_play::joining::Joining>,
    mut screen: ResMut<SyncingScreen>,
    mut st: Local<JoinFlow>,
) {
    let now = time.elapsed_secs();
    let online = coop.is_guest() && coop.link.as_ref().and_then(|l| l.id()).is_some() && super::characters::server_client(&coop);
    if !online || st.finished {
        joining.set(nvf_play::joining::Phase::Playing);
        if !online {
            *st = JoinFlow::default();
        }
        return;
    }
    let logged = matches!(coop.accounts.answered, Some(Ok(_)));
    let ready = logged && !coop.characters.to_make() && coop.characters.made_or_kept();
    if !ready {
        joining.set(nvf_play::joining::Phase::Backdrop);
        st.ready_at = None;
        return;
    }
    let since = *st.ready_at.get_or_insert(now);
    joining.set(nvf_play::joining::Phase::Covered);
    screen.0 = true;
    let busy = loading.as_deref().is_some_and(|l| l.active() || l.server_busy);
    let placed = coop.life.placed;
    if (placed && !busy && now - since >= 0.5) || (!placed && now - since >= JOIN_PLACE_WAIT) {
        info!("co-op: joining: {} after {:.1} s: playing", if placed { "in its place, the place's state here" } else { "no place from the server: where this game started" }, now - since);
        st.finished = true;
        screen.0 = false;
        joining.set(nvf_play::joining::Phase::Playing);
    }
}

/// [`join_flow`]'s state.
#[derive(Default)]
pub(super) struct JoinFlow {
    ready_at: Option<f32>,
    finished: bool,
}

/// How long a ready character waits for the server to place it before it plays where its
/// game started, seconds.
const JOIN_PLACE_WAIT: f32 = 6.0;

/// A trip to another place on an online server (the owner, 2026-12-01: entering an
/// interior showed its NPCs and items as this game's own data has them for a moment): the
/// loading screen waits ([`nvf_play::loading::Loading::server_busy`]) until the server has
/// sent this player's new area whole and answered (the syncing screen's hand-shake,
/// `Effect::Sync`), at most [`ARRIVE_GIVE_UP`] (real seconds: the game's clock stands
/// still behind a loading screen).
#[derive(Default)]
pub(super) struct Arrive {
    /// The place last synced (or played in).
    place: Option<Place>,
    /// The place being arrived in, since when this game has been there, and the serial
    /// asked (with when).
    going: Option<Going>,
    serial: u32,
}

/// A place being arrived in: the place, since when this game has been there, and the
/// serial asked (with when).
type Going = (Place, f32, Option<(u32, f32)>);

/// How long after this game is in its new place the ask goes (its state, with the new
/// place, has reached the server by then), seconds.
const ARRIVE_ASK_AFTER: f32 = 0.3;
/// The longest the loading screen waits for the server's answer, seconds.
const ARRIVE_GIVE_UP: f32 = 5.0;
/// Serials of these asks start here, apart from the first join's.
const ARRIVE_SERIALS: u32 = 1 << 20;

pub(super) fn arrive(time: Res<Time<Real>>, coop: Res<Coop>, loading: Option<ResMut<Loading>>, loc: Option<Res<Location>>, mut st: Local<Arrive>) {
    let Some(mut loading) = loading else { return };
    let online = coop.is_guest() && super::host_is_server(&coop) && coop.link.as_ref().and_then(|l| l.id()).is_some();
    let here = loc.as_deref().map(place_of);
    if !online || here.is_none() {
        st.going = None;
        st.place = here;
        if loading.server_busy {
            loading.server_busy = false;
        }
        return;
    }
    let now = time.elapsed_secs();
    let here = here.expect("checked");
    // A new place, behind a loading screen: its state is asked for.
    if st.place != Some(here) && loading.active() && st.going.is_none_or(|(p, ..)| p != here) {
        st.going = Some((here, now, None));
        loading.server_busy = true;
        info!("co-op: arriving in {here:?}: the loading screen waits for the server's state of it");
    }
    st.place = Some(here);
    let Some((place, since, asked)) = st.going else {
        loading.server_busy = false;
        return;
    };
    let done = |why: &str, st: &mut Arrive, loading: &mut Loading| {
        info!("co-op: arriving in {place:?}: {why} after {:.1} s", now - since);
        st.going = None;
        loading.server_busy = false;
    };
    if now - since >= ARRIVE_GIVE_UP {
        done("gave up waiting for the server's state", &mut st, &mut loading);
        return;
    }
    match asked {
        None if now - since >= ARRIVE_ASK_AFTER => {
            st.serial = st.serial.wrapping_add(1);
            let serial = ARRIVE_SERIALS + st.serial;
            if let Some(link) = coop.link.as_ref() {
                for item in repl::pack_effects(&[Effect::Sync { serial, done: false }], 1000) {
                    link.send_reliable(None, item);
                }
            }
            st.going = Some((place, since, Some((serial, now))));
        }
        Some((serial, _)) if coop.repl.sync_done == Some(serial) => done("the server's state came", &mut st, &mut loading),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_waits_for_the_answer_the_list_and_the_hold() {
        assert!(!ready(100.0, None, true, Some(0.0)), "no answer");
        assert!(!ready(100.0, Some(99.0), false, Some(0.0)), "the list not whole");
        assert!(!ready(10.0, Some(9.0), true, Some(10.0 - HOLD_WITH_HOST + 0.1)), "the host's NPCs not settled");
        assert!(ready(10.0, Some(9.0), true, Some(10.0 - HOLD_WITH_HOST)));
        assert!(!ready(10.0, Some(9.5), true, None), "away: the poses' hold");
        assert!(ready(10.0, Some(9.0), true, None));
    }
}
