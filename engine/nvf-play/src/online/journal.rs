//! The quests an online server's scripts keep for this player (online-server.md §26.218):
//! the server sends the whole list whenever it changes (nvf-net `repl::Window::Journal`,
//! nvforever `online::client::script_windows`), and the Pip-Boy's quest list
//! (`pipboy::data`) shows them beside the game's own quests, with their objectives.
//!
//! They are no quest records: no script runs for them, nothing in `fnv_game::Game` holds
//! them, and the HUD's quest notices do not know them. Each is
//! given a FormID of its own in [`FORM_BASE`]'s range, so the page's list, its order and its
//! active quest take them as they take a record's FormID.
//!
//! The places of the active one's objectives ([`Mark`], §26.277) are marked on the maps and
//! the compass as a quest's targets are (`pipboy::data`, `compass`).

use bevy::prelude::*;

/// The FormID of the first server quest heard; the next ones follow. In the run-time range
/// (0xFF), where no plugin's quest record is, and above the references a game makes there
/// [design].
pub const FORM_BASE: u32 = 0xFF7F_0000;
/// The most server quests one game names (one per id heard, kept while it runs).
const FORMS_MAX: u32 = 0x1_0000;

/// A server quest as the Pip-Boy shows it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Quest {
    pub name: String,
    /// A few words shown over its objectives (may be empty).
    pub text: String,
    pub completed: bool,
    pub failed: bool,
    /// Its objectives in the server's order: the words, and whether done.
    pub objectives: Vec<(String, bool)>,
    /// The places of the objectives still to do.
    pub marks: Vec<Mark>,
}

/// A place a quest leads to (nvf-net `repl::JournalMark`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Mark {
    /// The interior cell, or the worldspace outdoors.
    pub space: u32,
    pub indoors: bool,
    pub pos: [f32; 3],
    /// Who or what is there, followed while this game knows where it is; 0: nobody.
    pub reference: u32,
}

impl Quest {
    /// Completed or failed: listed after the quests still under way, struck through.
    pub fn done(&self) -> bool {
        self.completed || self.failed
    }
}

/// The server's quests for this player (module notes).
#[derive(Resource, Debug, Default)]
pub struct ServerJournal {
    /// Every quest id heard while the game runs, in the order heard: an id's place gives
    /// its FormID, so the same quest keeps its FormID when the list changes.
    ids: Vec<String>,
    /// The quests now, by FormID, in the server's order.
    quests: Vec<(u32, Quest)>,
}

impl ServerJournal {
    /// The server's whole list now (an empty one takes them all away).
    pub fn set(&mut self, list: impl IntoIterator<Item = (String, Quest)>) {
        self.quests.clear();
        for (id, q) in list {
            let Some(form) = self.form_of(&id) else { continue };
            if self.quests.iter().any(|(f, _)| *f == form) {
                continue;
            }
            self.quests.push((form, q));
        }
    }

    /// No server: none are shown (the FormIDs given stay given).
    pub fn clear(&mut self) {
        self.quests.clear();
    }

    /// The quests now, by FormID.
    pub fn quests(&self) -> impl Iterator<Item = (u32, &Quest)> {
        self.quests.iter().map(|(f, q)| (*f, q))
    }

    pub fn get(&self, form: u32) -> Option<&Quest> {
        self.quests.iter().find(|(f, _)| *f == form).map(|(_, q)| q)
    }

    /// Whether `form` is one this list gives (whether or not the quest is still listed).
    pub fn is_server_quest(form: u32) -> bool {
        (FORM_BASE..FORM_BASE + FORMS_MAX).contains(&form)
    }

    fn form_of(&mut self, id: &str) -> Option<u32> {
        if let Some(i) = self.ids.iter().position(|k| k == id) {
            return Some(FORM_BASE + i as u32);
        }
        if self.ids.len() as u32 >= FORMS_MAX {
            return None;
        }
        self.ids.push(id.to_string());
        Some(FORM_BASE + self.ids.len() as u32 - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quest(name: &str) -> Quest {
        Quest { name: name.into(), ..Default::default() }
    }

    /// A quest keeps its FormID while the list changes around it, and one that comes back
    /// gets its old one; a doubled id is listed once.
    #[test]
    fn a_quest_keeps_its_form_through_changes() {
        let mut j = ServerJournal::default();
        j.set([("a".to_string(), quest("A")), ("b".to_string(), quest("B"))]);
        let b = j.quests().find(|(_, q)| q.name == "B").unwrap().0;
        assert_eq!(b, FORM_BASE + 1);
        j.set([("b".to_string(), quest("B2")), ("c".to_string(), quest("C")), ("b".to_string(), quest("B3"))]);
        assert_eq!(j.get(b).map(|q| q.name.as_str()), Some("B2"));
        assert_eq!(j.quests().count(), 2);
        assert!(j.get(FORM_BASE).is_none());
        j.set([("a".to_string(), quest("A"))]);
        assert_eq!(j.quests().next().map(|(f, _)| f), Some(FORM_BASE));
        assert!(ServerJournal::is_server_quest(FORM_BASE + 2) && !ServerJournal::is_server_quest(0x0010_4E84));
        j.clear();
        assert_eq!(j.quests().count(), 0);
    }
}
