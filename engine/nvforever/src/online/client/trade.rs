//! The player's game's side of `crate::online::server::trade` (barter and crafting): what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Trade};

/// The barters and recipes asked and not answered yet: (serial, message), in the order they
/// went. On a new stream of the server's they go again (online-server.md §26.251): the ask or
/// its answer may have been lost with the old one, and the menu waited for good. The server
/// makes a number once, and answers one it has made as it did the first (`server::ops`).
#[derive(Default)]
pub struct Waiting {
    asked: Vec<(u32, Vec<u8>)>,
    /// The server's stream they went on (`Repl::generation`).
    generation: u32,
}

impl Waiting {
    /// What to send again now that the server's stream is number `generation`.
    fn again(&mut self, generation: u32) -> Vec<(u32, Vec<u8>)> {
        if std::mem::replace(&mut self.generation, generation) == generation {
            return Vec::new();
        }
        self.asked.clone()
    }
}

/// A player's game, each frame (module notes): its barter and crafting asked of the
/// server, and the server's answers taken.
pub fn trades_client(mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut online: Option<ResMut<nvf_play::menu::OnlineTrade>>, mut waiting: Local<Waiting>) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.trade_in);
    let on = online_state.server_heard();
    let Some(ot) = online.as_deref_mut() else { return };
    ot.on = on;
    let Some(link) = online_state.link.as_ref().filter(|_| on) else {
        *waiting = Waiting::default();
        return;
    };
    for (serial, item) in waiting.again(online_state.repl.generation) {
        info!("trade: the server's stream started again: #{serial} is asked again");
        link.send_reliable(None, item);
    }
    {
        for (serial, ask) in std::mem::take(&mut ot.asks) {
            // What it takes from the player, its own game's moves once the server says
            // Done: no use of its own (`holdings`).
            let takes: Vec<(u32, i32)> = match &ask {
                nvf_play::menu::TradeAsk::Barter { sell, paid, .. } => sell.iter().copied().chain((*paid < 0).then_some((nvf_play::menu::model::CAPS.0, -*paid))).collect(),
                nvf_play::menu::TradeAsk::Craft { times, uses, .. } => uses.iter().map(|&(f, n)| (f, n.saturating_mul(*times as i32))).collect(),
            };
            chars.characters.trade_takes.insert(serial, takes);
            let m = match ask {
                nvf_play::menu::TradeAsk::Barter { merchant, stock, sell, buy, paid, units } => {
                    // The units it moves, ahead of the barter itself (§26.200).
                    let wire = |l: &[nvf_play::menu::TradeUnits]| l.iter().map(|&(f, n, c, m)| (f, n, repl::unit_condition(c), m)).collect::<Vec<_>>();
                    let units = repl::pack_trade(&Trade::Units { serial, sold: wire(&units[0]), bought: wire(&units[1]) });
                    link.send_reliable(None, units.clone());
                    waiting.asked.push((serial, units));
                    Trade::Barter { serial, merchant, stock, sell, buy, paid }
                }
                nvf_play::menu::TradeAsk::Craft { recipe, times, uses, makes } => Trade::Craft { serial, recipe, times: times.min(i32::MAX as u32) as i32, uses, makes },
            };
            let item = repl::pack_trade(&m);
            link.send_reliable(None, item.clone());
            waiting.asked.push((serial, item));
        }
        for (_, m) in heard {
            if let Trade::Done { serial } | Trade::Refused { serial, .. } = &m {
                waiting.asked.retain(|(s, _)| s != serial);
            }
            match m {
                Trade::Done { serial } => {
                    for (f, n) in chars.characters.trade_takes.remove(&serial).unwrap_or_default() {
                        chars.characters.excuse(f, n);
                    }
                    ot.answers.push((serial, None));
                }
                Trade::Refused { serial, why } => {
                    chars.characters.trade_takes.remove(&serial);
                    ot.answers.push((serial, Some(why)));
                }
                Trade::Prices { merchant, stock, buy, sell } => {
                    info!("trade: the server's prices with {merchant:#010X} (goods in {stock:#010X}): buying {buy:.3}, selling {sell:.3}");
                    ot.prices.push((merchant, [buy, sell]));
                }
                Trade::Restocked { stock } => online_state.stash.heard_restock(stock),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unanswered_trade_is_asked_again_once_a_new_stream() {
        let mut w = Waiting::default();
        assert!(w.again(1).is_empty(), "the first stream: nothing was asked");
        w.asked = vec![(7, vec![1]), (7, vec![2])];
        assert!(w.again(1).is_empty(), "the same stream carries them");
        assert_eq!(w.again(2), vec![(7, vec![1]), (7, vec![2])]);
        assert!(w.again(2).is_empty());
    }
}
