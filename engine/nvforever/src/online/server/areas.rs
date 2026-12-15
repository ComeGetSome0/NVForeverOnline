//! Online replication: players in one game in different places, far apart (overnight
//! item 109) [design: overnight-results `online_state-multi-area-feasibility-1108.md`, its step 1
//! and the AI half of step 2].
//!
//! The host's game simulates each guest's surroundings as it does its own while the
//! guest is away from it:
//!
//! - **Scripts, OnLoad and packages**: the cells around each guest are in
//!   `Game::loaded_cells` with the host's (`Game::set_online_cells`).
//! - **The AI's high process**: the residents there walk, take up their packages and
//!   fight every frame (`Streamer::online_areas`, `residents::simulated`), on the navmesh:
//!   the host's physics covers its own cells only, so there is no collision there.
//! - **Drawing**: each guest draws its own surroundings (its own streamer), with the
//!   host's actors there where the host's AI has them (`Residents::simulated_undrawn`,
//!   sent on the actor stream as the drawn ones are, `share_npcs`).
//!
//! A player in cells the server already runs adds nothing. Doors and fast travel move
//! only the one who uses them.

use nvf_net::sessions::SessionId;
use crate::online::*;
use fnv_nav::Space;
use std::collections::BTreeSet;

/// Exterior cells simulated each way from a guest's cell (5 x 5, the script cells of
/// `Game::cells_around`).
const AROUND: i32 = crate::online::AREA_CELLS;
/// The most interiors an online server holds apart (physics spaces, `fnv_phys`).
const MAX_SPACES: u8 = 30;
/// How often the areas' cost is logged, seconds.
const LOG_EVERY: f32 = 10.0;

/// The exterior cells round `centre` a player's area holds ([`AROUND`] each way).
fn around(centre: (i32, i32)) -> BTreeSet<(i32, i32)> {
    (-AROUND..=AROUND).flat_map(|dx| (-AROUND..=AROUND).map(move |dy| (centre.0 + dx, centre.1 + dy))).collect()
}

/// The lowest physics space tag (1 to [`MAX_SPACES`]) not `used`; `None` when all are.
fn free_space(used: impl Fn(u8) -> bool) -> Option<u8> {
    (1..=MAX_SPACES).find(|t| !used(*t))
}

/// The players' squares in worldspaces other than `own`, by worldspace (each held in a
/// physics space of its own).
fn other_worlds<K>(players: &[(K, Place, (i32, i32))], own: u32) -> BTreeMap<u32, Vec<(i32, i32)>> {
    let mut worlds: BTreeMap<u32, Vec<(i32, i32)>> = BTreeMap::new();
    for (_, place, c) in players {
        if let Place::Exterior(w) = place {
            if *w != own {
                worlds.entry(*w).or_default().push(*c);
            }
        }
    }
    worlds
}

/// The host's record of its guests' areas.
#[derive(Default)]
pub(in crate::online) struct Areas {
    /// Each guest away from the host: its place and centre cell (exterior grid).
    pub(in crate::online) last: Vec<(SessionId, Place, (i32, i32))>,
    last_log: f32,
    frames: u32,
    frame_secs: f32,
}

/// The host's side, each frame: the guests' surroundings join what it simulates.
#[allow(clippy::type_complexity)]
pub(in crate::online) fn online_areas(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>, mut srepl: ResMut<crate::online::ServerReplication>, sessions: Res<crate::online::Sessions>,
    mut streamer: ResMut<Streamer>,
    (mut script, residents, world, loc): (Option<ResMut<nvf_play::script::ScriptState>>, Option<Res<Residents>>, Option<Res<WorldData>>, Option<Res<Location>>),
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
) {
    let srepl = &mut *srepl;
    let online_state = &mut *online_state;
    let hosting = online_state.link.as_ref().is_some_and(|l| l.is_host());
    let game = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game);
    let (Some(game), Some(world), Some(loc), true) = (game, world, loc, hosting) else {
        if !streamer.online_areas.is_empty() {
            streamer.online_areas.clear();
            streamer.online_index = Default::default();
        }
        if let Some(p) = phys.as_deref_mut().filter(|p| !p.extra_centres.is_empty() || !p.extra_interiors.is_empty()) {
            p.extra_centres.clear();
            p.extra_interiors.clear();
            p.extra_worlds.clear();
        }
        return;
    };
    let here = place_of(&loc);
    // Where each player stands, for the residents: an actor far from all of them walks on
    // the navmesh, not by physics (`residents::SERVER_PLAYERS`, §26.94).
    if let Ok(mut list) = crate::residents::SERVER_PLAYERS.lock() {
        list.clear();
        list.extend(online_state.peers.slots().filter(|(_, p)| !p.lost).filter_map(|(_, p)| p.samples.back()).map(|(_, s)| {
            let space = match s.place {
                Place::Interior(c) => Space::Interior(c),
                Place::Exterior(w) => Space::World(w),
            };
            (space, s.feet)
        }));
    }
    let mut areas = Vec::new();
    let mut now_list = Vec::new();
    let mut cells = BTreeSet::new();
    for (slot, p) in online_state.peers.slots().filter(|(_, p)| !p.lost) {
        let (Some((_, s)), Some(id)) = (p.samples.back(), sessions.session(slot)) else { continue };
        let centre = fnv_world::cell_of(s.feet[0], s.feet[1]);
        match s.place {
            Place::Interior(c) => {
                if here == s.place {
                    continue;
                }
                areas.push(fnv_ai::LoadedArea { space: Space::Interior(c), cells: Default::default(), also: Vec::new() });
                cells.insert(FormId(c));
            }
            Place::Exterior(w) => {
                // Every player's area, also in the start place's drawn cells: the server
                // draws its players' own squares (`world::server_centres`, P8).
                areas.push(fnv_ai::LoadedArea { space: Space::World(w), cells: around(centre), also: Vec::new() });
                if let Some(c) = game.world.placed.world_grid.get(&FormId(w)).and_then(|g| g.get(&centre)) {
                    cells.insert(*c);
                }
            }
        }
        now_list.push((id, s.place, centre));
    }
    if now_list != srepl.areas.last {
        for (id, place, centre) in &now_list {
            if !srepl.areas.last.iter().any(|(i, p, c)| i == id && p == place && c == centre) {
                info!("online areas: player {} is away from the host, in {}: its surroundings are simulated here", id.slot() + 1, place_name(&world, *place, *centre));
            }
        }
        for (id, ..) in srepl.areas.last.iter().filter(|(i, ..)| !now_list.iter().any(|(j, ..)| j == i)) {
            info!("online areas: player {} is back in the host's area (or gone)", id.slot() + 1);
        }
        srepl.areas.last = now_list;
    }
    // An online server's physics holds its players' squares outdoors in its worldspace too
    // (P8): their actors get bodies and the real combat there, not `far_combat`'s.
    if let Some(p) = phys.as_deref_mut() {
        // Its actors' characters come and go without a broad-phase refresh each (§26.97;
        // test aid `NVF_SERVER_EAGER_BODIES` keeps the refreshes, to compare).
        static LAZY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        p.world.set_lazy_characters(crate::online::server() && *LAZY.get_or_init(|| nvf_play::online_aid("NVF_SERVER_EAGER_BODIES").is_none()));
        let centres: Vec<(i32, i32)> = if p.space == nvf_play::phys::cells::Space::Exterior {
            srepl.areas.last.iter().filter_map(|(_, place, c)| matches!(place, Place::Exterior(w) if *w == p.worldspace).then_some(*c)).collect()
        } else {
            Vec::new()
        };
        if p.extra_centres != centres {
            info!("online areas: the server's physics holds {} player area(s) besides its own", centres.len());
            p.extra_centres = centres;
        }
        // Its players' interiors, each in a space of its own (P8): a tag kept while the
        // interior is held, the lowest free one for a new one.
        let inside: Vec<u32> = srepl.areas.last.iter().filter_map(|(_, place, _)| match place { Place::Interior(c) if p.space != nvf_play::phys::cells::Space::Interior(*c) => Some(*c), _ => None }).collect();
        let before = p.extra_interiors.len();
        p.extra_interiors.retain(|c, _| inside.contains(c));
        for c in inside {
            if p.extra_interiors.contains_key(&c) {
                continue;
            }
            match free_space(|t| p.extra_interiors.values().any(|u| *u == t) || p.extra_worlds.values().any(|e| e.0 == t)) {
                Some(t) => {
                    info!("online areas: the server's physics holds interior {c:#010X} in space {t}");
                    p.extra_interiors.insert(c, t);
                }
                None => warn!("online areas: no space left for interior {c:#010X}: its actors stay simulated undrawn"),
            }
        }
        if p.extra_interiors.len() < before {
            info!("online areas: the server's physics holds {} player interior(s)", p.extra_interiors.len());
        }
        // Its players in other worldspaces, each worldspace a space of its own (P8), with
        // their squares: tags from the same pool as the interiors'.
        let worlds = if p.space == nvf_play::phys::cells::Space::Exterior { other_worlds(&srepl.areas.last, p.worldspace) } else { BTreeMap::new() };
        let before = p.extra_worlds.len();
        p.extra_worlds.retain(|w, _| worlds.contains_key(w));
        for (w, centres) in worlds {
            if let Some(e) = p.extra_worlds.get_mut(&w) {
                e.1 = centres;
                continue;
            }
            let used = |t: u8| p.extra_interiors.values().any(|u| *u == t) || p.extra_worlds.values().any(|e| e.0 == t);
            match free_space(used) {
                Some(t) => {
                    info!("online areas: the server's physics holds worldspace {w:#010X} in space {t}");
                    p.extra_worlds.insert(w, (t, centres));
                }
                None => warn!("online areas: no space left for worldspace {w:#010X}: its actors stay simulated undrawn"),
            }
        }
        if p.extra_worlds.len() < before {
            info!("online areas: the server's physics holds {} other worldspace(s)", p.extra_worlds.len());
        }
    }
    if streamer.online_areas != areas {
        streamer.online_index = crate::residents::AreaIndex::of(&areas);
        streamer.online_areas = areas;
    }
    // The interiors a player waiting for its place's state (`replication`) may be answered
    // about: loaded, and everyone present there in the actor stream.
    srepl.stream.inside_ready.clear();
    if srepl.stream.sync_waits() {
        let sent: std::collections::HashSet<u32> = srepl.stream.host_npcs.iter().map(|n| n.reference).collect();
        for (_, place, _) in &srepl.areas.last {
            let Place::Interior(c) = *place else { continue };
            let cell = nvf_play::phys::cells::PhysCell::Interior(c);
            // With every physics space taken the interior is simulated undrawn: nothing of
            // it is loaded, and its actors in the stream are all there is to wait for.
            let apart = phys.as_deref().is_none_or(|p| p.extra_interiors.contains_key(&c) || free_space(|t| p.extra_interiors.values().any(|u| *u == t) || p.extra_worlds.values().any(|e| e.0 == t)).is_some());
            let loaded = !apart || (streamer.extra_interiors.contains_key(&c) && phys.as_deref().is_none_or(|p| p.cells.contains_key(&cell)));
            if loaded && residents.as_deref().is_none_or(|r| r.present_in(c).all(|x| sent.contains(&x))) {
                srepl.stream.inside_ready.insert(c);
            }
        }
        // The start place's own interior (a server started indoors).
        if let Place::Interior(c) = here {
            if phys.as_deref().is_none_or(|p| p.loading_done()) {
                srepl.stream.inside_ready.insert(c);
            }
        }
    }
    game.set_online_cells(cells);
    // The cost: frame time, the process's memory and each area's actors, now and then.
    let a = &mut srepl.areas;
    a.frames += 1;
    a.frame_secs += time.delta_secs();
    let now = time.elapsed_secs();
    if now - a.last_log >= LOG_EVERY {
        let undrawn = residents.as_deref().map(|r| r.simulated_undrawn(&world, &streamer)).unwrap_or_default();
        let per: Vec<String> = streamer
            .online_areas
            .iter()
            .zip(&a.last)
            .map(|(area, (id, place, centre))| {
                let n = undrawn.iter().filter(|x| area.holds(x.2, x.3)).count();
                format!("player {} in {}: {n} actors simulated undrawn", id.slot() + 1, place_name(&world, *place, *centre))
            })
            .collect();
        info!(
            "online areas: {} away from the host; host frame avg {:.2} ms over {} frames; private memory {} MB; script cells {}{}{}",
            per.len(),
            1000.0 * a.frame_secs / a.frames.max(1) as f32,
            a.frames,
            private_mb().map_or("?".into(), |m| m.to_string()),
            game.loaded_cells.len(),
            if per.is_empty() { "" } else { "; " },
            per.join("; ")
        );
        a.last_log = now;
        a.frames = 0;
        a.frame_secs = 0.0;
    }
}

fn place_name(world: &WorldData, place: Place, centre: (i32, i32)) -> String {
    match place {
        Place::Interior(c) => crate::nav::space_name(world, Space::Interior(c)),
        Place::Exterior(w) => format!("{} cell {:?}", crate::nav::space_name(world, Space::World(w)), centre),
    }
}

/// This process's private bytes, MB.
#[cfg(windows)]
pub(crate) fn private_mb() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: a zeroed counters struct of the size given, filled by the call for this
    // process's own pseudo handle.
    let mut c: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
    let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb) };
    (ok != 0).then_some(c.PrivateUsage as u64 >> 20)
}

#[cfg(not(windows))]
pub(crate) fn private_mb() -> Option<u64> {
    None
}

impl Areas {
    /// A closed session's share (`server::sessions::release`).
    pub(in crate::online) fn forget(&mut self, session: SessionId) {
        self.last.retain(|(id, _, _)| *id != session);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A player's area is the 5 x 5 cells round its own.
    #[test]
    fn an_area_is_the_cells_round_a_player() {
        let a = around((3, -2));
        assert_eq!(a.len(), 25);
        assert!(a.contains(&(1, -4)) && a.contains(&(5, 0)) && !a.contains(&(6, 0)));
    }

    /// Space tags: the lowest free one, none once every one is taken.
    #[test]
    fn spaces_are_dealt_lowest_first() {
        assert_eq!(free_space(|_| false), Some(1));
        assert_eq!(free_space(|t| t <= 3 || t == 5), Some(4));
        assert_eq!(free_space(|_| true), None);
    }

    /// Players in another worldspace are grouped by it; those in the server's own and
    /// indoors are not.
    #[test]
    fn other_worldspaces_are_grouped() {
        let own = 0xDA726;
        let players = [(1, Place::Exterior(own), (0, 0)), (2, Place::Exterior(0x10), (4, 4)), (3, Place::Exterior(0x10), (-1, 2)), (4, Place::Interior(0x1234), (0, 0)), (5, Place::Exterior(0x20), (9, 9))];
        let w = other_worlds(&players, own);
        assert_eq!(w.len(), 2);
        assert_eq!(w[&0x10], vec![(4, 4), (-1, 2)]);
        assert_eq!(w[&0x20], vec![(9, 9)]);
    }
}
