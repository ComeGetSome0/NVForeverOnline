//! Beside the server's start place on joining, when the server put the player nowhere
//! itself (overnight item 152, 2026-11-10; owner bug 2026-11-15) [design].
//!
//! **Joining.** An online server's player is never brought to the server's start place,
//! which is no player's (online-server.md §20): one the server placed nowhere stays where
//! its own game started it. Otherwise (a host that plays), the player is taken beside the
//! host once, under the syncing screen
//! (`super::syncing` holds its ask until the trip is done), as soon as it is marked a
//! guest (`nvf_play::save::SoloBase`) and the host has stood in its place for
//! [`HOST_SETTLED`]. A player already within [`ALREADY_NEAR`] of it stays where it is.
//!
//! Log: `co-op: joined: beside the host at …`, `co-op: joined: already beside the host`.

use super::{at_main_menu, place_of, Coop};
use bevy::prelude::*;
use nvf_coop::net::Place;
use nvf_play::loading::{Loading, TravelRequest};
use nvf_play::player::Player;
use nvf_play::{Location, Travel};

/// A joining guest this near the host (units across, in its place) is not moved
/// [design: well within sight; the leash's step-out puts it beside the host].
const ALREADY_NEAR: f32 = 1000.0;

/// The host must have stood in its place this long (seconds) before a guest is brought
/// to it: the host's own reload puts it there behind a loading screen.
const HOST_SETTLED: f32 = 2.0;

/// Whether the trip beside the host may go now (pure, for the tests).
fn ready(guest: bool, kept: bool, host_lost: bool, loading: bool, host_here_since: Option<f32>, now: f32) -> bool {
    guest && kept && !host_lost && !loading && host_here_since.is_some_and(|t| now - t >= HOST_SETTLED)
}

/// Whether a guest at `mine` (its place and feet) is beside the host already (pure).
fn already_near(mine: Option<(Place, [f32; 3])>, host: Place, host_feet: [f32; 3]) -> bool {
    mine.is_some_and(|(p, f)| p == host && (f[0] - host_feet[0]).hypot(f[1] - host_feet[1]) <= ALREADY_NEAR)
}

/// What the joining trip keeps: whether this link was taken beside the host.
#[derive(Default)]
pub(super) struct Trip {
    done: bool,
}

/// A guest, each time this run is welcomed by a host: beside the host, once (module
/// notes).
#[allow(clippy::too_many_arguments)]
pub(super) fn rejoin_host(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    loading: Option<Res<Loading>>,
    main_menu: Option<Res<nvf_play::main_menu::MainMenu>>,
    solo: Option<Res<nvf_play::save::SoloBase>>,
    (loc, player): (Option<Res<Location>>, Option<Res<Player>>),
    mut travel: MessageWriter<TravelRequest>,
    mut trip: Local<Trip>,
) {
    // Each new link (a join, or a join again after leaving) makes one trip.
    let welcomed = coop.is_guest() && coop.link.as_ref().and_then(|l| l.id()).is_some();
    if !welcomed {
        trip.done = false;
        coop.join_trip = false;
        return;
    }
    if trip.done {
        return;
    }
    coop.join_trip = true;
    if at_main_menu(main_menu.as_deref()) {
        return;
    }
    let now = time.elapsed_secs();
    let since = coop.host_place.map(|(_, t)| t);
    if !ready(coop.is_guest(), solo.is_some(), coop.host_lost, loading.is_some_and(|l| l.active()), since, now) {
        return;
    }
    let Some(host) = coop.host else { return };
    trip.done = true;
    coop.join_trip = false;
    // An online server put this player where it is (`coop::life`): not moved again (the
    // owner's online test of 2026-11-28: a player back in the saloon was taken out to the
    // server's ghost).
    if coop.life.placed {
        info!("co-op: joined: the server placed this player: not moved beside the host");
        return;
    }
    // An online server has no player to stand beside (online-server.md §20): one it placed
    // nowhere (no first-join point, no kept place) stays where its own game started it.
    if super::host_is_server(&coop) {
        info!("co-op: joined: the server placed this player nowhere: it stays where this game started");
        return;
    }
    let mine = loc.as_deref().map(place_of).zip(player.as_deref().map(|p| p.feet));
    if already_near(mine, host.place, host.feet) {
        info!("co-op: joined: already beside the host at {:?}: not moved", host.place);
        return;
    }
    // Each guest its own place beside the host ([`beside_slot`], item 154).
    let feet = beside_slot(host.feet, host.yaw, coop.link.as_ref().and_then(|l| l.id()).unwrap_or(1));
    let (world, interior) = match host.place {
        Place::Interior(c) => (None, Some(c)),
        Place::Exterior(w) => (Some(w), None),
    };
    let from = mine.map_or_else(|| "nowhere yet".to_string(), |(p, f)| format!("{p:?} ({:.0}, {:.0}, {:.0})", f[0], f[1], f[2]));
    info!("co-op: joined: beside the host at {:?} {feet:?} (from {from})", host.place);
    travel.write(TravelRequest(Travel { world, interior, feet, heading_deg: host.yaw.to_degrees(), pitch_deg: None }));
    coop.last_leash = Some(now);
}

/// How far to the host's right a guest is put (game units).
const BESIDE: f32 = 72.0;

/// Where guest `slot` (its player id, 1..=`MAX_GUESTS`) is put beside the host: a 3 x 2
/// grid one [`BESIDE`] apart round the host's feet, so with 5 guests (the 6-player lobby)
/// nobody stands more than one step and a diagonal (about 102 units) away. A row of 5 out
/// to one side reached 216 units, through the walls of a tight interior (Doc Mitchell's
/// house, the Lucky 38 elevator) [design]. Slots 1-2 are right and left, as before;
/// 3-4 behind those, 5 straight behind.
pub(crate) fn beside_slot(feet: [f32; 3], yaw: f32, slot: u8) -> [f32; 3] {
    let (side, back) = match slot.max(1) {
        1 => (1.0, 0.0),
        2 => (-1.0, 0.0),
        3 => (1.0, 1.0),
        4 => (-1.0, 1.0),
        5 => (0.0, 1.0),
        // More players: further rows behind.
        n => (if n.is_multiple_of(2) { -1.0 } else { 1.0 }, f32::from(n.div_ceil(3))),
    };
    let right = yaw + std::f32::consts::FRAC_PI_2;
    let (r, b) = (BESIDE * side, BESIDE * back);
    [feet[0] + right.sin() * r - yaw.sin() * b, feet[1] + right.cos() * r - yaw.cos() * b, feet[2]]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goes_once_the_host_has_settled() {
        // Not before the guest's game is kept, the host is heard and has settled.
        assert!(!ready(true, false, false, false, Some(0.0), 10.0));
        assert!(!ready(true, true, false, false, None, 10.0));
        assert!(!ready(true, true, false, false, Some(9.0), 10.0));
        assert!(ready(true, true, false, false, Some(8.0), 10.0));
        // Not while this game loads, nor with a lost host, nor on the host.
        assert!(!ready(true, true, false, true, Some(0.0), 10.0));
        assert!(!ready(true, true, true, false, Some(0.0), 10.0));
        assert!(!ready(false, true, false, false, Some(0.0), 10.0));
    }

    #[test]
    fn a_guest_elsewhere_is_taken_to_the_host() {
        let strip = Place::Exterior(0x0013_B308);
        let host = [100.0, 200.0, 0.0];
        // Another worldspace, or an interior: taken.
        assert!(!already_near(Some((Place::Exterior(0x3C), host)), strip, host));
        assert!(!already_near(Some((Place::Interior(0x0010_4C6A), host)), strip, host));
        // Same worldspace, far: taken; near: stays.
        assert!(!already_near(Some((strip, [5000.0, 200.0, 0.0])), strip, host));
        assert!(already_near(Some((strip, [400.0, 600.0, 0.0])), strip, host));
        // Its place not known yet: taken.
        assert!(!already_near(None, strip, host));
    }
}
