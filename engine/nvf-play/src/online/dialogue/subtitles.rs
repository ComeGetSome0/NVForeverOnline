//! The text of the lines an online server's NPCs say (docs/design/online-server.md §26.3).
//!
//! The lines the server's NPCs say reach this game as speech of its own
//! (`Game::set_remote_speech`); their text is learned here when they first come, as this
//! game learns the text of a line it starts itself (`crate::script`, on `LineStarted`), so
//! the HUD subtitles them like any line said nearby: only within hearing
//! (`crate::voice::audible`), in time with the voice. A line said to another player has no
//! subtitle here (`crate::script_hud`), and what another player chooses in a conversation is
//! not told to this one (owner, 2026-12-02; online showed both).

use crate::script::ScriptState;
use crate::script_hud::ScriptHud;
use crate::PlaySet;
use bevy::prelude::*;

pub struct OnlineSubtitlesPlugin;

impl Plugin for OnlineSubtitlesPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, learn_remote_lines.in_set(PlaySet::Ui));
    }
}

/// The text of each remote line this game has not started itself.
fn learn_remote_lines(script: Res<ScriptState>, mut hud: ResMut<ScriptHud>, play: Option<Res<crate::PlayWorld>>) {
    let Some(rt) = script.rt.as_ref() else { return };
    for s in rt.game.speech.iter().filter(|s| s.remote) {
        if hud.knows_line(s.info) {
            continue;
        }
        let mut texts = play.as_deref().map(|p| crate::script::responses(p, s.info)).unwrap_or_default();
        if texts.is_empty() {
            texts = rt.game.data.infos.get(&s.info).map(|d| d.responses.iter().map(|r| r.text.clone()).collect()).unwrap_or_default();
        }
        debug!("online subtitle: learned the text of {}", rt.game.data.name(s.info));
        hud.remember_line(s.info, texts);
    }
}
