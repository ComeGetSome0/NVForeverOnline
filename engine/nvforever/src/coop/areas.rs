//! Co-op replication: players in one game in different places, far apart (overnight
//! item 109) [design: overnight-results `coop-multi-area-feasibility-1108.md`, its step 1
//! and the AI half of step 2].
//!
//! The host's game simulates each guest's surroundings as it does its own while the
//! guest is away from it:
//!
//! - **Scripts, OnLoad and packages**: the cells around each guest are in
//!   `Game::loaded_cells` with the host's (`Game::set_coop_cells`).
//! - **The AI's high process**: the residents there walk, take up their packages and
//!   fight every frame (`Streamer::coop_areas`, `residents::simulated`), on the navmesh:
//!   the host's physics covers its own cells only, so there is no collision there.
//! - **Drawing**: each guest draws its own surroundings (its own streamer), with the
//!   host's actors there where the host's AI has them (`Residents::simulated_undrawn`,
//!   sent on the actor stream as the drawn ones are, `share_npcs`).
//!
//! A guest in the host's drawn cells adds nothing. Doors and fast travel move only the
//! one who uses them; a script moving the host's player takes everyone (`leash`).

use super::*;
use fnv_nav::Space;
use std::collections::BTreeSet;

/// Exterior cells simulated each way from a guest's cell (5 x 5, the script cells of
/// `Game::cells_around`).
const AROUND: i32 = 2;
/// The most interiors an online server holds apart (physics spaces, `fnv_phys`).
const MAX_SPACES: u8 = 30;
/// How often the areas' cost is logged, seconds.
const LOG_EVERY: f32 = 10.0;

/// The host's record of its guests' areas.
#[derive(Default)]
pub(super) struct Areas {
    /// Each guest away from the host: its place and centre cell (exterior grid).
    pub(super) last: Vec<(u8, Place, (i32, i32))>,
    last_log: f32,
    frames: u32,
    frame_secs: f32,
}

/// The host's side, each frame: the guests' surroundings join what it simulates.
#[allow(clippy::type_complexity)]
pub(super) fn coop_areas(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    mut streamer: ResMut<Streamer>,
    (mut script, residents, world, loc): (Option<ResMut<nvf_play::script::ScriptState>>, Option<Res<Residents>>, Option<Res<WorldData>>, Option<Res<Location>>),
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
) {
    let coop = &mut *coop;
    let hosting = coop.link.as_ref().is_some_and(|l| l.is_host());
    let game = script.as_deref_mut().and_then(|s| s.rt.as_mut()).map(|rt| &mut rt.game);
    let (Some(game), Some(world), Some(loc), true) = (game, world, loc, hosting) else {
        if !streamer.coop_areas.is_empty() {
            streamer.coop_areas.clear();
        }
        if let Some(p) = phys.as_deref_mut().filter(|p| !p.extra_centres.is_empty() || !p.extra_interiors.is_empty()) {
            p.extra_centres.clear();
            p.extra_interiors.clear();
            p.extra_worlds.clear();
        }
        return;
    };
    let here = place_of(&loc);
    let mut areas = Vec::new();
    let mut now_list = Vec::new();
    let mut cells = BTreeSet::new();
    for (&id, p) in coop.peers.iter().filter(|(_, p)| !p.lost) {
        let Some((_, s)) = p.samples.back() else { continue };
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
                // In the host's drawn cells: simulated there already. Not on an online
                // server, which draws its players' own squares (`world::server_centres`,
                // P8): that would take the area away as soon as it is drawn.
                if !server() && here == s.place && w == world.world && streamer.interior.is_none() && streamer.loaded.contains_key(&centre) {
                    continue;
                }
                let around = (-AROUND..=AROUND).flat_map(|dx| (-AROUND..=AROUND).map(move |dy| (centre.0 + dx, centre.1 + dy))).collect();
                areas.push(fnv_ai::LoadedArea { space: Space::World(w), cells: around, also: Vec::new() });
                if let Some(c) = game.world.placed.world_grid.get(&FormId(w)).and_then(|g| g.get(&centre)) {
                    cells.insert(*c);
                }
            }
        }
        now_list.push((id, s.place, centre));
    }
    if now_list != coop.areas.last {
        for (id, place, centre) in &now_list {
            if !coop.areas.last.iter().any(|(i, p, c)| i == id && p == place && c == centre) {
                info!("co-op areas: player {} is away from the host, in {}: its surroundings are simulated here", id + 1, place_name(&world, *place, *centre));
            }
        }
        for (id, ..) in coop.areas.last.iter().filter(|(i, ..)| !now_list.iter().any(|(j, ..)| j == i)) {
            info!("co-op areas: player {} is back in the host's area (or gone)", id + 1);
        }
        coop.areas.last = now_list;
    }
    // An online server's physics holds its players' squares outdoors in its worldspace too
    // (P8): their actors get bodies and the real combat there, not `far_combat`'s.
    if let Some(p) = phys.as_deref_mut() {
        let centres: Vec<(i32, i32)> = if server() && p.space == nvf_play::phys::cells::Space::Exterior {
            coop.areas.last.iter().filter_map(|(_, place, c)| matches!(place, Place::Exterior(w) if *w == p.worldspace).then_some(*c)).collect()
        } else {
            Vec::new()
        };
        if p.extra_centres != centres {
            info!("co-op areas: the server's physics holds {} player area(s) besides its own", centres.len());
            p.extra_centres = centres;
        }
        // Its players' interiors, each in a space of its own (P8): a tag kept while the
        // interior is held, the lowest free one for a new one.
        let inside: Vec<u32> = if server() {
            coop.areas.last.iter().filter_map(|(_, place, _)| match place { Place::Interior(c) if p.space != nvf_play::phys::cells::Space::Interior(*c) => Some(*c), _ => None }).collect()
        } else {
            Vec::new()
        };
        let before = p.extra_interiors.len();
        p.extra_interiors.retain(|c, _| inside.contains(c));
        for c in inside {
            if p.extra_interiors.contains_key(&c) {
                continue;
            }
            match (1..=MAX_SPACES).find(|t| !p.extra_interiors.values().any(|u| u == t) && !p.extra_worlds.values().any(|e| e.0 == *t)) {
                Some(t) => {
                    info!("co-op areas: the server's physics holds interior {c:#010X} in space {t}");
                    p.extra_interiors.insert(c, t);
                }
                None => warn!("co-op areas: no space left for interior {c:#010X}: its actors stay simulated undrawn"),
            }
        }
        if p.extra_interiors.len() < before {
            info!("co-op areas: the server's physics holds {} player interior(s)", p.extra_interiors.len());
        }
        // Its players in other worldspaces, each worldspace a space of its own (P8), with
        // their squares: tags from the same pool as the interiors'.
        let mut worlds: BTreeMap<u32, Vec<(i32, i32)>> = BTreeMap::new();
        if server() && p.space == nvf_play::phys::cells::Space::Exterior {
            for (_, place, c) in &coop.areas.last {
                if let Place::Exterior(w) = place {
                    if *w != p.worldspace {
                        worlds.entry(*w).or_default().push(*c);
                    }
                }
            }
        }
        let before = p.extra_worlds.len();
        p.extra_worlds.retain(|w, _| worlds.contains_key(w));
        for (w, centres) in worlds {
            if let Some(e) = p.extra_worlds.get_mut(&w) {
                e.1 = centres;
                continue;
            }
            let used = |t: u8| p.extra_interiors.values().any(|u| *u == t) || p.extra_worlds.values().any(|e| e.0 == t);
            match (1..=MAX_SPACES).find(|t| !used(*t)) {
                Some(t) => {
                    info!("co-op areas: the server's physics holds worldspace {w:#010X} in space {t}");
                    p.extra_worlds.insert(w, (t, centres));
                }
                None => warn!("co-op areas: no space left for worldspace {w:#010X}: its actors stay simulated undrawn"),
            }
        }
        if p.extra_worlds.len() < before {
            info!("co-op areas: the server's physics holds {} other worldspace(s)", p.extra_worlds.len());
        }
    }
    if streamer.coop_areas != areas {
        streamer.coop_areas = areas;
    }
    game.set_coop_cells(cells);
    // The cost: frame time, the process's memory and each area's actors, now and then.
    let a = &mut coop.areas;
    a.frames += 1;
    a.frame_secs += time.delta_secs();
    let now = time.elapsed_secs();
    if now - a.last_log >= LOG_EVERY {
        let undrawn = residents.as_deref().map(|r| r.simulated_undrawn(&world, &streamer)).unwrap_or_default();
        let per: Vec<String> = streamer
            .coop_areas
            .iter()
            .zip(&a.last)
            .map(|(area, (id, place, centre))| {
                let n = undrawn.iter().filter(|x| area.holds(x.2, x.3)).count();
                format!("player {} in {}: {n} actors simulated undrawn", id + 1, place_name(&world, *place, *centre))
            })
            .collect();
        info!(
            "co-op areas: {} away from the host; host frame avg {:.2} ms over {} frames; private memory {} MB; script cells {}{}{}",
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
