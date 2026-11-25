//! An online server's content mode `quests = own` (private fork,
//! docs/design/online-server.md §4, phase P2): the official masters' quests do not run,
//! but for the ones a list keeps (the system quests the owner rules on, D2).
//!
//! - **Barred**: a quest whose FormID is of a master's load-order index
//!   ([`QuestGate::masters`]) and that the list does not keep. The game neither starts it
//!   ([`crate::Game::start_quest`], the new game's start-game-enabled quests, a load's)
//!   nor sets its stages ([`crate::Game::set_stage`]), so no stage result script runs,
//!   and its dialogue is never offered: a line is offered only while its quest runs
//!   (`crate::dialogue`) [observed: `dialogue.rs`, "The line's quest is not running"].
//! - **Kept**: the list's quests, named by Editor ID or by FormID (hex, as the load order
//!   numbers it), one per line; `#` starts a comment ([`QuestGate::parse_list`]). A name
//!   the data does not know is reported, not guessed ([`QuestGate::resolve`]).
//! - Every quest of any other plugin (the server's own content) runs as in solo.
//!
//! Log: `quest gate: …` once per barred quest asked for, and the new game's count.

use crate::data::GameData;
use fnv_sim::FormId;
use std::collections::BTreeSet;

/// The masters whose quests are barred, and the quests kept all the same.
#[derive(Debug, Clone, Default)]
pub struct QuestGate {
    /// Load-order indices of the official masters.
    pub masters: Vec<u8>,
    /// The list's lines not resolved yet: Editor IDs or hex FormIDs.
    pub kept_names: Vec<String>,
    /// The kept quests, once resolved.
    pub kept: BTreeSet<FormId>,
    /// Barred quests already reported (each once).
    pub told: BTreeSet<FormId>,
}

impl QuestGate {
    /// A gate over `masters` keeping the quests the list's `text` names.
    pub fn new(masters: Vec<u8>, text: &str) -> Self {
        Self { masters, kept_names: Self::parse_list(text), ..Default::default() }
    }

    /// The names of a keep list: one per line, `#` to the line's end a comment, blank
    /// lines skipped.
    pub fn parse_list(text: &str) -> Vec<String> {
        text.lines().map(|l| l.split('#').next().unwrap_or("").trim()).filter(|l| !l.is_empty()).map(str::to_string).collect()
    }

    /// Turn the names into quests of `data`. Returns the names that are no quest.
    pub fn resolve(&mut self, data: &GameData) -> Vec<String> {
        let mut unknown = Vec::new();
        for name in &self.kept_names {
            let hex = name.trim_start_matches("0x").trim_start_matches("0X");
            let by_id = u32::from_str_radix(hex, 16).ok().map(FormId).filter(|f| data.is_quest(*f));
            match by_id.or_else(|| data.by_edid(name).filter(|f| data.is_quest(*f))) {
                Some(q) => {
                    self.kept.insert(q);
                }
                None => unknown.push(name.clone()),
            }
        }
        unknown
    }

    /// Whether quest `q` is barred: a master's, and not kept.
    pub fn bars(&self, q: FormId) -> bool {
        self.masters.contains(&((q.0 >> 24) as u8)) && !self.kept.contains(&q)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_reads_names_and_ids_and_skips_comments() {
        let names = QuestGate::parse_list("# system quests\nVMS01Radio  # the radio\n\n  0x00104C1C\n#gone\n");
        assert_eq!(names, vec!["VMS01Radio".to_string(), "0x00104C1C".to_string()]);
    }

    #[test]
    fn a_masters_quest_is_barred_unless_kept_and_others_run() {
        let mut g = QuestGate::new(vec![0, 1], "");
        g.kept.insert(FormId(0x0000_1234));
        assert!(g.bars(FormId(0x0000_5678)), "FalloutNV.esm's quest");
        assert!(g.bars(FormId(0x0100_5678)), "a DLC master's quest");
        assert!(!g.bars(FormId(0x0000_1234)), "kept by the list");
        assert!(!g.bars(FormId(0x0700_5678)), "the server's own plugin's quest");
    }
}
