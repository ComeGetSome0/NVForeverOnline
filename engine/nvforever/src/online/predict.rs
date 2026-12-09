//! A player's own movement predicted and reconciled (private fork,
//! docs/design/online-server.md §18.2), on an online server started with `--predict`.
//!
//! - **The client** moves its player at once, as ever, and keeps each physics step's
//!   controller input and where it left the feet (`nvf_play::phys::MoveLog`). It sends the
//!   newest steps (and those just before them again, `net::INPUTS_MAX`) [`SEND_EVERY`]
//!   ([`client`]). Its physics runs at [`RATE`] steps a second, the server's, so a step is
//!   the same step there.
//! - **The server** runs the same steps for that player with the same controller in that
//!   player's area's physics space (`PhysState::remote`, a character of its own, apart from
//!   the NPCs), each asked speed held to [`super::authority::MAX_SPEED`] ([`server`]); the
//!   player's stand-in stands where that character does (`stand_ins`). Every
//!   [`ACK_EVERY`] it answers with where its run put the player and up to which step
//!   (`net::MoveAck`). A jump the steps do not explain (a door, a fast travel, a script's
//!   move, a placement: the player's state in another place, or more than
//!   `authority::TELEPORT` from the character) puts the character where the state says,
//!   through the move check as before.
//! - **Reconciled**: where the server's answer and the client's own step of that number
//!   part by more than [`OFF_BY`], the client takes the server's feet and runs its steps
//!   since again (the replay); a smaller difference stands [design: §18.2 pulls it in over
//!   a few frames; here it is left, the next answer settles it].
//! - **Across a jump** (a door, a fast travel, a script's move): the client forgets its
//!   steps before it (`MoveLog::jumped`), and takes no answer run in another place than
//!   its own (`MoveAck::place`) nor one more than `authority::TELEPORT` from its own step
//!   (the server ran it before it heard of the jump). Before, such an answer put a player
//!   who had just gone through a door at the coordinates of the place it left, inside the
//!   new one: a grey, empty view and a fall until the fall rule put it back (the owner's
//!   online test of 2026-12-01).
//!
//! Without `--predict` nothing of this runs: the player's state says where it is and the
//! server checks it (`authority`). Log: `predict: ...`.

use super::{server as on_server, OnlineState};
use bevy::prelude::*;
use nvf_net::net::{self, InputFrame, MoveAck, Place};
use nvf_play::phys::PhysState;
use nvf_net::sessions::SessionId;
use std::collections::{BTreeMap, VecDeque};

/// The physics steps a second a predicting player and the server both run [design: the
/// game's default, `fnv_phys::PhysParams::dt`].
pub const RATE: u32 = 60;
/// How often a client sends its newest steps (seconds): with each state.
pub const SEND_EVERY: f32 = 1.0 / net::SEND_HZ as f32;
/// How often the server answers a player (seconds) [design: §18.2's 50-100 ms].
pub const ACK_EVERY: f32 = 0.1;
/// How far the server's answer and the client's own step may part before the client
/// takes the server's (game units) [design].
pub const OFF_BY: f32 = 32.0;
/// How far below its own game's feet the server's character of a player may be before the
/// server trusts it no more (game units) [design: more than a step's fall can part them in
/// an answer's time].
pub const FELL_TRUST: f32 = 512.0;
/// Steps a player may have waiting on the server before the oldest go (a client that
/// sends faster than its physics runs).
const QUEUE_MAX: usize = 120;

/// Whether this server predicts its players' movement (`--predict`).
static PREDICT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Note `--predict` (main, at start).
pub fn set_predict(on: bool) {
    let _ = PREDICT.set(on);
}

/// Whether this online server predicts (module notes).
pub fn predicting() -> bool {
    on_server() && PREDICT.get().copied().unwrap_or(false)
}

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Predict {
    /// The server: each player's steps waiting (number, input), the last one run, and
    /// when it was last answered.
    queues: BTreeMap<SessionId, VecDeque<(u32, InputFrame)>>,
    last_run: BTreeMap<SessionId, u32>,
    answered: BTreeMap<SessionId, f32>,
    /// The client: on (its server predicts), when it last sent, and its server's answers.
    pub on: bool,
    sent_at: f32,
    pub(super) acks: Vec<MoveAck>,
    /// Counts for the log: corrections, steps replayed; the server's steps run.
    corrections: u64,
    replayed: u64,
    /// The client: answers not taken across a jump (module notes).
    skipped: u64,
    run: u64,
    told_at: f32,
    /// The server: players whose ground is not loaded yet (their steps wait).
    waiting: std::collections::BTreeSet<SessionId>,
}

impl Predict {
    /// The server heard session `id`'s steps from number `first` on.
    pub(super) fn heard(&mut self, id: SessionId, first: u32, frames: Vec<InputFrame>) {
        let last = self.last_run.get(&id).copied();
        let q = self.queues.entry(id).or_default();
        for (i, f) in frames.into_iter().enumerate() {
            let seq = first.wrapping_add(i as u32);
            let newer_than_run = last.is_none_or(|l| seq.wrapping_sub(l) as i32 > 0);
            let newer_than_queued = q.back().is_none_or(|(b, _)| seq.wrapping_sub(*b) as i32 > 0);
            if newer_than_run && newer_than_queued {
                q.push_back((seq, f));
            }
        }
        while q.len() > QUEUE_MAX {
            q.pop_front();
        }
    }

    /// Forget players that left (a closed session's share, `server::sessions::release`).
    pub(super) fn keep(&mut self, here: impl Fn(SessionId) -> bool) {
        self.queues.retain(|id, _| here(*id));
        self.last_run.retain(|id, _| here(*id));
        self.answered.retain(|id, _| here(*id));
        self.waiting.retain(|id| here(*id));
    }
}

/// The controller input a step asked, as it goes on the wire and back.
pub fn frame_of(i: &fnv_phys::CharacterInput) -> InputFrame {
    InputFrame { velocity: i.velocity, vertical: i.vertical, jump: i.jump, view: i.view }
}

fn input_of(f: &InputFrame) -> fnv_phys::CharacterInput {
    fnv_phys::CharacterInput { velocity: f.velocity, vertical: f.vertical, jump: f.jump, view: f.view }
}

/// An asked horizontal speed held to `most` (units/s).
fn held_to(mut f: InputFrame, most: f32) -> InputFrame {
    let v = f.velocity[0].hypot(f.velocity[1]);
    if v > most {
        f.velocity = [f.velocity[0] * most / v, f.velocity[1] * most / v];
    }
    f
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>().sqrt()
}

/// The server's part (module notes): each player's character run from its steps, and the
/// answers. `space_of` gives a player's place's physics space where the server has it.
pub(super) fn server(online_state: &mut OnlineState, sessions: &nvf_net::sessions::Sessions, phys: &mut PhysState, now: f32, space_of: impl Fn(&PhysState, Place) -> Option<u8>) {
    let Some(link) = online_state.link.as_ref() else { return };
    // The players with a stand-in, by session (the one place a session is turned into its
    // stand-in, `Peers::of`).
    let ids: Vec<SessionId> = sessions.iter().map(|e| e.id).filter(|s| online_state.peers.of(*s).is_some()).collect();
    online_state.predict.keep(|id| ids.contains(&id));
    for key in phys.remote.keys().copied().collect::<Vec<_>>() {
        if !ids.iter().any(|s| s.key() == key) {
            if let Some(c) = phys.remote.remove(&key) {
                phys.world.remove_character(c);
            }
        }
    }
    for &id in &ids {
        let Some(p) = online_state.peers.of(id) else { continue };
        let key = id.key();
        // Only a player that sends its steps (one that does not, a bot or an older game,
        // stands where its state says).
        if !online_state.predict.queues.contains_key(&id) && !online_state.predict.last_run.contains_key(&id) {
            continue;
        }
        let Some(&(_, state)) = p.samples.back() else { continue };
        let Some(space) = space_of(phys, state.place) else { continue };
        let reference = p.actor.map_or(super::PUPPET_REF + u32::from(id.slot()), |a| a.0);
        // Made where its state says, in its area's space.
        if !phys.remote.contains_key(&key) {
            let mut c = phys.world.add_character(reference, fnv_phys::CharacterParams::default(), state.feet);
            c.space = space;
            c.passes_characters = true;
            phys.world.set_actor_space(reference, space);
            info!("predict: player {}'s character made at {:?} (space {space})", id.slot() + 1, state.feet);
            phys.remote.insert(key, c);
        }
        let mut c = phys.remote.remove(&key).expect("just made");
        // A jump its steps do not explain: put where the state says.
        if c.space != space || dist(c.feet, state.feet) > super::authority::TELEPORT {
            c.space = space;
            phys.world.set_actor_space(reference, space);
            phys.world.place_character(&mut c, state.feet);
            online_state.predict.queues.remove(&id);
        }
        let steps: Vec<(u32, InputFrame)> = online_state.predict.queues.get_mut(&id).map(|q| q.drain(..).collect()).unwrap_or_default();
        // No ground loaded under it yet (its area's physics comes in as it arrives; the
        // server has no cells of its own since phase G): its steps are not run, it stands
        // where its state says, and nothing is answered, so its own game goes on with its
        // own steps (a run on no ground fell through the world and took the player down
        // with it, the owner's test of 2026-11-30).
        if !phys.ground_loaded(space, c.feet) {
            if online_state.predict.waiting.insert(id) {
                info!("predict: player {}'s ground is not loaded here yet: its steps wait", id.slot() + 1);
            }
            phys.world.place_character(&mut c, state.feet);
            phys.remote.insert(key, c);
            continue;
        }
        if online_state.predict.waiting.remove(&id) {
            info!("predict: player {}'s ground is loaded: its steps run", id.slot() + 1);
        }
        if !steps.is_empty() {
            phys.world.update_queries();
        }
        for (seq, f) in &steps {
            let f = held_to(*f, super::authority::MAX_SPEED);
            phys.world.move_character(&mut c, input_of(&f));
            online_state.predict.last_run.insert(id, *seq);
            online_state.predict.run += 1;
        }
        // Far below where its own game has it: something gave way here (a cell gone under
        // it): put back where the state says, and not answered.
        if c.feet[2] < state.feet[2] - FELL_TRUST {
            warn!("predict: player {}'s character is {:.0} units below its own game's: put back, not answered", id.slot() + 1, state.feet[2] - c.feet[2]);
            phys.world.place_character(&mut c, state.feet);
            phys.remote.insert(key, c);
            continue;
        }
        // The answer.
        if let Some(&seq) = online_state.predict.last_run.get(&id) {
            let due = online_state.predict.answered.get(&id).is_none_or(|t| now - t >= ACK_EVERY);
            if due {
                link.send_move_ack(id.slot(), MoveAck { seq, place: state.place, feet: c.feet, vertical_speed: c.vertical_speed, grounded: c.grounded, swimming: c.swimming });
                online_state.predict.answered.insert(id, now);
            }
        }
        phys.remote.insert(key, c);
    }
    if now - online_state.predict.told_at >= 60.0 && online_state.predict.run > 0 {
        online_state.predict.told_at = now;
        info!("predict: {} players' characters, {} steps run so far", phys.remote.len(), online_state.predict.run);
    }
}

/// Where the server holds player `id` when it predicts and the player sends its steps
/// (its character's feet), for its stand-in.
pub(super) fn held_feet(p: &Predict, phys: Option<&PhysState>, id: SessionId) -> Option<[f32; 3]> {
    (predicting() && p.last_run.contains_key(&id)).then_some(())?;
    phys?.remote.get(&id.key()).map(|c| c.feet)
}

/// Whether the client takes the server's answer `ack` for its own step that left the feet
/// at `mine`, in its place `here` (module notes): run in the same place, not across a
/// jump, and parted by more than [`OFF_BY`].
fn takes(ack: &MoveAck, mine: [f32; 3], here: Option<Place>) -> bool {
    let d = dist(mine, ack.feet);
    here == Some(ack.place) && d > OFF_BY && d <= super::authority::TELEPORT
}

/// The client's part (module notes): on while its server predicts; the steps sent, the
/// answers taken. `here`: this player's place now.
pub(super) fn client(online_state: &mut OnlineState, phys: &mut PhysState, now: f32, server_predicts: bool, here: Option<Place>) {
    let on = server_predicts && online_state.is_guest();
    if on != online_state.predict.on {
        online_state.predict.on = on;
        phys.move_log.on = on;
        phys.move_log.steps.clear();
        info!("predict: {}", if on { "this server predicts movement: this player's steps go to it" } else { "off" });
    }
    if !on {
        online_state.predict.acks.clear();
        return;
    }
    let Some(link) = online_state.link.as_ref() else { return };
    if now - online_state.predict.sent_at >= SEND_EVERY && !phys.move_log.steps.is_empty() {
        online_state.predict.sent_at = now;
        let newest: Vec<&(u32, fnv_phys::CharacterInput, [f32; 3])> = phys.move_log.steps.iter().rev().take(net::INPUTS_MAX).collect();
        let first = newest.last().map_or(0, |s| s.0);
        let frames: Vec<InputFrame> = newest.iter().rev().map(|s| frame_of(&s.1)).collect();
        link.send_inputs(first, &frames);
    }
    for ack in std::mem::take(&mut online_state.predict.acks) {
        let Some(i) = phys.move_log.steps.iter().position(|s| s.0 == ack.seq) else { continue };
        let mine = phys.move_log.steps[i].2;
        if !takes(&ack, mine, here) {
            if dist(mine, ack.feet) > OFF_BY {
                online_state.predict.skipped += 1;
                if online_state.predict.skipped <= 5 || online_state.predict.skipped.is_power_of_two() {
                    info!("predict: the server's answer to step {} not taken: run in {:?} {:.0} units away, this player is in {here:?} ({} so far)", ack.seq, ack.place, dist(mine, ack.feet), online_state.predict.skipped);
                }
            }
            continue;
        }
        let Some(mut c) = phys.player.take() else { continue };
        phys.world.place_character(&mut c, ack.feet);
        c.vertical_speed = ack.vertical_speed;
        c.grounded = ack.grounded;
        c.swimming = ack.swimming;
        phys.world.update_queries();
        let since: Vec<(u32, fnv_phys::CharacterInput)> = phys.move_log.steps.iter().skip(i + 1).map(|s| (s.0, s.1)).collect();
        for (k, (_, input)) in since.iter().enumerate() {
            phys.world.move_character(&mut c, *input);
            if let Some(s) = phys.move_log.steps.get_mut(i + 1 + k) {
                s.2 = c.feet;
            }
        }
        if let Some(s) = phys.move_log.steps.get_mut(i) {
            s.2 = ack.feet;
        }
        online_state.predict.corrections += 1;
        online_state.predict.replayed += since.len() as u64;
        if online_state.predict.corrections <= 5 || online_state.predict.corrections.is_power_of_two() {
            info!("predict: the server put this player {:.0} units from its own step {}: taken, {} steps run again ({} corrections so far)", dist(mine, ack.feet), ack.seq, since.len(), online_state.predict.corrections);
        }
        phys.player = Some(c);
        phys.drawn_from_here();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_takes_each_step_once_in_order() {
        let mut p = Predict::default();
        let one = SessionId::new(1, 1);
        let f = |x: f32| InputFrame { velocity: [x, 0.0], ..Default::default() };
        p.heard(one, 10, vec![f(1.0), f(2.0), f(3.0)]);
        // Sent again with one more: only the new one is queued.
        p.heard(one, 11, vec![f(2.0), f(3.0), f(4.0)]);
        let q: Vec<u32> = p.queues[&one].iter().map(|s| s.0).collect();
        assert_eq!(q, vec![10, 11, 12, 13]);
        // Run up to 13: older steps heard late are not queued again.
        p.queues.get_mut(&one).unwrap().clear();
        p.last_run.insert(one, 13);
        p.heard(one, 12, vec![f(3.0), f(4.0), f(5.0)]);
        assert_eq!(p.queues[&one].iter().map(|s| s.0).collect::<Vec<_>>(), vec![14]);
    }

    #[test]
    fn an_answer_from_before_a_door_is_not_taken() {
        let inside = Place::Interior(0x104C1C);
        let outside = Place::Exterior(0xDA726);
        let ack = |place, feet| MoveAck { seq: 1, place, feet, vertical_speed: 0.0, grounded: true, swimming: false };
        let mine = [100.0, 200.0, 0.0];
        // The same place, parted: taken.
        assert!(takes(&ack(inside, [200.0, 200.0, 0.0]), mine, Some(inside)));
        // Close enough: left.
        assert!(!takes(&ack(inside, [110.0, 200.0, 0.0]), mine, Some(inside)));
        // Run outdoors while this player has gone in: not taken, however near.
        assert!(!takes(&ack(outside, [200.0, 200.0, 0.0]), mine, Some(inside)));
        // The same place but across a fast travel: not taken.
        assert!(!takes(&ack(outside, [60_000.0, 200.0, 0.0]), mine, Some(outside)));
        // No place known: nothing taken.
        assert!(!takes(&ack(inside, [200.0, 200.0, 0.0]), mine, None));
    }

    #[test]
    fn an_asked_speed_is_held_to_a_runs() {
        let fast = InputFrame { velocity: [3000.0, 4000.0], ..Default::default() };
        let held = held_to(fast, 1000.0);
        assert!((held.velocity[0].hypot(held.velocity[1]) - 1000.0).abs() < 1e-3);
        let slow = InputFrame { velocity: [30.0, 40.0], ..Default::default() };
        assert_eq!(held_to(slow, 1000.0), slow);
    }
}
