//! The server's side of [`crate::online::creation`]: what only an online server runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::creation::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::chargen::Sheet;
use nvf_net::repl::{self, Account};

/// The server, each frame (module notes).
pub fn make_characters_server(
    mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut sessions: ResMut<crate::online::Sessions>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    actor_world: Option<Res<crate::actors::ActorWorld>>,
) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let heard = sessions.accounts.take_sheets();
    let Some(link) = online_state.link.as_ref() else {
        chars.creation = Creation::default();
        return;
    };
    let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) else { return };
    let st = &mut chars.creation;
    for (id, m) in heard {
        let Account::SheetPart { serial, index, total, bytes } = m else { continue };
        // A session logged in (`sessions`): the sheet is its account's.
        let Some(session) = sessions.if_live(id) else { continue };
        let Some(account) = sessions.name(session).map(str::to_string) else { continue };
        let Some(whole) = st.parts.take(id, serial, index, total, bytes) else { continue };
        let answer = |why: String| link.send_to(id, repl::pack_account(&Account::SheetAnswer { why }));
        if !chars.characters.waits_for_sheet(id) {
            warn!("creation: {account} sent a sheet, and has a character or is making none here: not taken");
            continue;
        }
        let sheet = match serde_json::from_slice::<Sheet>(&whole) {
            // The name is the account's, whatever the sheet says.
            Ok(s) => Sheet { name: account.clone(), ..s },
            Err(e) => {
                answer(format!("the sheet does not read ({e})"));
                continue;
            }
        };
        // The look's race: a playable adult race of the actor records (none chosen:
        // the player's own).
        let race_ok = sheet.look.as_ref().is_none_or(|l| actor_world.as_deref().is_some_and(|w| w.actors.races.get(&l.race).is_some_and(|r| r.playable && !r.child)));
        let checked = nvf_play::script::with_world(rt, sim, |rt| sheet.check_in(&mut rt.game, race_ok));
        let store = chars.characters.store();
        match checked {
            Ok(()) => {
                info!("creation: {account}'s new character {:?} is taken (S.P.E.C.I.A.L. {:?}, tags {:?}, {} traits)", sheet.name, sheet.special, sheet.tags, sheet.traits.len());
                if let Some(s) = store {
                    s.audit("character made", &account, &format!("{:?}, S.P.E.C.I.A.L. {:?}", sheet.name, sheet.special));
                }
                let public = chars.characters.made_here(id);
                // Its character is loaded: its movement is taken, it is let in (`gate`).
                sessions.character_loaded(session, nvf_net::sessions::CharacterId::new(&account, public));
                answer(String::new());
            }
            Err(why) => {
                warn!("creation: {account}'s sheet is refused: {why}");
                if let Some(s) = store {
                    s.audit("character refused", &account, &why);
                }
                answer(why);
            }
        }
    }
}
