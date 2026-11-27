//! A player's death and respawn on an online server (private fork,
//! docs/design/online-server.md §11.1, D5, phase P7). Co-op keeps its own rule (down,
//! revived by another player, or respawned beside one: `coop::downed`).
//!
//! - **Death.** A client whose player dies tells the server where it fell
//!   (`nvf_coop::repl::Life::Fell`). The server places a body there, a container of its
//!   own world ([`BODY`], an empty duffle bag the data gives: no script, no contents, does
//!   not refill), and tells the client (`Life::Body`), which puts everything its player
//!   carried in it as `coop::stash` puts do (the Pip-Boy, other non-playable items and
//!   quest items stay with it). The body is a shared container like any other: whoever
//!   comes first takes from it. It goes after [`Settings::corpse_minutes`] with what is
//!   left. Nobody revives a player on a server (`coop::downed_body`).
//! - **Respawn.** After [`RESPAWN_AFTER`] seconds the player presses Activate
//!   (`Life::Respawn`); the server answers with where it comes back (`Life::SpawnAt`): the
//!   spawn point of its list nearest where it fell (the first when none is in the same
//!   space), else the server's own place, and the starting kit. The client stands up
//!   there with the kit; its level, perks, skills and quests are as they were.
//! - **Settings** (the server's command line): `--spawn-points <file>` (one reference a
//!   line: an Editor ID or hex FormID, of an XMarker or any placed reference; `#` for
//!   comments), `--start-kit <file>` (`<form> <count>` a line), `--corpse-minutes <n>`
//!   (30 by default).
//!
//! Not yet [design]: choosing the spawn point (§11.1 lets the player choose; the nearest
//! is taken), the first-join list, a body drawn as the character's corpse (a bag stands
//! for it), bodies kept over a server restart. Log: `life: ...`.

use super::Coop;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_coop::repl::{self, Life, Stash};
use nvf_play::loading::TravelRequest;
use nvf_play::Travel;
use std::sync::OnceLock;

/// A player's body: `NVDuffleBagContainerEmpty`, "Duffle Bag", a container with no
/// contents and no script that does not respawn [observed: FalloutNV.esm CONT 0x000FE2F6,
/// `fnvtool sim containers`] [design: the bag stands for the body until one is drawn].
pub const BODY: FormId = FormId(0x000F_E2F6);

/// A dead player can ask to come back after this long (seconds) [design].
pub const RESPAWN_AFTER: f32 = 5.0;

/// The server's settings (module notes), as the command line gave them.
#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// Spawn points as written (Editor IDs or hex FormIDs).
    pub spawn_points: Vec<String>,
    /// The starting kit as written: (form, count).
    pub kit: Vec<(String, i32)>,
    pub corpse_minutes: f32,
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

/// The lines of a settings file: blank lines and `#` comments left out.
fn lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty())
}

/// Read the server's settings (main, at start). Errors name the file and the line.
pub fn set_settings(spawn_points: Option<&std::path::Path>, start_kit: Option<&std::path::Path>, corpse_minutes: f32) -> Result<(), String> {
    let read = |p: &std::path::Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    let spawn_points = match spawn_points {
        Some(p) => lines(&read(p)?).map(str::to_string).collect(),
        None => Vec::new(),
    };
    let mut kit = Vec::new();
    if let Some(p) = start_kit {
        for l in lines(&read(p)?) {
            let mut w = l.split_whitespace();
            let (Some(form), count) = (w.next(), w.next().map(str::parse::<i32>)) else { continue };
            match count {
                None => kit.push((form.to_string(), 1)),
                Some(Ok(n)) if n > 0 => kit.push((form.to_string(), n)),
                _ => return Err(format!("{}: {l:?}: the count is not a whole number above 0", p.display())),
            }
        }
    }
    let _ = SETTINGS.set(Settings { spawn_points, kit, corpse_minutes });
    Ok(())
}

fn settings() -> Settings {
    SETTINGS.get().cloned().unwrap_or(Settings { corpse_minutes: 30.0, ..Default::default() })
}

/// Spawn points and the starting kit as forms.
type Resolved = (Vec<FormId>, Vec<(FormId, i32)>);

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Lives {
    /// The server: bodies (reference, its player's name, when made), and where each
    /// player last fell (by id).
    bodies: Vec<(FormId, String, f32)>,
    fell_at: std::collections::BTreeMap<u8, (u32, [f32; 3])>,
    /// The server: spawn points and kit as forms, resolved once its game runs.
    resolved: Option<Resolved>,
    /// The client: its death was told, its things went to its body, it asked to come
    /// back.
    fell_told: bool,
    emptied: bool,
    asked: bool,
}

impl Lives {
    /// The client asks to come back (`coop::downed_body`, Activate pressed).
    pub(super) fn ask_respawn(&mut self) -> bool {
        !std::mem::replace(&mut self.asked, true)
    }
}

/// Space of a cell: its worldspace for an exterior, itself for an interior.
fn space(world: &fnv_sim::World<'_>, cell: FormId) -> FormId {
    world.placed.world_of(cell).unwrap_or(cell)
}

/// Each frame (module notes).
pub fn lives(
    time: Res<Time>,
    mut coop: ResMut<Coop>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut travel: MessageWriter<TravelRequest>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
) {
    let coop = &mut *coop;
    let heard = std::mem::take(&mut coop.repl.life_in);
    let Some(link) = coop.link.as_ref() else {
        coop.life = Lives::default();
        return;
    };
    let (Some(sim), Some(rt)) = (sim.as_deref_mut(), script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    let now = time.elapsed_secs();
    if super::server() && link.is_host() {
        let st = &mut coop.life;
        let set = settings();
        if st.resolved.is_none() {
            let find = |name: &str| fnv_game::functions::console::form(&rt.game, name).map_err(|e| warn!("life: {name:?} is no form of this load order ({e}): left out"));
            let spawns: Vec<FormId> = set.spawn_points.iter().filter_map(|n| find(n).ok()).filter(|r| sim.world.placed.get(*r).is_some()).collect();
            let kit: Vec<(FormId, i32)> = set.kit.iter().filter_map(|(n, c)| find(n).ok().map(|f| (f, *c))).collect();
            info!("life: {} spawn points (of {} listed), a starting kit of {} stacks, bodies go after {} minutes", spawns.len(), set.spawn_points.len(), kit.len(), set.corpse_minutes);
            st.resolved = Some((spawns, kit));
        }
        let name = |id: u8| coop.peers.get(&id).map(|q| q.name.clone()).unwrap_or_else(|| format!("player {id}"));
        for (id, m) in heard {
            match m {
                Life::Fell { cell, pos, yaw } => {
                    st.fell_at.insert(id, (cell, pos));
                    match sim.world.place(BODY, (cell != 0).then_some(FormId(cell)), pos, [0.0, 0.0, yaw], 1) {
                        Ok(body) => {
                            if let Ok(s) = sim.world.get(body) {
                                s.inventory.get_or_insert_with(fnv_sim::Inventory::new);
                            }
                            st.bodies.push((body, name(id), now));
                            info!("life: {} died in {cell:#010X} at {pos:?}: its body is {body}", name(id));
                            if let Some(store) = coop.characters.store() {
                                store.audit("died", &name(id), &format!("in {cell:#010X} at {:.0} {:.0} {:.0}, body {body}", pos[0], pos[1], pos[2]));
                            }
                            link.send_reliable(Some(id), repl::pack_life(&Life::Body { container: body.0 }));
                        }
                        Err(e) => warn!("life: {} died in {cell:#010X}, but no body can be placed there: {e:?}", name(id)),
                    }
                }
                Life::Respawn => {
                    let (spawns, kit) = st.resolved.clone().unwrap_or_default();
                    let fell = st.fell_at.get(&id).copied();
                    let at = |r: FormId| sim.world.placed.get(r).map(|p| (p.cell, p.pos, p.rot[2]));
                    let nearest = fell.and_then(|(c, p)| {
                        let here = space(&sim.world, FormId(c));
                        spawns
                            .iter()
                            .filter_map(|r| at(*r).map(|a| (*r, a)))
                            .filter(|(_, (cell, _, _))| cell.is_some_and(|c| space(&sim.world, c) == here))
                            .min_by(|a, b| {
                                let d = |q: [f32; 3]| (q[0] - p[0]).hypot(q[1] - p[1]);
                                d(a.1 .1).total_cmp(&d(b.1 .1))
                            })
                    });
                    let point = nearest.or_else(|| spawns.first().and_then(|r| at(*r).map(|a| (*r, a))));
                    let place = match point {
                        Some((r, (cell, pos, yaw))) => cell.map(|c| (c, pos, yaw, rt.game.data.name(r))),
                        None => sim.world.peek(FormId::PLAYER_REF).and_then(|s| Some((s.cell?, s.pos, s.rot[2], "the server's place".to_string()))),
                    };
                    let Some((cell, pos, yaw, what)) = place else {
                        warn!("life: {} asks to come back, and there is nowhere to send it", name(id));
                        continue;
                    };
                    let (world, interior) = match sim.world.placed.world_of(cell) {
                        Some(w) => (w.0, 0),
                        None => (0, cell.0),
                    };
                    info!("life: {} comes back at {what} ({cell} at {pos:?}) with {} stacks", name(id), kit.len());
                    if let Some(store) = coop.characters.store() {
                        store.audit("respawn", &name(id), &format!("at {what} ({cell})"));
                    }
                    let kit = kit.iter().map(|(f, n)| (f.0, *n)).collect();
                    link.send_reliable(Some(id), repl::pack_life(&Life::SpawnAt { world, interior, pos, yaw, kit }));
                }
                _ => {}
            }
        }
        // Bodies that lay their time go, with what is left in them.
        let keep = set.corpse_minutes * 60.0;
        let (old, young): (Vec<_>, Vec<_>) = std::mem::take(&mut st.bodies).into_iter().partition(|(_, _, made)| now - made >= keep);
        st.bodies = young;
        for (body, who, _) in old {
            let left = sim.world.peek(body).and_then(|s| s.inventory.as_ref()).map_or(0, |i| i.len());
            let _ = sim.world.set_deleted(body, true);
            info!("life: {who}'s body {body} goes after {} minutes, {left} stacks left in it", set.corpse_minutes);
        }
    } else if !link.is_host() && super::characters::server_client(coop) {
        let st = &mut coop.life;
        let dead = rt.game.is_dead(FormId::PLAYER_REF);
        if dead && !st.fell_told {
            st.fell_told = true;
            if let Some(s) = sim.world.peek(FormId::PLAYER_REF) {
                let cell = s.cell.map_or(0, |c| c.0);
                info!("life: this player died: the server is told where");
                link.send_reliable(None, repl::pack_life(&Life::Fell { cell, pos: s.pos, yaw: s.rot[2] }));
            }
        }
        if st.asked {
            link.send_reliable(None, repl::pack_life(&Life::Respawn));
            st.asked = false;
            info!("life: this player asks to come back");
        }
        for (_, m) in heard {
            match m {
                // Everything carried goes to the body, as puts (`coop::stash`).
                Life::Body { container } if dead && !st.emptied => {
                    st.emptied = true;
                    let carried: Vec<(FormId, i32)> = sim.world.peek(FormId::PLAYER_REF).and_then(|s| s.inventory.as_ref()).map(|i| i.iter().collect()).unwrap_or_default();
                    let mut moved = 0;
                    for (item, n) in carried {
                        if sim.world.effective_non_playable_biped(item) || sim.world.is_quest_item(item) {
                            continue;
                        }
                        let n = sim.world.remove_item(FormId::PLAYER_REF, item, n).unwrap_or(0);
                        if n > 0 {
                            moved += 1;
                            link.send_reliable(None, repl::pack_stash(&Stash::Put { container, item: item.0, count: n }));
                        }
                    }
                    info!("life: this player's things ({moved} stacks) are left in its body {container:#010X}");
                }
                Life::SpawnAt { world, interior, pos, yaw, kit } => {
                    rt.game.resurrect(FormId::PLAYER_REF, false);
                    for (item, n) in &kit {
                        let _ = sim.world.add_item(FormId::PLAYER_REF, FormId(*item), *n);
                    }
                    travel.write(TravelRequest(Travel { world: (world != 0).then_some(world), interior: (interior != 0).then_some(interior), feet: pos, heading_deg: yaw.to_degrees(), pitch_deg: None }));
                    info!("life: this player comes back ({}) with {} stacks of the starting kit", if interior != 0 { format!("interior {interior:#010X}") } else { format!("worldspace {world:#010X}") }, kit.len());
                    if let Some(c) = corner.as_deref_mut() {
                        c.push("You respawned".into());
                    }
                    coop.downed_at = None;
                    coop.told_respawn = false;
                    st.fell_told = false;
                    st.emptied = false;
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_files_leave_out_comments_and_read_counts() {
        let got: Vec<&str> = lines("# spawns\nGSSpawnMarker\n\n  0x0010AC56  # the locker\n").collect();
        assert_eq!(got, ["GSSpawnMarker", "0x0010AC56"]);
    }
}
