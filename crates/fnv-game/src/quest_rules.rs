//! An online server's rules for quests that its Lua scripts set (private fork,
//! docs/design/online-server.md §26.61): a quest of the server's plugin stays an ordinary
//! GECK quest (stages, objectives, dialogue, its journal in the Pip-Boy); what GECK has no
//! field for, a cooldown, the fewest players, is a rule by the quest's Editor ID that a
//! script names (`nvf.quests.rule`). The server holds a start to it:
//!
//! - **When**: a quest that is not running is started ([`crate::Game::start_quest`]) or given
//!   a stage ([`crate::Game::set_stage`], which starts it): the player is the script's
//!   subject (`crate::personal`: the player talking, the player whose script runs), none
//!   for the world's own scripts.
//! - **Cooldown**: real seconds since the same player (or anyone, `per_player` off) last
//!   started it; **fewest players**: on the server now.
//! - A start refused does not happen: the quest stays as it was ([`Happened::Refused`] says
//!   why, for the player's notice). A start made is noted ([`Happened::Started`]) with its
//!   time, which the server keeps across restarts (the scripts' store).
//!
//! No game data: quests and players are form ids; the player's name is the server's
//! character id.

use fnv_sim::FormId;
use std::collections::BTreeMap;

/// A quest's rule (module notes).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Rule {
    pub cooldown: Option<f64>,
    pub per_player: bool,
    pub min_players: u32,
    /// The refused player's notice; `{time}` is the time left.
    pub message: Option<String>,
}

/// What came of a start held to a rule.
#[derive(Clone, Debug, PartialEq)]
pub enum Happened {
    Started { quest: FormId, actor: Option<FormId> },
    Refused { quest: FormId, actor: Option<FormId>, why: String },
}

/// The rules and what they need to know (module notes).
#[derive(Clone, Debug, Default)]
pub struct QuestRules {
    pub rules: BTreeMap<FormId, Rule>,
    /// Each player's actor, its character's id.
    pub who: BTreeMap<FormId, String>,
    /// Players on the server now, and the real time (seconds since 1970).
    pub players: u32,
    pub now: f64,
    /// When each quest was last started: by quest and character id (`""` for a rule that
    /// is not per player).
    pub last: BTreeMap<(FormId, String), f64>,
    pub happened: Vec<Happened>,
}

/// `secs` in words: "2 h 5 min", "40 s".
pub fn left_words(secs: f64) -> String {
    let s = secs.max(0.0).ceil() as u64;
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s.div_ceil(60)),
        _ => format!("{} h {} min", s / 3600, (s % 3600) / 60),
    }
}

impl QuestRules {
    /// May `quest` start now, for `actor` (module notes)? A start allowed is noted.
    pub fn check(&mut self, quest: FormId, actor: Option<FormId>) -> bool {
        let Some(rule) = self.rules.get(&quest).cloned() else { return true };
        let who = if rule.per_player { actor.and_then(|a| self.who.get(&a).cloned()) } else { Some(String::new()) };
        let why = if self.players < rule.min_players {
            Some(format!("needs {} players on the server ({} now)", rule.min_players, self.players))
        } else {
            match (rule.cooldown, who.as_ref().and_then(|w| self.last.get(&(quest, w.clone())))) {
                (Some(cd), Some(&at)) if self.now - at < cd => {
                    let left = left_words(cd - (self.now - at));
                    Some(rule.message.as_deref().map_or_else(|| format!("available again in {left}"), |m| m.replace("{time}", &left)))
                }
                _ => None,
            }
        };
        match why {
            Some(why) => {
                self.happened.push(Happened::Refused { quest, actor, why });
                false
            }
            None => {
                if let Some(w) = who {
                    self.last.insert((quest, w), self.now);
                }
                self.happened.push(Happened::Started { quest, actor });
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A cooldown per player holds the same player back, not another; the fewest players
    /// hold everyone back; a quest without a rule is never held.
    #[test]
    fn a_rule_holds_a_start() {
        let (q, ann, bob) = (FormId(0x0100_0800), FormId(0xFF00_0001), FormId(0xFF00_0002));
        let mut r = QuestRules { players: 2, now: 1000.0, ..Default::default() };
        r.who.insert(ann, "ann".into());
        r.who.insert(bob, "bob".into());
        r.rules.insert(q, Rule { cooldown: Some(3600.0), per_player: true, min_players: 2, message: Some("back in {time}".into()) });
        assert!(r.check(q, Some(ann)));
        r.now += 60.0;
        assert!(!r.check(q, Some(ann)));
        assert!(matches!(r.happened.last(), Some(Happened::Refused { why, .. }) if why == "back in 59 min"));
        assert!(r.check(q, Some(bob)));
        r.players = 1;
        r.now += 7200.0;
        assert!(!r.check(q, Some(ann)));
        assert!(r.check(FormId(0x0100_0801), Some(ann)));
    }
}
