//! The syncing screen (queue item 186, the owner's addition of 2026-11-10) [design].
//!
//! A guest that has just joined sees a black screen with the Swift Learner picture and "Syncing..."
//! (`nvf_play::online::downed::SyncingScreen`) until its game holds the host's world as it is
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
//!   all over its world) has come too, and [`HOLD_AWAY`] after the answer, for the NPC
//!   poses to be drawn.
//! - **Not before the join is over** (online-server.md §26.176). While the player logs in,
//!   makes its character and is taken to its place ([`join_flow`]), no ask goes and the
//!   give-up clock stands: the server holds no player where an ask would name, so it
//!   never answered one, and the ask after the trip then waited out [`ASK_AGAIN`] behind
//!   a still bar (up to 5 s; the owner, 2026-12-18). The first ask goes [`ASK_AFTER`]
//!   after the trip's loading screen.
//! - **Not over the character's menus** (§26.216). While a new account's character is made
//!   (the creator and the chargen menus, drawn under this screen) the screen is down; it
//!   comes up again once the character is made ([`join_flow`]).
//! - **Never stuck.** It comes down after [`GIVE_UP`] whatever has come, and at once if
//!   the host is lost or the lobby ends (log lines say which).
//!
//! Log: `online: syncing: ...`.

use crate::online::{at_main_menu, place_of, OnlineState};
use bevy::prelude::*;
use nvf_net::net::Place;
use nvf_net::repl::{self, Effect};
use nvf_play::online::downed::SyncingScreen;
use nvf_play::loading::Loading;
use nvf_play::Location;
use std::collections::HashSet;

/// The guest asks this long (seconds) after its loading screen came down.
const ASK_AFTER: f32 = 0.5;
/// Asked again this often while no answer has come (a lost stream start).
const ASK_AGAIN: f32 = 5.0;
/// Held this long after the answer.
const HOLD_AWAY: f32 = 1.0;
/// Down after this long (seconds since this run was welcomed) whatever has come.
const GIVE_UP: f32 = 30.0;

/// Where the syncing screen is.
#[derive(Default)]
pub(in crate::online) struct Sync {
    /// Decided when this run is first welcomed: whether it syncs.
    decided: bool,
    up: bool,
    since: f32,
    /// Since when the loading screen has been down (None: up, or not yet seen).
    settled: Option<f32>,
    /// The serial asked, and when; the place it named; the host's stream it went on.
    asked: Option<(u32, f32)>,
    asked_on: u32,
    asked_in: Option<Place>,
    /// When this game's digest was asked to go before the ask.
    digest: Option<f32>,
    /// When the answer came.
    answered: Option<f32>,
}

/// Whether the screen may come down (pure, for the tests): the answer came, the whole
/// presence list too, and the hold after them is over.
fn ready(now: f32, answered: Option<f32>, presence: bool) -> bool {
    let Some(at) = answered else { return false };
    presence && now - at >= HOLD_AWAY
}

/// Whether the ask `asked` (its serial, made on the host's stream `asked_on`) will not be
/// answered whole (pure, for the tests): that stream was started again since
/// (`generation`), or its snapshot came short (`failed`) (online-server.md §26.50).
fn stale_ask(asked: Option<(u32, f32)>, asked_on: u32, generation: u32, failed: Option<u32>) -> bool {
    asked.is_some_and(|(serial, _)| generation != asked_on || failed == Some(serial))
}

/// Whether an ask goes now (pure, for the tests): none yet, the last [`ASK_AGAIN`] ago, the
/// place changed since it was made (an area change during the sync: its answer is for
/// the old one), or it is `stale` (not sooner than [`ASK_AFTER`] after it: a snapshot
/// that kept coming short would otherwise be asked for every frame).
fn ask_due(now: f32, asked: Option<(u32, f32)>, asked_in: Option<Place>, here: Option<Place>, stale: bool) -> bool {
    asked.is_none_or(|(_, at)| now - at >= ASK_AGAIN || stale && now - at >= ASK_AFTER) || asked_in.is_some() && asked_in != here
}

#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn syncing(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>,
    loading: Option<Res<Loading>>,
    loc: Option<Res<Location>>,
    player: Option<Res<nvf_play::player::Player>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    joining: Res<nvf_play::joining::Joining>,
    chars: Res<crate::online::ServerCharacters>,
    mut screen: ResMut<SyncingScreen>,
    mut st: Local<Sync>,
) {
    let crepl = &mut *crepl;
    let now = time.elapsed_secs();
    let online_state = &mut *online_state;
    let welcomed = online_state.is_guest() && online_state.link.as_ref().and_then(|l| l.id()).is_some();
    if !st.decided {
        if !welcomed {
            return;
        }
        st.decided = true;
        info!("online: syncing: a first join: the syncing screen holds until this game has the host's world");
        st.up = true;
        st.since = now;
    }
    // Down after GIVE_UP with no answer, the ask still goes on behind it: the sync is done
    // when the host's snapshot was applied here, not when a timer ran out (online-server.md
    // §26.50).
    let behind = !st.up && st.answered.is_none() && st.asked.is_some();
    if !st.up && !behind {
        screen.0 = false;
        return;
    }
    let down = |st: &mut Sync, screen: &mut SyncingScreen, why: &str| {
        info!("online: syncing: {why}: the syncing screen comes down after {:.1} s", now - st.since);
        st.up = false;
        screen.0 = false;
    };
    if !welcomed || crepl.host_lost || at_main_menu(main_menu.as_deref()) {
        if behind {
            st.asked = None;
            screen.0 = false;
            return;
        }
        down(&mut st, &mut screen, "the host is gone or the lobby ended");
        return;
    }
    screen.0 = st.up;
    // The server's plugins checked, fetched or the game starting again with them
    // (`plugin_sync`): held, and not given up on meanwhile.
    if online_state.plugin_sync.busy() {
        st.since = now;
        return;
    }
    // The join's own steps (module notes): nothing is asked and nothing given up on. An
    // ask made before them names a place the server never held this player in: the
    // next goes as soon as the join is over, not [`ASK_AGAIN`] after that one.
    if joining.phase != nvf_play::joining::Phase::Playing {
        // Not over the character's menus (§26.216): the creator and the chargen menus draw
        // under this screen, and with no give-up clock here it never came down over them
        // (the owner, 2026-12-20: a new account's join stood at "Getting your character").
        if chars.characters.to_make() {
            screen.0 = false;
        }
        st.since = now;
        st.settled = None;
        if st.answered.is_none() {
            st.asked = st.asked.map(|(serial, _)| (serial, f32::MIN));
        }
        return;
    }
    if st.up && now - st.since >= GIVE_UP {
        let what = match (st.answered, crepl.presence.complete) {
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
    if let (Some((serial, _)), Some(done)) = (st.asked, online_state.repl.sync_done) {
        if done == serial && st.answered.is_none() {
            st.answered = Some(now);
            info!("online: syncing: the host's answer came {:.1} s after the ask{}", now - st.asked.map_or(now, |(_, at)| at), if behind { " (the screen had given up: this game holds the host's world now)" } else { "" });
            if behind {
                return;
            }
        }
    }
    let here = loc.as_deref().map(place_of);
    let stale = stale_ask(st.asked, st.asked_on, online_state.repl.generation, online_state.repl.sync_failed);
    if st.answered.is_none() && now - settled >= ASK_AFTER && ask_due(now, st.asked, st.asked_in, here, stale) {
        if stale && st.digest.is_some_and(|d| st.asked.is_some_and(|(_, at)| d <= at)) {
            info!("online: syncing: the ask goes again (the host's stream started again, or its snapshot came short)");
        }
        // This game's digest first (the host sends back what its own save changed here),
        // then, on a later frame, the ask behind it on the same stream.
        if st.digest.is_none_or(|at| st.asked.is_some_and(|(_, asked)| asked >= at)) {
            online_state.repl.digest_now();
            st.digest = Some(now);
            return;
        }
        if st.digest.is_some_and(|at| at >= now) {
            return;
        }
        let serial = st.asked.map_or(1, |(s, _)| s + 1);
        let (Some(place), Some(feet)) = (loc.as_deref().map(place_of), player.as_deref().map(|p| p.feet)) else { return };
        if let Some(link) = online_state.link.as_ref() {
            for item in repl::pack_effects(&[Effect::Sync { serial, done: false, place, feet, count: 0 }], 1000) {
                link.send_reliable(None, item);
            }
            info!("online: syncing: asked the host for its world here ({serial})");
            st.asked = Some((serial, now));
            st.asked_on = online_state.repl.generation;
            st.asked_in = Some(place);
        }
    }
    if behind {
        return;
    }
    // (Once the screen also waited for the start place's NPCs when this player was there,
    // the host's place of the peer model; a server has none, online-server.md §26.60.)
    if ready(now, st.answered, crepl.presence.complete) {
        down(&mut st, &mut screen, "synced");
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
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn join_flow(
    time: Res<Time<Real>>,
    online_state: Res<OnlineState>, chars: Res<crate::online::ServerCharacters>, sessions: Res<crate::online::Sessions>,
    loading: Option<Res<Loading>>,
    mut joining: ResMut<nvf_play::joining::Joining>,
    mut screen: ResMut<SyncingScreen>,
    mut st: Local<JoinFlow>,
) {
    let chars = &*chars;
    let now = time.elapsed_secs();
    let online = online_state.link.as_ref().and_then(|l| l.id()).is_some() && online_state.server_heard();
    if !online || st.finished {
        joining.set(nvf_play::joining::Phase::Playing);
        if !online {
            *st = JoinFlow::default();
        }
        return;
    }
    if !character_ready(&sessions, chars) {
        joining.set(nvf_play::joining::Phase::Backdrop);
        st.ready_at = None;
        return;
    }
    let since = *st.ready_at.get_or_insert(now);
    joining.set(nvf_play::joining::Phase::Covered);
    screen.0 = true;
    let busy = loading.as_deref().is_some_and(|l| l.active() || l.server_busy);
    let placed = chars.life.placed;
    if (placed && !busy && now - since >= 0.5) || (!placed && now - since >= JOIN_PLACE_WAIT) {
        info!("online: joining: {} after {:.1} s: playing", if placed { "in its place, the place's state here" } else { "no place from the server: where this game started" }, now - since);
        // The screen is left as it is: `syncing` (the system before this one) has it
        // from the next frame, up until the server's world is here or down at once.
        // Taken down here, it came up again a frame later with its bar back at nothing.
        st.finished = true;
        joining.set(nvf_play::joining::Phase::Playing);
    }
}

/// Whether this player is logged in and has its character (made here, or the server's
/// kept one taken): the server puts it in its place next.
fn character_ready(sessions: &crate::online::Sessions, chars: &crate::online::ServerCharacters) -> bool {
    matches!(sessions.accounts.answered, Some(Ok(_))) && !chars.characters.to_make() && chars.characters.made_or_kept()
}

/// What the join is doing, for the syncing screen's bar (online-server.md §26.91).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(in crate::online) struct Step {
    /// The server's files: checked or started again with (None), or this much fetched.
    pub files: Option<Option<f32>>,
    /// Logged in, and the character made or the server's kept one taken.
    pub character: bool,
    /// The server has put this character in its place.
    pub placed: bool,
    /// The loading screen is up, and it waits for the server's state of the place.
    pub loading: bool,
    pub server_busy: bool,
    /// The server answered the ask for its world here, and its whole presence list came.
    pub answered: bool,
    pub presence: bool,
}

/// The bar's place and words for a [`Step`] (pure, for the tests): steps reached, in the
/// order a join goes through them. The words are NVForever's own.
pub(in crate::online) fn progress_of(s: Step) -> nvf_play::online::downed::SyncingProgress {
    use nvf_play::online::downed::SyncingProgress as P;
    let step = |fraction, label| P { fraction, label, measured: false };
    match s {
        Step { files: Some(Some(f)), .. } => P { fraction: f, label: "Getting the server's files", measured: true },
        Step { files: Some(None), .. } => step(0.05, "Checking the server's files"),
        Step { loading: true, server_busy: true, .. } => step(0.55, "Waiting for the server's world"),
        Step { loading: true, placed: true, .. } => step(0.45, "Loading the area"),
        // The start's own loading screen, before the log-in form.
        Step { loading: true, .. } => step(0.1, "Loading the area"),
        Step { character: false, placed: false, .. } => step(0.2, "Getting your character"),
        Step { placed: false, .. } => step(0.3, "Finding your place"),
        Step { answered: true, presence: true, .. } => step(0.9, "Settling in"),
        Step { answered: true, .. } => step(0.8, "Receiving the world"),
        _ => step(0.68, "Syncing with the server"),
    }
}

/// The syncing screen's bar told how far the join is ([`progress_of`]).
pub(in crate::online) fn sync_progress(
    online_state: Res<OnlineState>, crepl: Res<crate::online::ClientReplication>, chars: Res<crate::online::ServerCharacters>, sessions: Res<crate::online::Sessions>,
    loading: Option<Res<Loading>>,
    screen: Res<SyncingScreen>,
    mut progress: ResMut<nvf_play::online::downed::SyncingProgress>,
) {
    if !screen.0 {
        return;
    }
    let sync = &online_state.plugin_sync;
    let now = progress_of(Step {
        files: sync.busy().then(|| sync.fetched()),
        character: character_ready(&sessions, &chars),
        placed: chars.life.placed,
        loading: loading.as_deref().is_some_and(|l| l.active()),
        server_busy: loading.as_deref().is_some_and(|l| l.server_busy),
        answered: online_state.repl.sync_done.is_some(),
        presence: crepl.presence.complete,
    });
    if *progress != now {
        *progress = now;
    }
}

/// [`join_flow`]'s state.
#[derive(Default)]
pub(in crate::online) struct JoinFlow {
    ready_at: Option<f32>,
    finished: bool,
}

/// How long a ready character waits for the server to place it before it plays where its
/// game started, seconds.
const JOIN_PLACE_WAIT: f32 = 6.0;

/// A trip to another place on an online server (online-server.md 26.4): the loading
/// screen waits ([`nvf_play::loading::Loading::server_busy`]) until the server holds this
/// player there, has the place loaded and has sent its state and its NPCs, and they are
/// heard here; at most [`ARRIVE_GIVE_UP`] (real seconds: the game's clock stands still
/// behind a loading screen).
#[derive(Default)]
pub(in crate::online) struct Arrive {
    /// The place last synced (or played in), and this player's feet a frame before.
    place: Option<Place>,
    feet: Option<[f32; 3]>,
    going: Option<Going>,
    serial: u32,
}

/// A place being arrived in: since when this game has been there, the serial asked, and
/// when the answer came.
#[derive(Clone, Copy)]
struct Going {
    place: Place,
    since: f32,
    digest: bool,
    asked: Option<u32>,
    /// The host's stream the ask went on (`Repl::generation`).
    asked_on: u32,
    answered: Option<f32>,
}

/// Where this player is arriving or arrived, for the rest of the online work.
#[derive(Default)]
pub(in crate::online) struct Arrival {
    /// The place arrived in behind the loading screen that is up: this player's state goes
    /// to the server from there (before, none was sent until the screen was down, and the
    /// server answered about the place left).
    pub at: Option<Place>,
    /// The place the server answered about, when (seconds of `Time`), and its NPCs there.
    pub synced: Option<(Place, f32, HashSet<u32>)>,
}

impl Arrival {
    /// When the server answered about `here`, and its NPCs there.
    pub fn synced_in(&self, here: Option<Place>) -> Option<(f32, &HashSet<u32>)> {
        self.synced.as_ref().filter(|(p, ..)| Some(*p) == here).map(|(_, at, npcs)| (*at, npcs))
    }
}

/// The ask goes this long after this game is in its new place, seconds (its digest first).
const ARRIVE_ASK_AFTER: f32 = 0.05;
/// The longest the loading screen waits for the server's answer, seconds: the server
/// answers once it has the place loaded, however long that takes (§26.6).
const ARRIVE_GIVE_UP: f32 = 30.0;
/// After the answer, the NPCs it listed are waited for this long at most, seconds.
const ARRIVE_NPCS: f32 = 1.2;
/// Serials of these asks start here, apart from the first join's.
const ARRIVE_SERIALS: u32 = 1 << 20;
/// Farther than this in one frame in the same worldspace, behind a loading screen, is a
/// trip too (a fast travel, a script's move).
const ARRIVE_JUMP: f32 = 4000.0;

#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn arrive(
    time: Res<Time<Real>>,
    game_time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut crepl: ResMut<crate::online::ClientReplication>,
    loading: Option<ResMut<Loading>>,
    loc: Option<Res<Location>>,
    player: Option<Res<nvf_play::player::Player>>,
    mut st: Local<Arrive>,
) {
    let crepl = &mut *crepl;
    let Some(mut loading) = loading else { return };
    let online_state = &mut *online_state;
    let online = online_state.server_heard() && online_state.link.as_ref().and_then(|l| l.id()).is_some();
    let here = loc.as_deref().map(place_of);
    let feet = player.as_deref().map(|p| p.feet);
    let (Some(here), Some(feet), true) = (here, feet, online) else {
        st.going = None;
        st.place = here;
        st.feet = feet;
        crepl.arrival = Arrival::default();
        if loading.server_busy {
            loading.server_busy = false;
        }
        return;
    };
    let now = time.elapsed_secs();
    if !loading.active() {
        crepl.arrival.at = None;
    }
    let jumped = matches!(here, Place::Exterior(_)) && st.feet.is_some_and(|f| (f[0] - feet[0]).hypot(f[1] - feet[1]) > ARRIVE_JUMP);
    st.feet = Some(feet);
    let new = st.place != Some(here);
    // A new place, behind a loading screen: its state is asked for. What was heard of the
    // place left is not this one's.
    if loading.active() && ((new && st.going.is_none_or(|g| g.place != here)) || (jumped && st.going.is_none())) {
        st.going = Some(Going { place: here, since: now, digest: false, asked: None, asked_on: 0, answered: None });
        loading.server_busy = true;
        crepl.npcs.clear();
        crepl.unheard.clear();
        crepl.arrival = Arrival { at: Some(here), synced: None };
        info!("online: arriving in {here:?}: the loading screen waits for the server's state of it");
    }
    st.place = Some(here);
    let Some(mut g) = st.going else {
        loading.server_busy = false;
        return;
    };
    let mut done = None;
    if now - g.since >= ARRIVE_GIVE_UP {
        done = Some("gave up waiting for the server's state".to_string());
    } else if let Some(serial) = g.asked.filter(|s| g.answered.is_some() || (online_state.repl.generation == g.asked_on && online_state.repl.sync_failed != Some(*s))) {
        if g.answered.is_none() && online_state.repl.sync_done == Some(serial) {
            g.answered = Some(now);
            let npcs = if online_state.repl.here_in.0 == serial { std::mem::take(&mut online_state.repl.here_in.1) } else { HashSet::new() };
            crepl.arrival.synced = Some((here, game_time.elapsed_secs(), npcs));
        }
        if let (Some(at), Some((_, npcs))) = (g.answered, crepl.arrival.synced_in(Some(here))) {
            let missing = npcs.iter().filter(|r| !crepl.npcs.contains_key(r)).count();
            if missing == 0 || now - at >= ARRIVE_NPCS {
                done = Some(format!("the server's state came ({} NPCs, {missing} not heard)", npcs.len()));
            }
        }
    } else if g.asked.is_some() {
        // Its stream started again, or its snapshot came short (§26.50): asked again.
        info!("online: arriving in {:?}: the ask goes again (the host's stream started again, or its snapshot came short)", g.place);
        g.asked = None;
        g.digest = false;
    } else if !g.digest {
        // What this game holds there from an earlier visit, for the server to set right.
        online_state.repl.digest_now();
        g.digest = true;
    } else if now - g.since >= ARRIVE_ASK_AFTER {
        st.serial = st.serial.wrapping_add(1);
        let serial = ARRIVE_SERIALS + st.serial;
        if let Some(link) = online_state.link.as_ref() {
            for item in repl::pack_effects(&[Effect::Sync { serial, done: false, place: here, feet, count: 0 }], 1000) {
                link.send_reliable(None, item);
            }
        }
        g.asked = Some(serial);
        g.asked_on = online_state.repl.generation;
    }
    st.going = Some(g);
    if let Some(why) = done {
        info!("online: arriving in {:?}: {why} after {:.2} s", g.place, now - g.since);
        st.going = None;
        loading.server_busy = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar's steps come in a join's order and never name less than the one before
    /// (online-server.md §26.91); the files fetched are a measure of their own.
    #[test]
    fn the_bars_steps_rise_through_a_join() {
        let join = [
            Step { loading: true, ..default() },
            Step::default(),
            Step { character: true, ..default() },
            Step { character: true, loading: true, placed: true, ..default() },
            Step { character: true, loading: true, server_busy: true, placed: true, ..default() },
            Step { character: true, placed: true, ..default() },
            Step { character: true, placed: true, answered: true, ..default() },
            Step { character: true, placed: true, answered: true, presence: true, ..default() },
        ];
        let at: Vec<f32> = join.iter().map(|s| progress_of(*s).fraction).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{at:?}");
        assert!(at.iter().all(|f| (0.0..1.0).contains(f)));
        assert!(join.iter().all(|s| !progress_of(*s).measured && !progress_of(*s).label.is_empty()));
        let files = progress_of(Step { files: Some(Some(0.4)), placed: true, answered: true, ..default() });
        assert!(files.measured && files.fraction == 0.4);
        assert!(!progress_of(Step { files: Some(None), ..default() }).measured);
    }

    /// The six cases' client side (online-server.md §26.50): an ask goes again at once when
    /// the area changed during the sync, the host's stream started again, or its snapshot
    /// came short; not otherwise before ASK_AGAIN.
    #[test]
    fn an_ask_goes_again_when_its_answer_cannot_come_whole() {
        let goodsprings = Some(Place::Exterior(0xDA726));
        let saloon = Some(Place::Interior(0x1A2B3));
        let asked = Some((3, 10.0));
        assert!(ask_due(10.0, None, None, goodsprings, false), "the first ask");
        assert!(!ask_due(11.0, asked, goodsprings, goodsprings, false), "waits for its answer");
        assert!(ask_due(10.0 + ASK_AGAIN, asked, goodsprings, goodsprings, false));
        assert!(ask_due(11.0, asked, goodsprings, saloon, false), "the area changed during the sync");
        assert!(!stale_ask(asked, 2, 2, None));
        assert!(stale_ask(asked, 2, 3, None), "the stream started again since the ask");
        assert!(stale_ask(asked, 2, 2, Some(3)), "its snapshot came short");
        assert!(!stale_ask(asked, 2, 2, Some(2)), "an older ask's");
        assert!(!stale_ask(None, 0, 5, Some(1)), "nothing asked");
        assert!(ask_due(10.0 + ASK_AFTER, asked, goodsprings, goodsprings, true));
        assert!(!ask_due(10.1, asked, goodsprings, goodsprings, true), "not every frame");
    }

    #[test]
    fn the_screen_waits_for_the_answer_the_list_and_the_hold() {
        assert!(!ready(100.0, None, true), "no answer");
        assert!(!ready(100.0, Some(99.0), false), "the list not whole");
        assert!(!ready(10.0, Some(9.5), true), "the poses' hold");
        assert!(ready(10.0, Some(9.0), true));
    }
}
