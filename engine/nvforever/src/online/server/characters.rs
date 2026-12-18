//! The server's side of [`crate::online::characters`]: what only an online server runs of it
//! (docs/design/online-server.md §26.156). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::characters::*;
use bevy::prelude::*;
use fnv_sim::inventory::Extra;
use fnv_sim::FormId;
use nvf_net::sessions::SessionId;

/// Take `n` of `item` off `inv`, the units with the mod flags `mods` first (the nearest to
/// `condition` among them), then any (§26.41). The groups taken, those first.
pub(in crate::online) fn take_like(inv: &mut fnv_sim::Inventory, item: FormId, n: i32, mods: u8, condition: Option<f32>) -> Vec<(Extra, i32)> {
    use fnv_sim::inventory::Pick;
    let want = condition.unwrap_or(1.0);
    let best = inv.groups().filter(|(f, e, _)| *f == item && !e.live && e.mods == mods).map(|(_, e, _)| e).min_by(|a, b| (a.condition_or_whole() - want).abs().total_cmp(&(b.condition_or_whole() - want).abs()));
    let mut out = Vec::new();
    if let Some(e) = best {
        out = inv.take_at(item, n, Pick::row(e.condition, mods));
    }
    let left = n - out.iter().map(|g| g.1).sum::<i32>();
    if left > 0 {
        out.extend(inv.take_at(item, left, Pick { condition: None, mods: Some(mods) }));
    }
    let left = n - out.iter().map(|g| g.1).sum::<i32>();
    if left > 0 {
        out.extend(inv.take(item, left));
    }
    out
}

/// [`held`], with the player's stand-in `actor`.
/// The mod flags of the unit of `weapon` player `id`'s stand-in has in use (§26.37).
pub(super) fn mods_held(k: &Kept, actor: Option<FormId>, world: &fnv_sim::World<'_>, id: SessionId, weapon: FormId) -> u8 {
    let Some(last) = k.last.get(&id) else { return 0 };
    let inv = match actor.filter(|_| !last.to_put).and_then(|a| world.peek(a)) {
        Some(s) => s.inventory.as_ref(),
        None => last.player.actor.inventory.as_ref(),
    };
    inv.map_or(0, |i| i.mods_in_use(weapon))
}

/// `f` on player `id`'s character as the game's player (`OnlineCharacter::as_player`), which
/// keeps nothing of what `f` does to it: a reading of its skills and items by the game's
/// rules (`online::server::checks`).
pub(in crate::online) fn as_character<R>(k: &Kept, id: SessionId, actor: Option<FormId>, rt: &mut nvf_play::script::Runtime, sim: &mut nvf_play::sim::SimState, f: impl FnOnce(&mut fnv_game::Game) -> R) -> Result<R, String> {
    let base = server_character(k, id, actor, rt, sim).ok_or("no character known")?;
    nvf_play::script::with_world(rt, sim, |rt| base.as_player(&mut rt.game, f)).map(|r| r.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvf_net::net;
    use std::time::Instant;

    /// A drop takes the unit the player's game says it dropped (§26.41): the modded one
    /// among plain ones, the nearest in condition, else any.
    /// A client welcomed anew by a server that started again asks for its character
    /// again and sends no intents until the server's copy is on (§26.53); its intents'
    /// numbers go on. A first welcome changes nothing.
    #[test]
    fn a_server_started_again_is_asked_for_the_character_again() {
        let mut k = Kept::default();
        k.server_anew();
        assert!(k.ready.is_none() && k.asked.is_none());
        k.ready = Some(Instant::now());
        k.sent = Some(Instant::now());
        k.asked = Some(Instant::now());
        k.sent_leaving = true;
        k.level_known = Some(7);
        k.tracker.serial = 41;
        k.trade_takes.insert(3, vec![(0x0F, 10)]);
        k.server_anew();
        assert!(k.ready.is_none(), "not ready: client_holdings sends no intents, the character is asked for");
        assert!(k.asked.is_none() && k.sent.is_none() && !k.sent_leaving && k.level_known.is_none() && k.trade_takes.is_empty());
        assert_eq!(k.tracker.serial, 41);
    }

    #[test]
    fn a_drop_takes_the_unit_told() {
        const GUN: FormId = FormId(0x7EA24);
        let mut inv = fnv_sim::Inventory::new();
        inv.add(GUN, 3);
        inv.add_extra(GUN, 1, Extra { mods: 7, condition: Some(0.4), ..Default::default() });
        inv.add_extra(GUN, 1, Extra { mods: 7, condition: Some(0.9), ..Default::default() });
        let took = take_like(&mut inv, GUN, 1, 7, Some(0.85));
        assert_eq!(took, vec![(Extra { mods: 7, condition: Some(0.9), ..Default::default() }, 1)]);
        let took = take_like(&mut inv, GUN, 2, 7, Some(0.85));
        assert_eq!(took.iter().map(|g| (g.0.mods, g.1)).collect::<Vec<_>>(), vec![(7, 1), (0, 1)]);
        assert_eq!(inv.count(GUN), 2);
    }

    #[test]
    fn a_character_goes_in_parts_and_comes_back_whole_in_any_order() {
        let bytes: Vec<u8> = (0..20_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        let sent = parts(SessionId::new(3, 1), 9, &bytes);
        assert!(sent.len() > 1);
        let mut r = nvf_net::parts::Reassembly::default();
        let mut whole = None;
        for p in sent.into_iter().rev() {
            if let net::Progress::CharacterPart { serial, index, total, bytes, .. } = p {
                whole = r.take(3, serial, index, total, bytes).or(whole);
            }
        }
        assert_eq!(whole.as_deref(), Some(&bytes[..]));
    }

    /// A test's forged item reads from its setting.
    #[test]
    fn a_forge_setting_reads() {
        assert_eq!(forge_of("items:15169:3"), Some((0x15169, 3)));
        assert_eq!(forge_of("items:0x0000000F:250"), Some((0xF, 250)));
        assert_eq!(forge_of("items:15169:0"), None);
        assert_eq!(forge_of("caps:1:1"), None);
    }

    /// A sync goes in parts and reads back as the server's counts.
    #[test]
    fn a_sync_reads_back_as_the_servers_counts() {
        let counts: std::collections::BTreeMap<u32, i32> = [(0xF, 250), (0x15169, 3)].into_iter().collect();
        let mut r = nvf_net::parts::Reassembly::default();
        let mut whole = None;
        let body = SyncBody { items: counts.clone(), ..Default::default() };
        for p in sync_parts(SessionId::new(2, 1), 5, &body) {
            if let net::Progress::CharSync { serial, index, total, bytes, .. } = p {
                whole = r.take(0, serial, index, total, bytes).or(whole);
            }
        }
        assert_eq!(SyncBody::from_bytes(&whole.unwrap()).unwrap(), body);
        // With the character and its attributes.
        let whole = SyncBody { items: counts, character: Some(fnv_game::online::character::Character { level: Some(7), xp: 2100.0, ..Default::default() }), special: Some([("Strength".to_string(), 6.0)].into_iter().collect()), needs: Some([10.0, 120.5, 40.0, 0.0]), units: Some(vec![(0x0002_9F21, 1, 4200, 3)]) };
        assert_eq!(SyncBody::from_bytes(&whole.to_bytes()).unwrap(), whole);
    }

    /// A character's items go out as rows and come back as the same inventory groups,
    /// worn, damaged and modded ones apart; one kept before rows keeps its own.
    #[test]
    fn a_characters_items_are_rows_and_come_back_as_they_were() {
        let mut inv = fnv_sim::Inventory::new();
        inv.add(FormId(0x0000_000F), 250);
        inv.add_extra(FormId(0x0000_0E3D), 1, fnv_sim::inventory::Extra { condition: Some(0.4), equipped: true, mods: 2, ..Default::default() });
        inv.add_extra(FormId(0x0000_0E3D), 2, fnv_sim::inventory::Extra { condition: Some(1.0), ..Default::default() });
        let mut player: fnv_game::online::character::OnlineCharacter = serde_json::from_value(serde_json::json!({
            "slot": 2,
            "actor": { "base": "0x00000007", "cell": null, "pos": [0.0, 0.0, 0.0], "rot": [0.0, 0.0, 0.0], "enabled": true, "deleted": false, "count": 1, "open": false },
            "character": {},
        }))
        .unwrap();
        player.character.level = Some(4);
        player.character.xp = 812.0;
        player.actor.inventory = Some(inv.clone());
        let row = split_items(player.clone());
        assert_eq!((row.level, row.xp, row.items.len()), (4, 812.0, 3));
        assert!(!String::from_utf8_lossy(&row.state).contains("inventory\":{"), "the state keeps no items");
        let back = join_items(&row).unwrap();
        assert_eq!(back.actor.inventory.as_ref().map(|i| i.groups().collect::<Vec<_>>()), Some(inv.groups().collect()));
        assert_eq!(back, player);
        // Schema 1's row: its items in its state, no rows.
        let old = nvf_store::CharacterRow { state: serde_json::to_vec(&player).unwrap(), level: 0, xp: 0.0, items: Vec::new(), account: None, rev: 0, id: 0 };
        assert_eq!(join_items(&old).unwrap(), player);
    }
}
