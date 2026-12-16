//! The player's game's side of [`crate::online::creation`]: what only a player's game runs of it
//! (docs/design/online-server.md §26.155). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::creation::*;
use crate::online::OnlineState;
use bevy::prelude::*;
use fnv_game::chargen::Sheet;
use fnv_game::game::menus;
use nvf_net::repl::{self, Account};

/// The menus a new character goes through, in order.
pub(super) const STEPS: [u16; 4] = [menus::RACE, menus::LOVE_TESTER, menus::TAG_SKILLS, menus::TRAITS];

/// The test aid (module notes).
pub(super) const SHEET_ENV: &str = "NVF_ONLINE_TEST_SHEET";

/// The test aid's sheet over the menus' (module notes).
pub(super) fn with_test_aid(sheet: Sheet) -> Sheet {
    match nvf_play::online_aid(SHEET_ENV) {
        Some(json) => sheet_over(sheet, &json),
        None => sheet,
    }
}

/// `json`'s fields (any of `special`, `tags`, `traits`) over `sheet`'s; JSON that
/// does not read leaves the sheet as it is.
pub(super) fn sheet_over(mut sheet: Sheet, json: &str) -> Sheet {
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
