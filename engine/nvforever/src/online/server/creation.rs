//! The server's side of [`crate::online::creation`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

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
    // New characters on their way to the database: each is let in once it is read back
    // from there, and not before (§26.196).
    for p in std::mem::take(&mut chars.creation.pending) {
        let read = match p.answer.lock() {
            Ok(r) => r.try_recv(),
            Err(_) => Err(std::sync::mpsc::TryRecvError::Disconnected),
        };
        let kept = match read {
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                chars.creation.pending.push(p);
                continue;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => Err("the database's thread is gone".to_string()),
            Ok(Err(e)) => Err(e),
            Ok(Ok(l)) if l.row.is_none() => Err("it was not kept".to_string()),
            Ok(Ok(_)) => Ok(()),
        };
        // Its session ended meanwhile: a kept one is there when it logs in again.
        let Some(session) = sessions.if_live(p.session) else { continue };
        match kept {
            Ok(()) => {
                info!("creation: {}'s new character is in the database: it is let in", p.account);
                let public = chars.characters.made_here(p.session);
                // Its character is loaded: its movement is taken, it is let in (`gate`).
                sessions.character_loaded(session, nvf_net::sessions::CharacterId::new(&p.account, public));
                link.send_to(p.session, repl::pack_account(&Account::SheetAnswer { why: String::new() }));
            }
            Err(e) => {
                error!("creation: {}'s new character could not be kept ({e}): it is not let in", p.account);
                link.send_to(p.session, repl::pack_account(&Account::SheetAnswer { why: "the server could not keep the character: try again".into() }));
            }
        }
    }
    let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) else { return };
    let st = &mut chars.creation;
    for (id, m) in heard {
        let Account::SheetPart { serial, index, total, bytes } = m else { continue };
        // A session logged in (`sessions`): the sheet is its account's.
        let Some(session) = sessions.if_live(id) else { continue };
        let Some(account) = sessions.name(session).map(str::to_string) else { continue };
        let Some(whole) = st.parts.take(id, serial, index, total, bytes) else { continue };
        let answer = |why: String| link.send_to(id, repl::pack_account(&Account::SheetAnswer { why }));
        if !chars.characters.waits_for_sheet(id) || st.pending.iter().any(|p| p.session == id) {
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
                // The character the sheet makes, by the game's rules on the server, goes
                // to the database first; the player is let in when it is read back (above).
                // Before, nothing was kept until its game's first copy came, seconds later:
                // a link lost in between lost the character (§26.196).
                let made = nvf_play::script::with_world(rt, sim, |rt| new_character(&mut rt.game, &sheet));
                match (store, made) {
                    (Some(s), Ok(player)) => {
                        let row = nvf_store::CharacterRow { account: Some(account.clone()), id: chars.characters.making_id(id), ..crate::online::characters::split_items(player) };
                        s.save_character(&account, row);
                        st.pending.push(Pending { session: id, account: account.clone(), answer: std::sync::Mutex::new(s.load_character(&account)) });
                    }
                    // No database, or the sheet's character could not be made here: as
                    // before, kept with its game's first copy.
                    (_, made) => {
                        if let Err(e) = made {
                            warn!("creation: {account}'s character could not be made from its sheet on the server ({e}): kept with its game's first copy");
                        }
                        let public = chars.characters.made_here(id);
                        sessions.character_loaded(session, nvf_net::sessions::CharacterId::new(&account, public));
                        answer(String::new());
                    }
                }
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

/// The character `sheet` makes: the game's own player as it starts, with the sheet put on
/// it by the menus' own steps (`Sheet::apply`), carrying nothing and standing nowhere (it
/// has not entered the world: `characters::never_entered`).
fn new_character(g: &mut fnv_game::Game, sheet: &Sheet) -> Result<fnv_game::online::character::OnlineCharacter, String> {
    let blank = fnv_game::online::character::OnlineCharacter::copy_of_player(g, 2).ok_or("the game has no player of its own")?;
    let ((), mut made) = blank.as_player(g, |g| sheet.apply(g))?;
    made.actor.cell = None;
    made.actor.inventory = None;
    made.character.xp = 0.0;
    Ok(made)
}
