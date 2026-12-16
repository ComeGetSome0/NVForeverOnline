//! The server's side of [`crate::online::voice`]: what only an online server runs of it
//! (docs/design/online-server.md §26.155). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::voice::*;
use crate::online::*;
use std::collections::BTreeSet;
use std::sync::Mutex;

/// The players the server's operator muted, by name (lower case); kept while the server
/// runs.
pub static MUTED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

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
}
