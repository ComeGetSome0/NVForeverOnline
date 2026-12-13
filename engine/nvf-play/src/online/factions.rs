//! The players' own factions in a player's game (docs/design/online-server.md §26.123;
//! the owner, 2026-12-13). The server owns them and draws their window itself
//! (`crate::script_window`): this holds only the faction of each player the server told
//! of, for the line over its name tag (`crate::world_marks`), and the key that asks for
//! the window. nvforever's `online::faction_tags` moves both over the link.
//!
//! - **F6** while playing on an online server asks the server for the factions' window
//!   (the chat's `/faction` does the same) [design: a fixed key, as the game master's F7].
//!
//! Log lines: `factions: …`.

use crate::online::PlayerId;
use bevy::prelude::*;
use std::collections::HashMap;

/// The key that asks for the factions' window.
pub const KEY: KeyCode = KeyCode::F6;

/// What this player's game knows of the factions (module notes).
#[derive(Resource, Default)]
pub struct Factions {
    /// On an online server (set by nvforever): the key asks.
    pub on: bool,
    /// The faction of each player the server told of.
    tags: HashMap<PlayerId, String>,
    /// The window asked for, for nvforever to send.
    pub ask: bool,
    /// This player's own number on the server (set by nvforever).
    pub me: Option<PlayerId>,
}

impl Factions {
    /// The server says `player` is of `name` (empty: of no faction).
    pub fn told(&mut self, player: PlayerId, name: String) {
        if name.is_empty() {
            if let Some(was) = self.tags.remove(&player) {
                info!("factions: player {player} is of {was} no more");
            }
        } else if self.tags.get(&player) != Some(&name) {
            info!("factions: player {player} is of {name}");
            self.tags.insert(player, name);
        }
    }

    /// The faction of `player`, as the line over its name tag.
    pub fn tag(&self, player: PlayerId) -> Option<String> {
        self.tags.get(&player).map(|n| tag_line(n))
    }

    /// This player's own faction, for the chat's channel of it (§26.126).
    pub fn mine(&self) -> Option<&str> {
        self.tags.get(&self.me?).map(String::as_str)
    }

    /// No server: nothing known.
    pub fn clear(&mut self) {
        self.on = false;
        self.ask = false;
        self.me = None;
        self.tags.clear();
    }
}

/// A faction's name as written over a head.
pub fn tag_line(name: &str) -> String {
    format!("<{name}>")
}

/// The key (module notes): not while a text field or a window has the keyboard.
fn key(mut factions: ResMut<Factions>, keys: Res<ButtonInput<KeyCode>>, state: Res<State<crate::PlayState>>, capture: Option<Res<crate::bindings::KeyboardCapture>>, windows: Option<Res<crate::script_window::ScriptWindows>>) {
    if factions.on && *state.get() == crate::PlayState::Playing && keys.just_pressed(KEY) && !capture.is_some_and(|c| c.0) && !windows.is_some_and(|w| w.is_open()) {
        info!("factions: the window asked of the server");
        factions.ask = true;
    }
}

pub struct OnlineFactionsPlugin;

impl Plugin for OnlineFactionsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Factions>().add_systems(Update, key.before(crate::PlaySet::Ui));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_players_faction_is_told_changed_and_taken_away() {
        let mut f = Factions::default();
        assert_eq!(f.tag(7), None);
        f.told(7, "Desert Rangers".into());
        assert_eq!(f.tag(7).as_deref(), Some("<Desert Rangers>"));
        f.told(7, "Khans".into());
        assert_eq!(f.tag(7).as_deref(), Some("<Khans>"));
        f.told(7, String::new());
        assert_eq!(f.tag(7), None);
        f.told(8, "Khans".into());
        assert_eq!(f.mine(), None);
        f.me = Some(8);
        assert_eq!(f.mine(), Some("Khans"));
        f.clear();
        assert_eq!(f.mine(), None);
        assert_eq!(f.tag(8), None);
    }
}
