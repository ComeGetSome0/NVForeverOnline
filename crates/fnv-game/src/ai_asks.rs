//! What the parent repository's `fnv-ai` asks of the game that this fork has no part
//! for (its co-op of two games and its code mods are not in the online fork), answered
//! as a single game without them answers [design, docs/design/online-server.md §26.126].
//! Each keeps the name the parent gives it, so `fnv-ai` is taken from the parent as it
//! is.

use crate::game::Game;
use fnv_sim::form::FormId;

impl crate::game::RefExtra {
    /// Dead or knocked out: lying on the ground.
    pub fn fallen(&self) -> bool {
        self.dead || self.knocked_out.is_some()
    }
}

impl Game<'_> {
    /// Whether `r` lets go of the furniture it uses or has kept: fallen
    /// ([`crate::game::RefExtra::fallen`]) or not present (disabled or deleted).
    pub fn lets_go_of_furniture(&self, r: FormId) -> bool {
        !self.present(r) || self.extra.get(&r).is_some_and(|e| e.fallen())
    }

    /// Whether a conversation with a player holds `actor` where it stands while the
    /// world runs on. The parent's rule is its co-op's; here nothing holds it this way
    /// (a single game's conversation stops game time, an online server has none).
    pub fn in_player_conversation(&self, _actor: FormId) -> bool {
        false
    }

    /// A buy or sell price as a code mod's hook would change it: unchanged, there are
    /// no code mods here.
    pub fn barter_quote(&mut self, _vendor: FormId, _item: FormId, _buying: bool, caps: f64) -> f64 {
        caps
    }

    /// Whether an open menu or a conversation holds game time: [`Game::in_menu`].
    pub fn time_held(&self) -> bool {
        self.in_menu()
    }

    /// Whether the player is in a conversation with this actor, also between its lines.
    pub fn talks_with_player(&self, actor: FormId) -> bool {
        self.dialogue.as_ref().is_some_and(|c| c.actor == actor)
    }

    /// Frenzied (Aggression 3 or more, as a frenzy sets it): it attacks friend and foe.
    pub fn is_frenzied(&mut self, actor: FormId) -> bool {
        !self.is_any_player(actor) && crate::functions::actor::actor_value(self, actor, crate::actor_values::AGGRESSION).is_ok_and(|v| v >= 3.0)
    }
}
