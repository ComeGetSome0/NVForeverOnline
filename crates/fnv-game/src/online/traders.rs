//! Every merchant trades with an online server's players (docs/design/online-server.md
//! §26.237) [owner 2026-12-22: "not all merchants trade, and all of them should"].
//!
//! - **Why some did not** [observed: the ten masters' data, each merchant asked as a
//!   server's player: 45 of 86 offered their trade]: the line that opens the barter menu, or
//!   the greeting that leads to it, asks for a quest's stage or variable, and a server runs
//!   no towns' quests; a few merchants have no line a player can get to at all.
//! - **A merchant** ([`Game::online_merchant`]): an actor with a merchant container that sells
//!   something, by its services or by its container's record. The Caravan players whose
//!   container is only the caps they bet (Ringo, No-bark) are none [observed: caps alone, no
//!   service flag].
//! - **Its trade is always listed** ([`Game::merchant_trade_choice`]): where no line listed opens
//!   the barter menu itself, the travelling merchants' line is added, "I'd like to see your
//!   wares.", whose end script is `ShowBarterMenu` alone [observed: INFO 0x00163CA6]. The words
//!   are the data's own, in its language; a merchant with another voice has no sound for it.
//! - **A trading line always trades** ([`Game::trade_after_line`]): some lines open the menu only
//!   from a good enough reputation and say "Take a look." all the same (the Great Khans'
//!   armourer, INFO 0x001589EF [observed]). The menu opens at the plain price then.
//! - **A merchant does not start a fight** with a player it only dislikes by faction
//!   (`Game::hostility`): the Scorpions' Roller, the Brotherhood's Torres and Schuler. A grudge, a
//!   crime or a script's fight is as before.
//! - **Where a merchant is spoken to** ([`Game::merchant_in_reach`]): beside it, from a little
//!   further than others (one asleep is not where its bed is on the server [observed: Chet,
//!   781 units]), or at the terminal or talking activator that trades for it: the Lucky 38's
//!   vendor stands in a cell of containers, and a terminal's item opens its menu [observed:
//!   TERM 0x0015ECA6].

use crate::data::UnitId;
use crate::dialogue::Choice;
use crate::game::Game;
use fnv_script::ir::{Arg, RefIndex, Stmt};
use fnv_script::unit::RefSlot;
use fnv_sim::forms::BaseData;
use fnv_sim::FormId;
use std::collections::BTreeMap;

/// The travelling merchants' line "Sure. Here's what I've got." [observed: FalloutNV.esm
/// INFO, Goodbye, end script `ShowBarterMenu`].
pub const TRADE_LINE: FormId = FormId(0x0016_3CA6);
/// How far from a merchant (units) its trade may be opened and made [design].
pub const MERCHANT_REACH: f64 = 1200.0;

const CAPS: FormId = FormId(0xF);
const SHOW_BARTER_MENU: u16 = 0x1173;
const SET_TALKING_ACTIVATOR_ACTOR: u16 = 0x1171;

/// The places that trade for a merchant standing elsewhere (module notes), by merchant.
pub(crate) type Counters = BTreeMap<FormId, Vec<FormId>>;

fn named(unit: &crate::data::Compiled, i: RefIndex) -> Option<FormId> {
    match unit.unit.slot(i) {
        Some(RefSlot::Form(f)) => Some(FormId(f)),
        _ => None,
    }
}

impl Game<'_> {
    /// Whether this game is an online server or one of its players' games.
    fn online_trade(&self) -> bool {
        self.online_server || self.online_services
    }

    /// Whether `actor` is a merchant with something to sell (module notes).
    pub fn online_merchant(&self, actor: FormId) -> bool {
        let Some(stock) = self.merchant_container(actor) else { return false };
        if self.services(actor) != 0 {
            return true;
        }
        let base = crate::functions::base_of(self, stock).and_then(|b| self.world.forms.get(b));
        base.is_some_and(|b| matches!(&b.data, BaseData::Container(c) if c.entries.iter().any(|e| e.item != CAPS)))
    }

    /// Whether `actor`, by its factions an enemy of the players, keeps the peace with them all
    /// the same: a merchant on an online server (module notes).
    pub(crate) fn keeps_the_peace(&self, actor: FormId) -> bool {
        self.online_trade() && self.online_merchant(actor)
    }

    /// The reference `unit` calls ShowBarterMenu on; the outer `None`: it does not.
    fn opens_barter(&self, unit: UnitId) -> Option<Option<FormId>> {
        let c = self.data.unit(unit);
        let mut found = None;
        c.program.walk(&mut |s| {
            let Stmt::Call { call } = s else { return };
            if call.opcode == SHOW_BARTER_MENU && found.is_none() {
                found = Some(call.on.and_then(|i| named(c, i)));
            }
        });
        found
    }

    /// Whether line `info` opens the barter menu itself.
    fn line_trades(&self, info: FormId) -> bool {
        self.data.infos.get(&info).is_some_and(|d| d.begin.into_iter().chain(d.end).any(|u| self.opens_barter(u).is_some()))
    }

    /// The trade entry of a merchant whose list has no line that opens the barter menu.
    pub(crate) fn merchant_trade_choice(&self, actor: FormId, listed: &[Choice]) -> Option<Choice> {
        if !self.online_services || !self.online_merchant(actor) || listed.iter().any(|c| self.line_trades(c.info)) {
            return None;
        }
        let dv = self.dialogue_view();
        let def = dv.info(&TRADE_LINE)?;
        let topic = def.topic?;
        Some(Choice {
            topic,
            info: TRADE_LINE,
            chars: dv.choice_text(topic, TRADE_LINE).chars().count(),
            prompt: def.prompt.is_some(),
            goodbye: def.goodbye,
            darkened: false,
            challenge: None,
            dumb: false,
        })
    }

    /// A line's script `unit` ran, said by `speaker`, with `before` barter menus asked for until
    /// then: one that names the menu and did not ask for it opens it now (module notes).
    pub(crate) fn trade_after_line(&mut self, speaker: FormId, unit: UnitId, before: usize) {
        if !self.online_services || self.barter_requests.len() > before {
            return;
        }
        let Some(on) = self.opens_barter(unit) else { return };
        let merchant = on.unwrap_or(speaker);
        if !self.online_merchant(merchant) {
            return;
        }
        tracing::info!("online: {}'s trading line opened no barter menu (its reputation or quest terms): opened at the plain price", self.data.name(merchant));
        if let Err(e) = crate::functions::misc::barter_with(self, merchant, 0) {
            tracing::warn!("online: {}'s barter menu does not open: {e}", self.data.name(merchant));
        }
    }

    /// An online server's merchant that starts disabled, waiting for a quest or a scene of its
    /// own that the server does not run, stands in the world from now on (the vendors file's
    /// `present`, nvforever `online::server::vendors`). Whether it was missing.
    pub fn bring_merchant(&mut self, merchant: FormId) -> bool {
        if self.is_dead(merchant) || self.world.is_enabled(merchant).unwrap_or(true) {
            return false;
        }
        crate::functions::refs::enable_ref(self, merchant, false).is_ok() && self.world.is_enabled(merchant).unwrap_or(false)
    }

    /// The terminals and talking activators that trade for a merchant (module notes), found
    /// once.
    fn trade_counters(&self) -> &Counters {
        self.trade_counters.get_or_init(|| {
            let data = self.data;
            // Bases and references that trade for each merchant.
            let mut at_base: Vec<(FormId, FormId)> = Vec::new();
            let mut out = Counters::new();
            for (&t, d) in &data.terminals {
                let on = d.items.iter().filter_map(|i| self.opens_barter(i.unit?)?);
                at_base.extend(on.map(|m| (t, m)));
            }
            for c in &data.units {
                c.program.walk(&mut |s| {
                    let Stmt::Call { call } = s else { return };
                    let Some(Arg::Ref(a)) = call.args.first().filter(|_| call.opcode == SET_TALKING_ACTIVATOR_ACTOR) else { return };
                    if let (Some(place), Some(m)) = (call.on.and_then(|i| named(c, i)), named(c, *a)) {
                        out.entry(m).or_default().push(place);
                    }
                });
            }
            for (&r, p) in self.world.placed.iter() {
                out_of(&at_base, p.base, |m| out.entry(m).or_default().push(r));
            }
            out.retain(|m, _| self.world.placed.get(*m).is_some_and(|p| p.merchant_container.is_some()));
            tracing::info!("online: {} merchants trade at a terminal or an intercom of theirs", out.len());
            out
        })
    }

    /// Whether `player`'s actor may trade with `merchant` from where it stands (module notes),
    /// in `world` (an online server's, whose game does not hold it between frames).
    pub fn merchant_in_reach(&self, world: &fnv_sim::World, player: FormId, merchant: FormId) -> Result<(), String> {
        let away = crate::nvse_showoff5::distance_in(world, player, merchant);
        if away.is_some_and(|d| d <= MERCHANT_REACH) {
            return Ok(());
        }
        let counters = self.trade_counters().get(&merchant).map_or(&[][..], Vec::as_slice);
        if counters.iter().any(|&c| crate::online_fns::in_reach_of(world, player, c).is_ok()) {
            return Ok(());
        }
        Err(match away {
            Some(d) => format!("{d:.0} units away, more than {MERCHANT_REACH}"),
            None => format!("{merchant} is not in the player's space"),
        })
    }
}

/// `then` for each merchant `base` trades for.
fn out_of(at_base: &[(FormId, FormId)], base: FormId, mut then: impl FnMut(FormId)) {
    for (_, m) in at_base.iter().filter(|(b, _)| *b == base) {
        then(*m);
    }
}
