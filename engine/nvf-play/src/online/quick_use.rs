//! Quick slots and healing items on an online server (docs/design/online-server.md
//! §26.141): what a player's game does with the server's word.
//!
//! - **The server's word** ([`set_rules`], nvforever's `online::standing`): the Action
//!   Points an aid item used from a quick slot costs, and how long after one healing item
//!   the next waits. Off a server there is none, and nothing here changes the game.
//! - **A quick slot** (`crate::weapon_wheel`, a hotkey or the wheel): an aid item asks
//!   [`quick_refusal`] first. With too few Action Points, or a healing item whose wait has
//!   not run, it is not used, and the corner says why ([`QuickUsePlugin`]'s `show`). A use
//!   taken spends the AP ([`quick_used`]) and is noted for the server ([`take_quick`]):
//!   the player's items' watch tells it with the use (`intent::QUICK`), and the server
//!   checks and spends the same AP on its own count.
//! - **A healing item** ([`is_healing`]): a Medicine one (its ingestible's Medicine flag)
//!   whose effects restore health or a limb (`fnv_game::Game::aid_preview`): a Stimpak, a
//!   Super Stimpak, a Doctor's Bag, Healing Powder, Hydra. RadAway and food are not. One
//!   wait for them all (another healing item does not skip it), started by any use of one
//!   ([`crate::ItemUsed`], the Pip-Boy's too); the Pip-Boy's inventory and its CND page
//!   ask [`healing_wait`] before a use. The server keeps its own wait and refuses a use
//!   that comes too soon whatever the game did.
//!
//! Log: `quick use: ...`.

use crate::script::ScriptState;
use crate::sim::SimState;
use bevy::prelude::*;
use fnv_sim::FormId;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The server's word (§26.141).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    /// Action Points an aid item used from a quick slot costs (0: none).
    pub ap: f32,
    /// Seconds after one healing item before the next (0: none).
    pub heal_cooldown: f32,
}

#[derive(Default)]
struct State {
    rules: Option<Rules>,
    /// When the healing items' wait runs out.
    heal_until: Option<Instant>,
    /// Aid items used from a quick slot, not yet told the server.
    quick: Vec<u32>,
    /// Lines for the corner.
    lines: Vec<String>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut State) -> T) -> T {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

/// The server's word, or none off a server (nvforever's `online::standing`).
pub fn set_rules(rules: Option<Rules>) {
    with(|s| {
        if s.rules != rules {
            match rules {
                Some(r) => info!("quick use: the server's word: an aid item from a quick slot costs {:.0} AP, healing items wait {:.1} s between uses", r.ap, r.heal_cooldown),
                None => info!("quick use: off the server: quick slots cost no AP, healing items wait for nothing"),
            }
        }
        if rules.is_none() {
            s.heal_until = None;
            s.quick.clear();
        }
        s.rules = rules;
    });
}

/// The server's word, if this game plays on one.
pub fn rules() -> Option<Rules> {
    with(|s| s.rules)
}

/// Whether `item` is a healing item (module notes): a Medicine ingestible whose effects
/// restore health or a limb for `actor` (the player; a server asks of a stand-in).
pub fn is_healing_for(rt: &mut crate::script::Runtime, sim: &mut SimState, actor: FormId, item: FormId) -> bool {
    let medicine = rt.game.ingestible_def(item).is_some_and(|d| d.flags & fnv_game::data::IngestibleDef::MEDICINE != 0);
    if !medicine {
        return false;
    }
    let gains = crate::script::with_world(rt, sim, |rt| rt.game.aid_preview(actor, item));
    gains.iter().any(|&(av, amount)| amount > 0.0 && (av == fnv_game::actor_values::HEALTH || fnv_game::actor_values::LIMB_CONDITIONS.contains(&av)))
}

/// [`is_healing_for`] the player.
pub fn is_healing(rt: &mut crate::script::Runtime, sim: &mut SimState, item: FormId) -> bool {
    is_healing_for(rt, sim, FormId::PLAYER_REF, item)
}

/// The seconds left before `item` can be used, when it is a healing item and the
/// server's wait has not run; none otherwise (and always off a server).
pub fn healing_wait(script: Option<&mut ScriptState>, sim: &mut SimState, item: FormId) -> Option<f32> {
    let until = with(|s| s.rules.filter(|r| r.heal_cooldown > 0.0).and(s.heal_until))?;
    let left = until.saturating_duration_since(Instant::now()).as_secs_f32();
    if left <= 0.0 {
        return None;
    }
    let rt = script.and_then(|s| s.rt.as_mut())?;
    is_healing(rt, sim, item).then_some(left)
}

/// The line that says a healing item waits (our words).
pub fn wait_line(name: &str, left: f32) -> String {
    format!("{name}: wait {:.0} s more before the next healing item.", left.ceil())
}

/// Why `item` may not be used from a quick slot now (module notes), or none. Only an aid
/// item (ALCH) is asked of, only on a server.
pub fn quick_refusal(script: Option<&mut ScriptState>, sim: &mut SimState, item: FormId, name: &str) -> Option<String> {
    let rules = rules()?;
    if sim.forms.sig(item) != Some(*b"ALCH") {
        return None;
    }
    let rt = script.and_then(|s| s.rt.as_mut())?;
    if let Some(left) = with(|s| s.heal_until).filter(|_| rules.heal_cooldown > 0.0).map(|u| u.saturating_duration_since(Instant::now()).as_secs_f32()).filter(|l| *l > 0.0) {
        if is_healing(rt, sim, item) {
            return Some(wait_line(name, left));
        }
    }
    if rules.ap > 0.0 {
        let ap = crate::script::with_world(rt, sim, |rt| fnv_game::functions::actor_value(&mut rt.game, FormId::PLAYER_REF, fnv_game::actor_values::ACTION_POINTS).unwrap_or(0.0));
        if ap < f64::from(rules.ap) {
            return Some(format!("{name}: not enough Action Points ({:.0} needed, {:.0} left).", rules.ap, ap.max(0.0).floor()));
        }
    }
    None
}

/// An aid item was used from a quick slot (on a server): its AP spent, and the use noted
/// for the server.
pub fn quick_used(script: Option<&mut ScriptState>, sim: &mut SimState, item: FormId) {
    let Some(rules) = rules() else { return };
    if sim.forms.sig(item) != Some(*b"ALCH") {
        return;
    }
    if rules.ap > 0.0 {
        if let Some(rt) = script.and_then(|s| s.rt.as_mut()) {
            crate::script::with_world(rt, sim, |rt| fnv_game::functions::add_actor_value_damage(&mut rt.game, FormId::PLAYER_REF, fnv_game::actor_values::ACTION_POINTS, f64::from(rules.ap)));
        }
        info!("quick use: {item} from a quick slot: {:.0} AP spent", rules.ap);
    }
    with(|s| s.quick.push(item.0));
}

/// The aid items used from a quick slot since the last call, for the server (nvforever's
/// `online::characters`).
pub fn take_quick() -> Vec<u32> {
    with(|s| std::mem::take(&mut s.quick))
}

/// A line for the corner (a refusal).
pub fn say(line: String) {
    with(|s| {
        if s.lines.len() < 8 {
            s.lines.push(line);
        }
    });
}

/// Any use of a healing item on a server starts its wait (module notes).
fn start_waits(mut used: MessageReader<crate::ItemUsed>, mut script: Option<ResMut<ScriptState>>, sim: Option<ResMut<SimState>>) {
    let items: Vec<u32> = used.read().map(|u| u.item).collect();
    let Some(rules) = rules().filter(|r| r.heal_cooldown > 0.0) else { return };
    let (Some(mut sim), Some(rt)) = (sim, script.as_deref_mut().and_then(|s| s.rt.as_mut())) else { return };
    for item in items {
        if is_healing(rt, &mut sim, FormId(item)) {
            with(|s| s.heal_until = Some(Instant::now() + Duration::from_secs_f32(rules.heal_cooldown)));
            info!("quick use: {item:#010X} is a healing item: the next waits {:.1} s", rules.heal_cooldown);
        }
    }
}

/// The refusals' lines into the corner.
fn show(corner: Option<ResMut<crate::corner_messages::CornerMessages>>) {
    let lines = with(|s| std::mem::take(&mut s.lines));
    if let Some(mut c) = corner {
        for l in lines {
            c.push(crate::script_events::Note { text: l, icon: None, seconds: Some(2.0) });
        }
    }
}

pub struct QuickUsePlugin;

impl Plugin for QuickUsePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, (start_waits, show));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_line_rounds_up() {
        assert_eq!(wait_line("Stimpak", 6.2), "Stimpak: wait 7 s more before the next healing item.");
    }
}
