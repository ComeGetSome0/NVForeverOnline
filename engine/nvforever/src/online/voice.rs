//! Voice chat on an online server (docs/design/online-server.md §26.145): the server's rule
//! and its passing on of the players' voices, and a player's side: its voice sent, the
//! others' heard from where they stand, and their mouths moving as they talk. The sound
//! itself (microphone, codec, playback) is `nvf_play::voice_chat`.
//!
//! - **The server's rule** (`--voice on|off`, `voice` in server.toml; on by default;
//!   `--voice-range`, `voice-range`, 2500 units, about 35 m): each player is told it
//!   (`repl::Effect::Voice`, with `standing`), and its game sends nothing and plays nothing
//!   while the server's voice is off.
//! - **Passing on** ([`share_voice`]): every [`super::HEARING_EVERY`] the server lists, for
//!   each player, the players in the same place within the voice range, and hands the list
//!   to the link, which passes each voice packet on at once as it comes
//!   (`nvf_net::net::Session::set_voice`); the server never decodes a voice. A player the
//!   operator muted (`mute <player>`, [`MUTED`]) is heard by nobody; it still hears the
//!   others.
//! - **A player's game** ([`voice_client`]): its frames taken from `VoiceChat::out` and
//!   sent; the voices heard handed to `VoiceChat::heard`; each other player's mouth placed
//!   (its newest state's feet and [`MOUTH_HEIGHT`], only those in this player's place);
//!   and the face of each one talking moved by how loud its voice is now ([`mouth_shapes`],
//!   the head's own `.tri` mouth morphs through `FaceMorphs`, as `lips.rs` draws a line's).
//!
//! Log: `voice: ...`.

use super::*;
use crate::face_morphs::FaceMorphs;
use crate::lips::LipRig;
use crate::limbs::ActorRig;
use nvf_play::voice_chat::VoiceChat;
use std::collections::BTreeSet;
use std::sync::Mutex;

/// A server's voice range by default (game units, about 35 m) [design].
pub const RANGE_DEFAULT: u16 = 2500;
/// Where a mouth is above the feet (game units; `nvf_play::voice::MOUTH_HEIGHT`).
const MOUTH_HEIGHT: f32 = nvf_play::voice::MOUTH_HEIGHT;

/// An online server's `--voice` and `--voice-range` (main, at start).
static SERVER_VOICE: std::sync::OnceLock<(bool, u16)> = std::sync::OnceLock::new();

/// The players the server's operator muted, by name (lower case); kept while the server
/// runs.
pub static MUTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Note the server's voice rule (main, at start).
pub fn set_server_voice(on: bool, range: u16) {
    let _ = SERVER_VOICE.set((on, range));
}

/// The server's voice rule: on, and its range (game units).
pub fn server_voice() -> (bool, u16) {
    SERVER_VOICE.get().copied().unwrap_or((true, RANGE_DEFAULT))
}

/// Mute (or unmute) a player by name; false: nothing changed.
pub fn set_muted(name: &str, muted: bool) -> bool {
    let mut m = MUTED.lock().unwrap_or_else(|e| e.into_inner());
    let key = name.to_lowercase();
    if muted {
        m.insert(key)
    } else {
        m.remove(&key)
    }
}

/// Whether player `name` is muted.
pub fn is_muted(name: &str) -> bool {
    MUTED.lock().unwrap_or_else(|e| e.into_inner()).contains(&name.to_lowercase())
}

/// Who hears whom by voice among `players` (slot, place, feet, muted): those in the same
/// place within `range` of each other; a muted player is heard by nobody (pure,
/// [`share_voice`]).
pub(crate) fn voice_hearing(players: &[(u8, Place, [f32; 3], bool)], range: f32) -> HashMap<u8, Vec<u8>> {
    let mut out = HashMap::new();
    for &(id, place, feet, muted) in players {
        if muted {
            continue;
        }
        let near: Vec<u8> = players.iter().filter(|(o, p, f, _)| *o != id && *p == place && (0..3).map(|k| (f[k] - feet[k]).powi(2)).sum::<f32>().sqrt() <= range).map(|(o, ..)| *o).collect();
        out.insert(id, near);
    }
    out
}

/// The server (module notes): who hears whom by voice, every [`super::HEARING_EVERY`].
pub(in crate::online) fn share_voice(time: Res<Time>, online_state: Res<OnlineState>, mut at: Local<f32>, mut told: Local<Option<(bool, u16)>>) {
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let (on, range) = server_voice();
    if *told != Some((on, range)) {
        info!("voice: the players' voice chat is {} (heard out to {range} units)", if on { "on" } else { "off" });
        *told = Some((on, range));
        if !on {
            link.set_voice(None);
        }
    }
    if !on {
        return;
    }
    let now = time.elapsed_secs();
    if now - *at < super::HEARING_EVERY {
        return;
    }
    *at = now;
    let players: Vec<(u8, Place, [f32; 3], bool)> = online_state.peers.slots().filter(|(_, p)| !p.name.is_empty()).filter_map(|(id, p)| p.samples.back().map(|(_, s)| (id, s.place, s.feet, is_muted(&p.name)))).collect();
    link.set_voice(Some(voice_hearing(&players, f32::from(range))));
}

/// The voice rule as told each player (`standing`).
pub(in crate::online) fn rule_effect() -> nvf_net::repl::Effect {
    let (on, range) = server_voice();
    nvf_net::repl::Effect::Voice { on, range }
}

/// The mouth morphs a voice moves and how far each opens at full loudness [design: the
/// open vowels of the heads' `.tri` files, with a little of the rounded and spread ones
/// in turn so a long word does not look like a hinge].
const MOUTH: [(&str, f32); 4] = [("Aah", 0.75), ("BigAah", 0.45), ("Oh", 0.35), ("Eh", 0.3)];

/// The mouth morphs' weights for a voice `level` loud (0 to 1) at `t` seconds (module notes).
pub fn mouth_shapes(level: f32, t: f32) -> [(&'static str, f32); 4] {
    let l = level.clamp(0.0, 1.0);
    // Below a whisper the mouth stays shut; the open vowels come with the loudness.
    let open = ((l - 0.15) / 0.85).clamp(0.0, 1.0);
    let round = 0.5 + 0.5 * (t * 9.0).sin();
    let spread = 0.5 + 0.5 * (t * 6.3 + 1.0).cos();
    let shares = [open, (open - 0.45).max(0.0) / 0.55, open * round, open * spread];
    let mut out = [("", 0.0); 4];
    for (k, ((name, full), share)) in MOUTH.iter().zip(shares).enumerate() {
        out[k] = (*name, full * share);
    }
    out
}

/// A player's game (module notes).
#[allow(clippy::too_many_arguments)]
pub(in crate::online) fn voice_client(
    mut commands: Commands,
    online_state: Res<OnlineState>,
    pres: Res<crate::online::ClientPresentation>,
    vc: Option<ResMut<VoiceChat>>,
    loc: Option<Res<Location>>,
    time: Res<Time>,
    mut faces: Query<(Entity, &ActorRig, Option<&mut FaceMorphs>), With<LipRig>>,
    mut moved: Local<HashMap<u32, Entity>>,
    mut told: Local<Option<Option<u16>>>,
) {
    let Some(mut vc) = vc else { return };
    let vc = &mut *vc;
    let rule = pres.voice.filter(|_| online_state.server_heard());
    let range = rule.filter(|(on, _)| *on).map(|(_, r)| r);
    if *told != Some(range) {
        match (rule, range) {
            (_, Some(r)) => info!("voice: the server's voice chat is on (heard out to {r} units)"),
            (Some(_), None) => info!("voice: the server's voice chat is off"),
            (None, None) => {}
        }
        *told = Some(range);
    }
    vc.server = range.map(f32::from);
    let link = online_state.link.as_ref().filter(|l| !l.is_host());
    let Some(link) = link.filter(|_| range.is_some()) else {
        vc.out.clear();
        vc.mouths.clear();
        // Every face this moved is let go.
        for (_, e) in moved.drain() {
            if let Ok((_, _, Some(mut m))) = faces.get_mut(e) {
                for (name, _) in MOUTH {
                    m.set(name, 0.0);
                }
            }
        }
        return;
    };
    for (level, frame) in vc.out.drain(..) {
        link.send_voice(level, &frame);
    }
    for f in link.take_voice() {
        vc.heard.push((f.id, f.seq, f.level, f.frame));
    }
    // Where each other player's mouth is, those in this player's place only.
    vc.mouths.clear();
    let here = loc.as_deref().map(place_of);
    let mut refs: HashMap<u32, u32> = HashMap::new();
    for (id, p) in &online_state.peers {
        let Some((_, s)) = p.samples.back() else { continue };
        if here != Some(s.place) || p.lost {
            continue;
        }
        vc.mouths.insert(*id, [s.feet[0], s.feet[1], s.feet[2] + MOUTH_HEIGHT]);
        refs.insert(p.reference(), *id);
    }
    // The faces of those talking (and those that stopped, let go).
    let t = time.elapsed_secs();
    let mut now_moved: HashMap<u32, Entity> = HashMap::new();
    for (e, rig, morphs) in &mut faces {
        let Some(id) = refs.get(&rig.reference) else { continue };
        let level = vc.mouth(*id);
        let was = moved.contains_key(&rig.reference);
        if level < 0.02 && !was {
            continue;
        }
        let shapes = mouth_shapes(level, t);
        match morphs {
            Some(mut m) => {
                for (name, w) in shapes {
                    m.set(name, w);
                }
            }
            None => {
                let mut m = FaceMorphs::default();
                for (name, w) in shapes {
                    m.set(name, w);
                }
                commands.entity(e).try_insert(m);
            }
        }
        if level >= 0.02 {
            now_moved.insert(rig.reference, e);
        }
    }
    // Faces no longer talking (or gone from here): their mouths closed.
    for (r, e) in moved.drain() {
        if now_moved.contains_key(&r) {
            continue;
        }
        if let Ok((_, _, Some(mut m))) = faces.get_mut(e) {
            for (name, _) in MOUTH {
                m.set(name, 0.0);
            }
        }
    }
    *moved = now_moved;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voices_reach_the_same_place_within_range_and_not_from_the_muted() {
        let w = Place::Exterior(0xDA726);
        let i = Place::Interior(0x1234);
        let players = [(1, w, [0.0, 0.0, 0.0], false), (2, w, [2000.0, 0.0, 0.0], false), (3, w, [4000.0, 0.0, 0.0], false), (4, i, [0.0, 0.0, 0.0], false), (5, w, [10.0, 0.0, 0.0], true)];
        let h = voice_hearing(&players, 2500.0);
        assert_eq!(h[&1], vec![2, 5], "near in the same place; the muted one still hears");
        assert_eq!(h[&2], vec![1, 3, 5]);
        assert_eq!(h[&4], Vec::<u8>::new(), "inside hears nobody outside");
        assert!(!h.contains_key(&5), "a muted player is heard by nobody");
    }

    #[test]
    fn a_quiet_voice_keeps_the_mouth_shut() {
        assert!(mouth_shapes(0.1, 1.0).iter().all(|(_, w)| *w == 0.0));
        let loud = mouth_shapes(1.0, 0.0);
        assert_eq!(loud[0], ("Aah", 0.75));
        assert!(loud.iter().all(|(_, w)| (0.0..=1.0).contains(w)));
    }
}
