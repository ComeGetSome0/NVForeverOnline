//! The player's game's side of [`crate::online::voice`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::voice::*;
use crate::online::*;
use crate::face_morphs::FaceMorphs;
use crate::lips::LipRig;
use crate::limbs::ActorRig;
use nvf_play::voice_chat::VoiceChat;

/// Where a mouth is above the feet (game units; `nvf_play::voice::MOUTH_HEIGHT`).
pub(super) const MOUTH_HEIGHT: f32 = nvf_play::voice::MOUTH_HEIGHT;

/// The mouth morphs a voice moves and how far each opens at full loudness [design: the
/// open vowels of the heads' `.tri` files, with a little of the rounded and spread ones
/// in turn so a long word does not look like a hinge].
pub(super) const MOUTH: [(&str, f32); 4] = [("Aah", 0.75), ("BigAah", 0.45), ("Oh", 0.35), ("Eh", 0.3)];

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
    fn a_quiet_voice_keeps_the_mouth_shut() {
        assert!(mouth_shapes(0.1, 1.0).iter().all(|(_, w)| *w == 0.0));
        let loud = mouth_shapes(1.0, 0.0);
        assert_eq!(loud[0], ("Aah", 0.75));
        assert!(loud.iter().all(|(_, w)| (0.0..=1.0).contains(w)));
    }
}
