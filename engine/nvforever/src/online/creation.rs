//! Making a character on an online server (private fork, docs/design/online-server.md
//! §17.3, phase A1): a player logged in to an account the server keeps no character for
//! makes one in the engine's own menus, opened one after another without the opening's
//! quest, and the server checks the sheet by the menus' rules before it keeps anything.
//!
//! - **The client** (`online::characters` tells it none is kept) opens the race menu (the
//!   character creator, 1036, drawn in its studio: not in the world it has not joined
//!   yet), a plain S.P.E.C.I.A.L. window (`nvf_play::special_window`,
//!   in place of the Vigor Tester's menu 1074: the owner, 2026-12-01), the tag skills
//!   (1048) and the traits (1084), each once the one before it closed; then it sends the
//!   sheet (`fnv_game::chargen::Sheet`, in parts) and waits. No name menu: the character
//!   has its account's name (§26.10), which the server puts on the sheet itself. Taken: its character is kept
//!   from then on. Refused: it is told why and the menus open again.
//! - **The server** takes a sheet only from a player logged in to an account with no
//!   character, checks it (`Sheet::check_in`: attributes 1 to 10 adding up to 40, three
//!   different taggable skills, at most the load order's number of traits, a name, a
//!   playable adult race of the actor records), and answers. A taken sheet lets the
//!   player's character be kept (`characters::Kept::made_here`) and brings it to the
//!   first-join point with the starting kit (`online::life`); a refused one is in the audit.
//!
//! Test aid `NVF_ONLINE_TEST_SHEET=<JSON>`: what the sheet says in place of the menus'
//! (any of `special`, `tags`, `traits`), put on the player before it is sent; a
//! refused one is not made again.
//!
//! Not yet [design]: a later character's values checked against its sheet (P6: the
//! server holds the character), several characters an account. Log: `creation: ...`.

use super::OnlineState;
use bevy::prelude::*;
use fnv_game::chargen::Sheet;
use fnv_game::game::menus;
use nvf_net::repl::{self, Account};

/// The menus a new character goes through, in order.
const STEPS: [u16; 4] = [menus::RACE, menus::LOVE_TESTER, menus::TAG_SKILLS, menus::TRAITS];

/// The test aid (module notes).
const SHEET_ENV: &str = "NVF_ONLINE_TEST_SHEET";

/// Both sides' state (module notes).
#[derive(Default)]
pub struct Creation {
    /// The client: the menu step, whether its menu is open, the sheet sent (its serial),
    /// and a refused test aid's sheet (not made again).
    step: usize,
    opened: bool,
    sent: bool,
    serial: u32,
    stopped: bool,
    /// The server: sheets in parts, by sender.
    parts: nvf_net::parts::Reassembly<nvf_net::sessions::SessionId>,
}

/// The test aid's sheet over the menus' (module notes).
fn with_test_aid(sheet: Sheet) -> Sheet {
    match nvf_play::online_aid(SHEET_ENV) {
        Some(json) => sheet_over(sheet, &json),
        None => sheet,
    }
}

/// `json`'s fields (any of `special`, `tags`, `traits`) over `sheet`'s; JSON that
/// does not read leaves the sheet as it is.
fn sheet_over(mut sheet: Sheet, json: &str) -> Sheet {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return sheet };
    if let Some(s) = v.get("special").and_then(|s| serde_json::from_value::<[i32; 7]>(s.clone()).ok()) {
        sheet.special = s;
    }
    if let Some(t) = v.get("tags").and_then(|t| serde_json::from_value::<Vec<u16>>(t.clone()).ok()) {
        sheet.tags = t;
    }
    if let Some(t) = v.get("traits").and_then(|t| serde_json::from_value::<Vec<fnv_sim::FormId>>(t.clone()).ok()) {
        sheet.traits = t;
    }
    sheet
}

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

/// A player's game, each frame (module notes).
pub fn make_characters_client(
    mut online_state: ResMut<OnlineState>, mut chars: ResMut<crate::online::ServerCharacters>, mut sessions: ResMut<crate::online::Sessions>,
    mut script: Option<ResMut<nvf_play::script::ScriptState>>,
    mut sim: Option<ResMut<nvf_play::sim::SimState>>,
    mut corner: Option<ResMut<nvf_play::corner_messages::CornerMessages>>,
    mut special: Option<ResMut<nvf_play::special_window::SpecialWindow>>,
) {
    let chars = &mut *chars;
    let online_state = &mut *online_state;
    let heard = sessions.accounts.take_sheets();
    let Some(link) = online_state.link.as_ref() else {
        chars.creation = Creation::default();
        return;
    };
    // Only once the server was heard (its rules and world on their way).
    if !online_state.server_heard() {
        return;
    }
    let (Some(rt), Some(sim)) = (script.as_deref_mut().and_then(|s| s.rt.as_mut()), sim.as_deref_mut()) else { return };
    if !chars.characters.to_make() {
        chars.creation.step = 0;
        chars.creation.opened = false;
        chars.creation.sent = false;
        return;
    }
    let st = &mut chars.creation;
    for (_, m) in heard {
        let Account::SheetAnswer { why } = m else { continue };
        st.sent = false;
        if why.is_empty() {
            info!("creation: the server took this character: it is kept from now on");
            if let Some(c) = corner.as_deref_mut() {
                c.push("Character made".into());
            }
            chars.characters.made(rt.game.player_level() as i32);
            st.step = 0;
            return;
        }
        warn!("creation: the server refused this character: {why}");
        if let Some(c) = corner.as_deref_mut() {
            c.push(format!("Character refused: {why}").into());
        }
        if nvf_play::online_aid(SHEET_ENV).is_some() {
            st.stopped = true;
        } else {
            st.step = 0;
            st.opened = false;
        }
    }
    if st.stopped || st.sent {
        return;
    }
    // The menus, one after another.
    if st.step < STEPS.len() {
        // The S.P.E.C.I.A.L.: the plain window in place of the Vigor Tester's menu (the
        // test aid's sheet says it: none is shown).
        if STEPS[st.step] == menus::LOVE_TESTER {
            let Some(w) = special.as_deref_mut() else {
                st.step += 1;
                return;
            };
            match (w.is_open(), st.opened) {
                (false, false) if nvf_play::online_aid(SHEET_ENV).is_some() => st.step += 1,
                (false, false) => {
                    let sheet = nvf_play::script::with_world(rt, sim, |rt| fnv_game::chargen::SpecialSheet::for_menu(&mut rt.game));
                    w.open(sheet);
                    st.opened = true;
                }
                (false, true) => {
                    if let Some(s) = w.take_done() {
                        nvf_play::script::with_world(rt, sim, |rt| s.apply(&mut rt.game));
                        info!("creation: S.P.E.C.I.A.L. {:?}", s.values);
                    }
                    st.step += 1;
                    st.opened = false;
                }
                _ => {}
            }
            return;
        }
        match (rt.game.open_menu_code(), st.opened) {
            (None, false) => {
                if st.step == 0 {
                    info!("creation: the server keeps no character for this account: making one");
                }
                // The character creator in its studio, not in the world this player has
                // not joined yet (the owner, 2026-12-01: Goodsprings showed behind it).
                if STEPS[st.step] == menus::RACE {
                    rt.game.race_menu = fnv_game::game::RaceMenu::Creator;
                    rt.game.race_menu_studio = true;
                }
                rt.game.open_menu(STEPS[st.step]);
                st.opened = true;
            }
            (None, true) => {
                st.step += 1;
                st.opened = false;
            }
            _ => {}
        }
        return;
    }
    // The sheet, in parts.
    let sheet = nvf_play::script::with_world(rt, sim, |rt| {
        let mut sheet = with_test_aid(Sheet::of_player(&mut rt.game));
        if let Some(n) = sessions.accounts.name() {
            sheet.name = n.to_string();
        }
        sheet.apply(&mut rt.game);
        sheet
    });
    let bytes = serde_json::to_vec(&sheet).unwrap_or_default();
    st.serial = st.serial.wrapping_add(1);
    let chunks = nvf_net::parts::pack(&bytes);
    let total = chunks.len() as u16;
    for (i, c) in chunks.into_iter().enumerate() {
        link.send_reliable(None, repl::pack_account(&Account::SheetPart { serial: st.serial, index: i as u16, total, bytes: c }));
    }
    st.sent = true;
    info!("creation: this character's sheet sent to the server ({:?}, S.P.E.C.I.A.L. {:?}, tags {:?}, {} traits)", sheet.name, sheet.special, sheet.tags, sheet.traits.len());
}

impl Creation {
    /// A closed session's share (`server::sessions::release`): its sheet's parts.
    pub(in crate::online) fn forget(&mut self, slot: nvf_net::sessions::SessionId) {
        self.parts.retain(|id| id != slot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet() -> Sheet {
        Sheet { look: None, name: "Six".into(), special: [5; 7], tags: vec![32, 33, 34], traits: Vec::new() }
    }

    /// The test aid's JSON puts what it names over the menus' sheet and leaves the rest;
    /// JSON that does not read changes nothing.
    #[test]
    fn the_test_sheet_puts_what_it_names() {
        let s = sheet_over(sheet(), r#"{"special":[10,10,10,1,1,4,4]}"#);
        assert_eq!(s.name, "Six", "the account's, not the aid's");
        assert_eq!(s.special, [10, 10, 10, 1, 1, 4, 4]);
        assert_eq!(s.tags, vec![32, 33, 34], "not named: kept");
        assert_eq!(sheet_over(sheet(), "not json"), sheet());
        assert_eq!(sheet_over(sheet(), r#"{"special":[1,2]}"#), sheet(), "a field that does not read is left");
    }
}
