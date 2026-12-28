//! An online server's script windows on a player's game (online-server.md §26.63): what the
//! server's scripts show this player (`repl::Window`) to `nvf_play::script_window`, which
//! draws it; the buttons pressed back to the server (`server::scripting` hears them); the
//! server's quests for the Pip-Boy's list (`nvf_play::online::journal`, §26.218).
//!
//! Log: `window: ...` (the window's own).

use super::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Window};

/// A window of the wire as it is drawn.
fn shown(v: repl::WindowView) -> nvf_play::script_window::Shown {
    use nvf_play::script_window::{Map, Mark, Shown, Tone};
    let tone = |t: repl::MarkTone| match t {
        repl::MarkTone::Free => Tone::Free,
        repl::MarkTone::Own => Tone::Own,
        repl::MarkTone::Other => Tone::Other,
    };
    let map = v.map.map(|m| Map { world: m.world, marks: m.marks.into_iter().map(|k| Mark { name: k.name, notes: k.notes, at: k.at, tone: tone(k.tone) }).collect() });
    Shown { id: v.id, title: v.title, text: v.text, list: v.list, buttons: v.buttons, input: v.input, tabs: v.tabs, tab: usize::from(v.tab), map }
}

/// A player's game, each frame (module notes).
pub(super) fn windows_client(mut online_state: ResMut<OnlineState>, windows: Option<ResMut<nvf_play::script_window::ScriptWindows>>, journal: Option<ResMut<nvf_play::online::journal::ServerJournal>>) {
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.window_in);
    let (Some(mut w), Some(mut journal)) = (windows, journal) else { return };
    if !online_state.server_heard() {
        w.shown = None;
        w.pressed.clear();
        if journal.quests().next().is_some() {
            journal.clear();
        }
        return;
    }
    for (_, m) in heard {
        match m {
            Window::Show(v) => w.show(shown(v)),
            Window::Close { id } => w.close(&id),
            Window::Press { .. } => {}
            // The server's quests for the Pip-Boy (§26.218): the whole list.
            Window::Journal(quests) => {
                info!("window: the server's quests: {}", quests.len());
                journal.set(quests.into_iter().map(|q| {
                    let quest = nvf_play::online::journal::Quest {
                        name: q.name,
                        text: q.text,
                        completed: q.state == repl::JournalState::Completed,
                        failed: q.state == repl::JournalState::Failed,
                        objectives: q.objectives,
                        marks: q.marks.iter().map(|m| nvf_play::online::journal::Mark { space: m.space, indoors: m.indoors, pos: m.pos, reference: m.reference }).collect(),
                    };
                    (q.id, quest)
                }));
            }
        }
    }
    let Some(link) = online_state.link.as_ref() else { return };
    for p in std::mem::take(&mut w.pressed) {
        link.send_reliable(None, repl::pack_window(&Window::Press { id: p.window, button: p.button, selected: p.selected, input: p.input }));
    }
}
