//! One fall for every game (docs/design/online-server.md §26.303): the bodies another game
//! has fall are drawn after its fall, not after one of this game's own.
//!
//! - **Who has a body fall**: the server its world's actors (`server::replication::falls_out`),
//!   each player's game its own body, dead or knocked down ([`own_fall_out`]: that player's
//!   view hangs on it). They tell the others where the body's bones are some fifteen times a
//!   second (`net::Msg::Falls`).
//! - **Here** ([`falls_in`]): what is heard is played [`BEHIND`] late, so that a packet late
//!   or lost leaves no hole, blended between two poses, and this game's ragdoll of the body
//!   is drawn to it (`PhysWorld::steer_ragdoll`): it still lies on this game's ground and
//!   is pushed by nothing else.
//! - **At rest**: the pose the body comes to rest in is sent for sure (an actor's as
//!   `repl::Value::Pose`, a player's repeated). Once the fall is played, the body is drawn
//!   there and laid exactly so (`replication::corpses_in`).
//! - A body nothing is heard of falls by itself, as before.

use super::*;
use fnv_collide::Iso;
use nvf_net::net::{PlayerId, NOBODY};
use nvf_net::repl::{Fall, PoseBone};
use std::collections::{HashMap, VecDeque};

/// How far behind the newest word a fall is played (milliseconds) [design: two of its
/// poses apart, 67 ms each, less what the link shakes].
const BEHIND: f64 = 120.0;
/// Nothing newer heard for this long past the last pose (milliseconds), the body falls on
/// by itself.
const SILENT: f64 = 500.0;
/// The longest a body is drawn to its resting pose before it is put there
/// (milliseconds), and how near every bone is by then for that (game units).
const LANDING: f64 = 600.0;
const LANDED: f32 = 1.0;
/// A resting pose heard for a body with no ragdoll here waits this long for one
/// (milliseconds): its death may not be heard yet.
const NO_BODY: f64 = 1000.0;
/// A fall with nothing more to come is forgotten after this long (milliseconds).
const FORGET: f64 = 30_000.0;
/// A clock this much off what it was is another one (milliseconds).
const CLOCK_JUMP: f64 = 5000.0;
/// Two resting poses this near (game units, every bone) are one.
const SAME_REST: f32 = 0.5;

type Pose = Vec<Option<Iso>>;

/// The falls heard here, by the reference of the body they are of.
#[derive(Resource, Default)]
pub(in crate::online) struct Falls {
    tracks: HashMap<u32, Track>,
    /// Per game heard ([`NOBODY`]: the server): this game's clock less that game's at the
    /// quickest packet so far.
    clocks: HashMap<PlayerId, f64>,
    /// Bodies that played their fall to the end: to be laid in these poses.
    pub(super) landed: Vec<(u32, Vec<Option<PoseBone>>)>,
}

/// One body's fall as heard.
struct Track {
    from: PlayerId,
    /// The poses by when they are to be shown (this game's clock), the oldest first.
    frames: VecDeque<(f64, Pose)>,
    /// Where it comes to rest, once told, and when.
    rest: Option<(Vec<Option<PoseBone>>, Pose, f64)>,
    /// Since when it is drawn to its resting pose.
    landing: Option<f64>,
    /// When the last word of it came.
    heard: f64,
}

/// What a [`Track`] asks of its body now.
#[derive(Debug, PartialEq)]
enum Step {
    /// Drawn to this pose.
    To(Pose),
    /// Nothing known: it falls by itself.
    Loose,
    /// Laid in its resting pose.
    Lay,
}

impl Track {
    fn new(from: PlayerId, now: f64) -> Track {
        Track { from, frames: VecDeque::new(), rest: None, landing: None, heard: now }
    }

    /// A pose to be shown at `t`. After a silence it is another fall (a corpse shot again).
    fn hear(&mut self, t: f64, pose: Pose, now: f64) {
        self.heard = now;
        if self.frames.back().is_some_and(|(last, _)| t - last > SILENT) {
            self.frames.clear();
            self.rest = None;
        }
        // Late packets go to their place; a pose heard twice counts once.
        let i = self.frames.partition_point(|(at, _)| *at < t);
        if self.frames.get(i).is_none_or(|(at, _)| *at > t) {
            self.frames.insert(i, (t, pose));
        }
        self.landing = None;
    }

    /// What the body, whose bones are at `body` now, is to do.
    fn step(&mut self, body: &[Option<[f32; 3]>], now: f64) -> Step {
        let at = now - BEHIND;
        while self.frames.len() > 1 && self.frames[1].0 <= at {
            self.frames.pop_front();
        }
        let wait = if self.rest.is_some() { 0.0 } else { SILENT };
        if self.frames.back().is_some_and(|(last, _)| at <= last + wait) {
            return Step::To(match (&self.frames[0], self.frames.get(1)) {
                ((ta, a), Some((tb, b))) => blend(a, b, ((at - ta) / (tb - ta).max(1e-3)).clamp(0.0, 1.0) as f32),
                ((_, a), None) => a.clone(),
            });
        }
        let Some((_, rest, _)) = &self.rest else { return Step::Loose };
        let since = *self.landing.get_or_insert(now);
        let far = body.iter().zip(rest).filter_map(|(b, r)| Some(Vec3::from((*b)?).distance(Vec3::from((*r)?.translation)))).fold(0.0, f32::max);
        if far <= LANDED || now - since >= LANDING {
            Step::Lay
        } else {
            Step::To(rest.clone())
        }
    }
}

/// The pose `f` of the way from `a` to `b`.
fn blend(a: &Pose, b: &Pose, f: f32) -> Pose {
    a.iter()
        .zip(b)
        .map(|(a, b)| {
            let (Some(a), Some(b)) = (a, b) else { return b.or(*a) };
            let (qa, qb) = (turn_of(a), turn_of(b));
            Some(replication::iso_at(Vec3::from(a.translation).lerp(Vec3::from(b.translation), f), qa.slerp(qb, f)))
        })
        .collect()
}

fn turn_of(i: &Iso) -> Quat {
    Quat::from_mat3(&Mat3::from_cols_array(&i.rotation).transpose()).normalize()
}

/// Whether two poses are the same resting place, but for the rounding on the way.
fn same_rest(a: &Pose, b: &Pose) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| match (a, b) {
        (Some(a), Some(b)) => Vec3::from(a.translation).distance(Vec3::from(b.translation)) <= SAME_REST,
        (None, None) => true,
        _ => false,
    })
}

impl Falls {
    /// When a pose of `ms` on the clock of the game `from` is to be shown, on this game's
    /// clock less [`BEHIND`]: by the quickest packet so far, which a slower clock there
    /// draws slowly up.
    fn shown_at(&mut self, from: PlayerId, ms: u32, now: f64) -> f64 {
        let off = now - f64::from(ms);
        let least = self.clocks.entry(from).or_insert(off);
        if off < *least || off - *least > CLOCK_JUMP {
            *least = off;
        } else {
            *least += (off - *least) * 0.01;
        }
        f64::from(ms) + *least
    }

    /// The resting pose of a body whose fall was heard here, to lie in once it is played.
    /// False for one that was not: it is laid as before (`replication::corpses_in`).
    pub(super) fn rests(&mut self, id: u32, bones: &[Option<PoseBone>]) -> bool {
        let Some(t) = self.tracks.get_mut(&id) else { return false };
        let heard = t.heard;
        t.rest = Some((bones.to_vec(), pose_of(bones), heard));
        t.landing = None;
        true
    }
}

fn pose_of(bones: &[Option<PoseBone>]) -> Pose {
    bones.iter().map(|b| b.as_ref().map(replication::iso_of_bone)).collect()
}

/// Whether the player of `p` says its body lies, dead or knocked down.
fn lies(p: &Peer) -> bool {
    p.samples.back().is_some_and(|(_, s)| s.has(flag::DOWN) || s.has(flag::LYING))
}

/// A player's game: the falls heard, and this game's bodies drawn after them.
pub(super) fn falls_in(
    time: Res<Time<Real>>,
    online_state: Res<OnlineState>,
    mut falls: ResMut<Falls>,
    ragdolls: Res<crate::ragdoll::Ragdolls>,
    mut phys: Option<ResMut<nvf_play::phys::PhysState>>,
) {
    let falls = &mut *falls;
    let Some(link) = online_state.link.as_ref().filter(|l| !l.is_host()) else {
        if !falls.tracks.is_empty() || !falls.clocks.is_empty() {
            for id in falls.tracks.keys() {
                phys.as_deref_mut().map(|p| p.world.end_steer(*id));
            }
            *falls = Falls::default();
        }
        return;
    };
    let now = time.elapsed_secs_f64() * 1000.0;
    for h in link.take_falls() {
        let t = falls.shown_at(h.id, h.ms, now);
        let player = (h.id != NOBODY).then(|| online_state.peers.iter().find(|(&id, p)| id == h.id && lies(p)).map(|(_, p)| p.reference()));
        for f in h.falls {
            // An actor of the server's, or that player's puppet.
            let id = match player {
                None => (f.reference != 0 && f.reference != FormId::PLAYER_REF.0).then_some(f.reference),
                Some(r) => r,
            };
            let Some(id) = id.filter(|_| f.bones.iter().any(Option::is_some)) else { continue };
            let pose = pose_of(&f.bones);
            // It lies there already (a player's is told again and again).
            if f.rest && !falls.tracks.contains_key(&id) && !ragdolls.falling.contains(&id) && ragdolls.rest.get(&id).is_some_and(|r| same_rest(r, &pose)) {
                continue;
            }
            let track = falls.tracks.entry(id).or_insert_with(|| {
                info!("falls: {id:08X} falls here as it does {}", if h.id == NOBODY { "in the server's world" } else { "in its player's game" });
                Track::new(h.id, now)
            });
            if !f.rest {
                track.hear(t, pose, now);
            } else if track.rest.as_ref().is_none_or(|r| !same_rest(&r.1, &pose)) {
                track.heard = now;
                track.rest = Some((f.bones, pose, now));
                track.landing = None;
            }
        }
    }
    let landed = &mut falls.landed;
    falls.tracks.retain(|&id, track| {
        let world = phys.as_deref_mut().map(|p| &mut p.world);
        // A player up again: its puppet is its own (`revive`, `draw`).
        if track.from != NOBODY && !online_state.peers.iter().any(|(&p, peer)| p == track.from && lies(peer)) {
            world.map(|w| w.end_steer(id));
            return false;
        }
        let nodes = world.as_ref().and_then(|w| w.ragdoll_nodes(id));
        let (Some(world), Some(nodes)) = (world, nodes) else {
            // No ragdoll of it here (yet): its resting pose is for when it is drawn.
            if let Some((bones, _, at)) = &track.rest {
                if now - at > NO_BODY {
                    landed.push((id, bones.clone()));
                    return false;
                }
            }
            return now - track.heard < FORGET;
        };
        let told = track.frames.back().map(|(_, p)| p).or(track.rest.as_ref().map(|r| &r.1)).map_or(0, Vec::len);
        if told != nodes.len() {
            warn!("falls: {id:08X} has {told} ragdoll bodies where it falls, {} here: it falls by itself here", nodes.len());
            world.end_steer(id);
            return false;
        }
        let body: Vec<Option<[f32; 3]>> = nodes.iter().map(|n| n.as_ref().map(|n| n.translation)).collect();
        match track.step(&body, now) {
            Step::To(pose) => {
                world.steer_ragdoll(id, &pose);
            }
            Step::Loose => {
                if world.end_steer(id) {
                    info!("falls: {id:08X}: nothing more is heard of its fall: it falls by itself");
                }
                return now - track.heard < FORGET;
            }
            Step::Lay => {
                world.end_steer(id);
                if let Some((bones, ..)) = track.rest.take() {
                    landed.push((id, bones));
                }
                return false;
            }
        }
        true
    });
}

/// How often this player's own body is told while it falls (seconds).
const OWN_EVERY: f32 = 1.0 / 15.0;
/// At rest it is told this often at first, this many times, then this often while it
/// lies (seconds): each may be lost, and a player who comes by later has heard none.
const REST_FIRST: (f32, u32) = (0.2, 3);
const REST_AGAIN: f32 = 2.0;

/// What [`own_fall_out`] told last.
#[derive(Default)]
pub(super) struct OwnFall {
    last: f32,
    rest: bool,
    told: u32,
}

/// A player's game: its own body, dead or knocked down, as it falls here, for the others
/// (the server passes it on).
pub(super) fn own_fall_out(time: Res<Time<Real>>, online_state: Res<OnlineState>, phys: Option<Res<nvf_play::phys::PhysState>>, mut st: Local<OwnFall>) {
    let me = FormId::PLAYER_REF.0;
    let link = online_state.link.as_ref().filter(|l| !l.is_host() && online_state.server_heard());
    let (Some(link), Some(phys)) = (link, phys) else { return };
    let Some(nodes) = phys.world.ragdoll_nodes(me) else {
        *st = OwnFall::default();
        return;
    };
    let rest = phys.world.ragdoll_asleep(me);
    if rest != st.rest {
        (st.rest, st.told) = (rest, 0);
    }
    let every = match rest {
        false => OWN_EVERY,
        true if st.told < REST_FIRST.1 => REST_FIRST.0,
        true => REST_AGAIN,
    };
    let now = time.elapsed_secs();
    if now - st.last < every {
        return;
    }
    st.last = now;
    st.told += 1;
    let bones = nodes.iter().map(|n| n.as_ref().map(|n| crate::online::server::replication::pose_bone(&Iso { translation: n.translation, rotation: n.rotation }))).collect();
    link.send_own_fall(Fall { reference: 0, rest, bones });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> Pose {
        vec![Some(Iso { translation: [x, 0.0, 0.0], rotation: Iso::IDENTITY.rotation }), None]
    }

    fn x(s: &Step) -> f32 {
        match s {
            Step::To(p) => p[0].unwrap().translation[0],
            other => panic!("{other:?}"),
        }
    }

    /// Played late, between the poses heard, whatever order they came in; after a silence
    /// the body is let go.
    #[test]
    fn a_fall_is_played_between_its_poses() {
        let mut t = Track::new(NOBODY, 0.0);
        t.hear(1000.0, at(0.0), 1000.0);
        t.hear(1200.0, at(20.0), 1200.0);
        t.hear(1100.0, at(10.0), 1210.0);
        t.hear(1100.0, at(99.0), 1211.0);
        let body = [Some([0.0; 3]), None];
        assert_eq!(x(&t.step(&body, 1000.0)), 0.0);
        assert!((x(&t.step(&body, 1050.0 + BEHIND)) - 5.0).abs() < 1e-3);
        assert!((x(&t.step(&body, 1150.0 + BEHIND)) - 15.0).abs() < 1e-3);
        assert_eq!(x(&t.step(&body, 1300.0 + BEHIND)), 20.0);
        assert_eq!(t.step(&body, 1201.0 + SILENT + BEHIND), Step::Loose);
    }

    /// The resting pose waits for the fall to be played, then the body is drawn there and
    /// laid down once it is near, or after a while wherever it is.
    #[test]
    fn a_fall_ends_in_its_resting_pose() {
        let mut t = Track::new(NOBODY, 0.0);
        t.hear(1000.0, at(0.0), 1000.0);
        t.hear(1100.0, at(10.0), 1100.0);
        t.rest = Some((Vec::new(), at(12.0), 1100.0));
        let far = [Some([0.0; 3]), None];
        assert!((x(&t.step(&far, 1050.0 + BEHIND)) - 5.0).abs() < 1e-3);
        assert_eq!(x(&t.step(&far, 1101.0 + BEHIND)), 12.0);
        assert_eq!(t.step(&[Some([11.5, 0.0, 0.0]), None], 1120.0 + BEHIND), Step::Lay);
        assert_eq!(t.step(&far, 1101.0 + LANDING + BEHIND), Step::Lay);
        // Shot again later: another fall, the old rest is not its end.
        t.hear(1100.0 + SILENT + 1.0, at(50.0), 1700.0);
        assert!(t.rest.is_none() && t.frames.len() == 1);
    }

    /// The quickest packet sets the clock; a clock started again is another one.
    #[test]
    fn falls_are_shown_by_the_quickest_packet() {
        let mut f = Falls::default();
        assert_eq!(f.shown_at(1, 100, 1100.0), 1100.0);
        assert_eq!(f.shown_at(1, 200, 1180.0), 1180.0);
        assert!((f.shown_at(1, 300, 1380.0) - 1281.0).abs() < 1e-6);
        assert_eq!(f.shown_at(1, 5, 9000.0), 9000.0);
        assert_eq!(f.shown_at(2, 0, 50.0), 50.0);
    }

    #[test]
    fn a_blend_turns_and_moves_halfway() {
        let a = vec![Some(replication::iso_at(Vec3::ZERO, Quat::IDENTITY))];
        let b = vec![Some(replication::iso_at(Vec3::new(4.0, 0.0, 2.0), Quat::from_rotation_z(1.0)))];
        let m = blend(&a, &b, 0.5)[0].unwrap();
        assert_eq!(m.translation, [2.0, 0.0, 1.0]);
        assert!(turn_of(&m).angle_between(Quat::from_rotation_z(0.5)) < 1e-3);
        assert!(same_rest(&a, &a) && !same_rest(&a, &b));
    }
}
