//! What the scripts' actors are like, and the routes they walk (`nvf.world.manner`,
//! docs/design/online-server.md §26.280).
//!
//! An actor made at run time goes by a package "near editor location", which for it is
//! where it was made (`fnv_ai::goal::editor_place_of`). A route moves that place: once the
//! actor stands at it for its time, the place is the next spot, and its package is taken up
//! afresh. So it walks there as any actor on a Travel does, through doors too, and a
//! talk, a fight or a flight comes before the route and is followed by it.

use bevy::prelude::*;
use fnv_game::ai::AiPhase;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// How near the spot it stands there (units): two who meet at one do not stand in each
/// other [design].
const NEAR: f32 = 128.0;
/// One that stands further off found no way: after so many seconds it goes on to the
/// next spot [design].
const LOST: f32 = 30.0;
/// How often they are looked at, seconds [design].
const EVERY: f32 = 0.5;

/// A spot: its cell and place there.
pub(super) type Post = (Option<FormId>, [f32; 3]);

/// The spot `(worldspace, interior, place, heading)` of a script as a reference made there
/// has it.
pub(super) fn post(rt: &nvf_play::script::Runtime, (world, interior, pos, _): (u32, u32, [f32; 3], f32)) -> Result<Post, String> {
    if interior != 0 {
        return Ok((Some(FormId(interior)), pos));
    }
    let grid = rt.game.world.placed.world_grid.get(&FormId(world)).ok_or("no such worldspace")?;
    let cell = grid.get(&fnv_world::cell_of(pos[0], pos[1])).copied().ok_or("no cell there")?;
    Ok((Some(cell), pos))
}

#[derive(Debug, Clone, PartialEq)]
struct Beat {
    posts: Vec<Post>,
    wait: f32,
    /// The one it is at or on its way to.
    at: usize,
    /// It stands since then.
    since: Option<f32>,
}

impl Beat {
    /// The next spot, when it is time to go there: `feet` is where it is, `stands` that it
    /// neither walks nor is busy.
    fn next(&mut self, feet: [f32; 3], stands: bool, now: f32) -> Option<Post> {
        if !stands {
            self.since = None;
            return None;
        }
        let since = *self.since.get_or_insert(now);
        let (_, to) = self.posts[self.at];
        let there = (feet[0] - to[0]).hypot(feet[1] - to[1]) <= NEAR && (feet[2] - to[2]).abs() <= NEAR;
        if now - since < if there { self.wait } else { LOST } {
            return None;
        }
        self.since = None;
        self.at = (self.at + 1) % self.posts.len();
        Some(self.posts[self.at])
    }
}

#[derive(Default)]
pub(super) struct Beats {
    of: BTreeMap<FormId, Beat>,
    looked: f32,
}

/// Set what `actor` is like; `posts` are the spots of its manner's route. One whose route
/// did not change goes on along it.
pub(super) fn set(beats: &mut Beats, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, actor: FormId, m: &nvf_lua::Manner, posts: &[Post]) {
    if sim.world.peek(actor).is_none_or(|s| s.deleted()) {
        return;
    }
    let e = rt.game.extra.entry(actor).or_default();
    e.level = m.level.map(i32::from);
    e.full_health = m.health.map(f64::from);
    e.keeps_things = m.keeps;
    if posts.len() < 2 {
        beats.of.remove(&actor);
        return;
    }
    let beat = Beat { posts: posts.to_vec(), wait: m.wait, at: 0, since: None };
    match beats.of.get_mut(&actor) {
        Some(b) if b.posts == beat.posts => b.wait = beat.wait,
        _ => {
            send(sim, rt, actor, beat.posts[0]);
            beats.of.insert(actor, beat);
        }
    }
}

/// Its package's place is `to` from now on.
fn send(sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, actor: FormId, to: Post) {
    if let Ok(s) = sim.world.get(actor) {
        if s.made_at != Some(to) {
            s.made_at = Some(to);
            rt.game.extra.entry(actor).or_default().ai_reset = true;
        }
    }
}

impl Beats {
    /// Whoever has stood at its spot for its time goes on to the next. Only those the AI
    /// runs near a player are told apart from ones that walk: the others wait.
    pub(super) fn step(&mut self, sim: &mut nvf_play::sim::SimState, rt: &mut nvf_play::script::Runtime, now: f32) {
        if self.of.is_empty() || now - self.looked < EVERY {
            return;
        }
        self.looked = now;
        let game = &rt.game;
        self.of.retain(|r, _| sim.world.peek(*r).is_some_and(|s| !s.deleted()) && !game.is_dead(*r));
        let talks: Vec<FormId> = game.personal_talkers().into_iter().filter_map(|p| game.conversation_of(p)).map(|c| c.actor).collect();
        let mut go = Vec::new();
        for (r, b) in &mut self.of {
            let Some(s) = sim.world.peek(*r) else { continue };
            let calm = !game.awareness.actors.get(r).is_some_and(|a| a.state.in_combat()) && !talks.contains(r);
            let stands = calm && game.extra.get(r).and_then(|e| e.ai_phase) == Some(AiPhase::There);
            if let Some(to) = b.next(s.pos, stands, now) {
                debug!("beats: {r} goes on to its spot {} of {}", b.at + 1, b.posts.len());
                go.push((*r, to));
            }
        }
        for (r, to) in go {
            send(sim, rt, r, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §26.280: it waits its time at each spot, goes round again, and one that cannot get
    /// to a spot goes on after a while; walking, a talk or a fight stops the clock.
    #[test]
    fn a_route_goes_on_from_spot_to_spot_and_round() {
        let cell = Some(FormId(0x0100_0800));
        let at = |x: f32| (cell, [x, 0.0, 0.0]);
        let mut b = Beat { posts: vec![at(0.0), at(1000.0), at(2000.0)], wait: 10.0, at: 0, since: None };
        assert_eq!(b.next([20.0, 0.0, 0.0], true, 1.0), None);
        assert_eq!(b.next([20.0, 0.0, 0.0], true, 10.0), None);
        assert_eq!(b.next([20.0, 0.0, 0.0], true, 11.0), Some(at(1000.0)));
        // On its way, then spoken to at the spot: the wait begins after that.
        assert_eq!(b.next([500.0, 0.0, 0.0], false, 30.0), None);
        assert_eq!(b.next([990.0, 0.0, 0.0], true, 40.0), None);
        assert_eq!(b.next([990.0, 0.0, 0.0], false, 45.0), None);
        assert_eq!(b.next([990.0, 0.0, 0.0], true, 51.0), None);
        assert_eq!(b.next([990.0, 0.0, 0.0], true, 61.0), Some(at(2000.0)));
        // No way there: it stands where it is, and turns back at last.
        assert_eq!(b.next([1200.0, 0.0, 0.0], true, 70.0), None);
        assert_eq!(b.next([1200.0, 0.0, 0.0], true, 99.0), None);
        assert_eq!(b.next([1200.0, 0.0, 0.0], true, 100.0), Some(at(0.0)));
    }
}
