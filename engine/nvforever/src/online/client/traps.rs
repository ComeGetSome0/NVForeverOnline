//! A player's game's side of the server's mines, charges, rigged traps and gas clouds
//! (docs/design/online-server.md §26.306, `crate::online::server::traps`): it tells the server
//! what its player did with them, and shows what the server says came of it. Nothing of them
//! goes off by this game itself.

use crate::online::replication::ITEM;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_sim::FormId;
use nvf_net::repl::{self, Effect};
use nvf_play::mines::{Laid, Lit, Mines};
use nvf_play::script::with_world;
use std::collections::HashMap;

/// How long before this player's attack on the same gas cloud is told again (a flamer
/// reaches it each frame) [design: under the server's pace for effects].
const GAS_AGAIN: f32 = 0.25;

/// The gas clouds to tell of now: each once in [`GAS_AGAIN`], a spark at once after a plain
/// reach (only a spark sets one off).
fn gas_to_tell(told: &mut HashMap<(FormId, bool), f32>, reached: Vec<(FormId, FormId, bool)>, now: f32) -> Vec<Effect> {
    told.retain(|_, t| now - *t < GAS_AGAIN);
    let mut out = Vec::new();
    for (cloud, weapon, spark) in reached {
        if told.contains_key(&(cloud, spark)) {
            continue;
        }
        told.insert((cloud, spark), now);
        out.push(Effect::GasHit { reference: cloud.0, weapon: weapon.0, spark });
    }
    out
}

/// A player's game: what its player did with mines, traps and gas clouds sent, and the
/// server's word of them taken (module notes).
pub(super) fn traps_client(
    time: Res<Time>,
    mut online_state: ResMut<OnlineState>,
    mut mines: ResMut<Mines>,
    mut stats: ResMut<nvf_play::combat::CombatStats>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut told: Local<HashMap<(FormId, bool), f32>>,
) {
    let rt = script.as_deref_mut().and_then(|s| s.rt.as_mut());
    let guest = rt.as_ref().is_some_and(|rt| rt.game.is_remote_client);
    if mines.guest != guest {
        info!("traps: mines and traps are {}", if guest { "the server's" } else { "this game's own again" });
        mines.guest = guest;
        // Neither world's fuses and mines are the other's.
        mines.laid.clear();
        mines.fuses.clear();
    }
    let heard = std::mem::take(&mut online_state.repl.traps_in);
    let (Some(rt), true) = (rt, guest) else {
        if stats.detonated || !stats.gas_reached.is_empty() {
            stats.detonated = false;
            stats.gas_reached.clear();
        }
        return;
    };
    let mut asks: Vec<Effect> = mines.laid.drain(..).map(|Laid { proj, at, heading }| Effect::MineLaid { proj: proj.0, pos: at, heading }).collect();
    if std::mem::take(&mut stats.detonated) {
        asks.push(Effect::Detonate);
    }
    asks.extend(rt.game.take_rig_asks().into_iter().map(|(r, button)| Effect::RigTouched { reference: r.0, button: button.map_or(-1, |b| i8::try_from(b).unwrap_or(i8::MAX)) }));
    if !stats.gas_reached.is_empty() {
        asks.extend(gas_to_tell(&mut told, std::mem::take(&mut stats.gas_reached), time.elapsed_secs()));
    }
    if let (Some(link), false) = (online_state.link.as_ref(), asks.is_empty()) {
        info!("traps: the server is told {asks:?}");
        for item in repl::pack_effects(&asks, ITEM) {
            link.send_reliable(None, item);
        }
    }
    for e in heard {
        match e {
            Effect::MineLit { reference, secs } => mines.fuses.push(Lit { mine: FormId(reference), secs }),
            Effect::RigSays { reference, message, numbers } => {
                let Some(sim) = sim.as_deref_mut() else { continue };
                let numbers: Vec<f64> = numbers.iter().map(|n| f64::from(*n)).collect();
                if let Err(why) = with_world(rt, sim, |rt| rt.game.rig_says(FormId(reference), FormId(message), &numbers)) {
                    warn!("traps: what trap {reference:#010X} says ({message:#010X}) cannot be shown: {why}");
                }
            }
            Effect::Harmed { by, av, amount } => {
                info!("traps: {by:#010X} took {amount:.1} off this player's limb (actor value {av})");
                rt.game.harmed_limb(u16::from(av), f64::from(amount));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gas_cloud_is_told_once_in_a_while_and_a_spark_at_once() {
        let mut told = HashMap::new();
        let (cloud, gun) = (FormId(0x0010_4C16), FormId(0x0001_2348));
        let n = |told: &mut _, spark, now| gas_to_tell(told, vec![(cloud, gun, spark), (cloud, gun, spark)], now).len();
        assert_eq!(n(&mut told, false, 1.0), 1);
        assert_eq!(n(&mut told, false, 1.1), 0);
        assert_eq!(n(&mut told, true, 1.1), 1);
        assert_eq!(n(&mut told, false, 1.3), 1);
        assert_eq!(n(&mut told, true, 1.3), 0);
        assert_eq!(n(&mut told, true, 1.4), 1);
    }
}
