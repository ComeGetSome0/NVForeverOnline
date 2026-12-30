//! The player's game's side of [`crate::online::terminals`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::terminals::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::repl::{self, Term};

/// A player's game, each frame (module notes): the server's list and pages to the screen,
/// what the screen asks to the server.
pub(in crate::online) fn terminals_client(mut online_state: ResMut<OnlineState>, remote: Option<ResMut<nvf_play::terminal::RemoteTerminals>>, mut points: Option<ResMut<nvf_play::pipboy::data::travel::TravelPoints>>, mut progress: ResMut<nvf_play::online::progress::OnlineProgress>) {
    let online_state = &mut *online_state;
    let heard = std::mem::take(&mut online_state.repl.term_in);
    let Some(mut remote) = remote else { return };
    if !online_state.server_heard() {
        remote.refs.clear();
        remote.out.clear();
        nvf_play::activate::take_used(false);
        if !progress.talkers.is_empty() {
            progress.talkers.clear();
        }
        // Off the server its travel points are terminals of their own again (§26.212).
        if let Some(p) = points.as_mut().filter(|p| !p.points.is_empty() || !p.out.is_empty()) {
            p.points.clear();
            p.out.clear();
        }
        return;
    }
    for (_, m) in heard {
        match m {
            Term::Remote { references } => {
                info!("terminals: the server's terminals: {}", references.iter().map(|r| format!("{r:08X}")).collect::<Vec<_>>().join(", "));
                remote.refs = references.into_iter().collect();
            }
            Term::Page(p) => remote.pages.push(nvf_play::terminal::RemotePage { reference: p.reference, page: p.page, header: p.header, body: p.body, rows: p.rows, result: p.result, note: p.note, amount: p.amount }),
            Term::Show { reference } => {
                info!("terminals: the server shows {reference:08X}'s screen (a banker)");
                remote.show.push(reference);
            }
            Term::OpenContainer { reference } => {
                info!("terminals: the server opens container {reference:08X} (a vault)");
                remote.open_container = Some(reference);
            }
            Term::Talkers { bases } => {
                info!("remote talk: {} NPCs have lines only the server has", bases.len());
                progress.talkers = bases.into_iter().map(fnv_sim::FormId).collect();
            }
            Term::Points { points: told } => {
                info!("terminals: the server's travel points: {}", told.iter().map(|(r, n)| format!("{n} ({r:08X})")).collect::<Vec<_>>().join(", "));
                if let Some(p) = points.as_mut() {
                    p.points = told.into_iter().collect();
                }
            }
            _ => {}
        }
    }
    let Some(link) = online_state.link.as_ref() else { return };
    for a in std::mem::take(&mut remote.out) {
        use nvf_play::terminal::RemoteAsk;
        let m = match a {
            RemoteAsk::Open(reference) => Term::Open { reference },
            RemoteAsk::Choose { reference, page, row, serial } => Term::Choose { reference, page, row, serial },
            RemoteAsk::Amount { reference, page, value, serial } => Term::Amount { reference, page, value, serial },
            RemoteAsk::Close(reference) => Term::Close { reference },
        };
        link.send_reliable(None, repl::pack_term(&m));
    }
    // What the player used by hand (§26.303): the server's scripts know which of it matters.
    for reference in nvf_play::activate::take_used(true) {
        link.send_reliable(None, repl::pack_term(&Term::Used { reference }));
    }
    // The trips chosen on a travel point's map (§26.212): the server makes them.
    for (from, to) in points.as_mut().map(|p| std::mem::take(&mut p.out)).unwrap_or_default() {
        link.send_reliable(None, repl::pack_term(&Term::Travel { from, to }));
    }
}
