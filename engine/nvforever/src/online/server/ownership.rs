//! Who owns each part of an online server's character (private fork,
//! docs/design/online-server.md §25, server authority, stage 0): the server or the
//! player's game. The server keeps each player's character on the player's stand-in actor
//! (`online::characters`); a character a client sends is kept with the server's parts taken
//! from the stand-in ([`compose`]), and the stand-in takes the client's parts from it, so
//! it is always current. Stage 0 moved the position to the server (it already was:
//! `online::authority`), stage 1 the inventory; the stages after it move a part at a time by
//! changing [`OWNERS`].

use fnv_game::coop::CoopPlayer;

/// A part of a character ([`fnv_game::coop::CoopPlayer`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// The items, worn ones and their condition, and the scripts' equip locks
    /// (`actor.inventory`, `actor.equip_locks`).
    Inventory,
    /// Health: its damage and the limbs' (`extra.av_damage` of Health and the limb
    /// conditions), dead, unconscious.
    Health,
    /// Every other actor value and the rest of `extra` (factions, karma), but the needs
    /// ([`NEEDS`]).
    Values,
    /// Magic effects on the character (`effects`): what it took and what hit it, the
    /// abilities of its perks and traits, its worn items' enchantments.
    Effects,
    /// Level and XP (`character.level`, `character.xp`).
    Level,
    /// S.P.E.C.I.A.L. as the world holds it, skills, tag skills, perks
    /// (`actor.actor_values`, `character.skill_points`, `tag_skills`, `tag_slots`, `perks`).
    Abilities,
    /// Karma and reputation: karma goes with [`Part::Values`] (changed by the server's
    /// events only, `online::characters`); reputation is the shared game's
    /// (`PlayerState`), not a character's. Its winnings at the casinos
    /// (`character.casino_earnings`, `casino_levels`, `online::wagers`).
    Standing,
    /// Where it is: cell, position and rotation (`actor.cell`, `pos`, `rot`).
    Position,
    /// Everything else: name, look, needs, statistics, notes, Caravan cards, scale, the
    /// view's heading and pitch. Always the client's: [`compose`] starts from its copy.
    Other,
}

/// The needs' actor values (radiation, dehydration, hunger, sleep deprivation): the
/// client's world runs them, so they stay the client's [design: until the server runs a
/// player's surroundings' radiation and the Hardcore needs].
pub const NEEDS: [u16; 4] = [fnv_game::aid::RAD_LEVEL, fnv_game::aid::DEHYDRATION, fnv_game::aid::HUNGER, fnv_game::aid::SLEEP_DEPRIVATION];

/// Who owns a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Server,
    Client,
}

/// Each part's owner. Stage 0: the client's, but the position (the server holds the
/// player's actor where its moves were right, `online::authority`). Stage 1: the inventory
/// too (`online::holdings`). Stage 2: health and the effects of what was taken or hit.
/// Stage 3: the progression (level, XP, perks, skills, S.P.E.C.I.A.L.), karma, the other
/// actor values and every effect; only [`Part::Other`] and the needs (radiation,
/// dehydration, hunger, sleep, [`NEEDS`]), which the client's world runs, stay the
/// client's.
pub const OWNERS: [(Part, Owner); 9] = [
    (Part::Inventory, Owner::Server),
    (Part::Health, Owner::Server),
    (Part::Values, Owner::Server),
    (Part::Effects, Owner::Server),
    (Part::Level, Owner::Server),
    (Part::Abilities, Owner::Server),
    (Part::Standing, Owner::Server),
    (Part::Position, Owner::Server),
    (Part::Other, Owner::Client),
];

/// The owner of `part`.
pub fn owner(part: Part) -> Owner {
    OWNERS.iter().find(|(p, _)| *p == part).map_or(Owner::Client, |(_, o)| *o)
}

/// `part` of `from` put in `into`.
fn take(into: &mut CoopPlayer, from: &CoopPlayer, part: Part) {
    match part {
        Part::Inventory => {
            into.actor.inventory.clone_from(&from.actor.inventory);
            into.actor.equip_locks.clone_from(&from.actor.equip_locks);
        }
        Part::Health => {
            let codes = std::iter::once(fnv_game::actor_values::HEALTH).chain(fnv_game::actor_values::LIMB_CONDITIONS);
            for c in codes {
                match from.extra.av_damage.get(&c) {
                    Some(d) => {
                        into.extra.av_damage.insert(c, *d);
                    }
                    None => {
                        into.extra.av_damage.remove(&c);
                    }
                }
            }
            (into.extra.dead, into.extra.unconscious) = (from.extra.dead, from.extra.unconscious);
        }
        Part::Values => {
            // All but health's part (`Part::Health`) and the needs, which stay as they are.
            let kept = into.clone();
            into.extra.clone_from(&from.extra);
            take(into, &kept, Part::Health);
            for c in NEEDS {
                for (to, was) in [(&mut into.extra.actor_values, &kept.extra.actor_values), (&mut into.extra.av_permanent, &kept.extra.av_permanent), (&mut into.extra.av_damage, &kept.extra.av_damage)] {
                    match was.get(&c) {
                        Some(v) => {
                            to.insert(c, *v);
                        }
                        None => {
                            to.remove(&c);
                        }
                    }
                }
            }
        }
        Part::Effects => into.effects.clone_from(&from.effects),
        Part::Level => {
            into.character.level = from.character.level;
            into.character.xp = from.character.xp;
        }
        Part::Abilities => {
            into.actor.actor_values.clone_from(&from.actor.actor_values);
            into.character.skill_points.clone_from(&from.character.skill_points);
            into.character.tag_skills.clone_from(&from.character.tag_skills);
            into.character.tag_slots.clone_from(&from.character.tag_slots);
            into.character.perks.clone_from(&from.character.perks);
        }
        Part::Standing => {
            into.character.casino_earnings.clone_from(&from.character.casino_earnings);
            into.character.casino_levels.clone_from(&from.character.casino_levels);
        }
        Part::Position => {
            (into.actor.cell, into.actor.pos, into.actor.rot) = (from.actor.cell, from.actor.pos, from.actor.rot);
        }
        // `compose` starts from the client's copy.
        Part::Other => {}
    }
}

/// The character as kept: each part from its owner, `server` the server's copy (its
/// stand-in's, `CoopPlayer::copy_of_actor`, with the character it keeps beside it),
/// `client` what the player's game sent. The stand-in is given the same (its client's
/// parts brought up to date).
pub fn compose(server: &CoopPlayer, client: &CoopPlayer) -> CoopPlayer {
    let mut out = client.clone();
    for part in OWNERS.iter().map(|(p, _)| *p).filter(|p| owner(*p) == Owner::Server) {
        take(&mut out, server, part);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_sim::FormId;

    fn player(pos: f32, caps: i32, health_damage: f64, xp: f64) -> CoopPlayer {
        let mut p: CoopPlayer = serde_json::from_value(serde_json::json!({
            "slot": 2,
            "actor": { "base": "0x00000007", "cell": "0x0000DEAD", "pos": [pos, pos, pos], "rot": [0.0, 0.0, pos], "enabled": true, "deleted": false, "count": 1, "open": false },
            "character": {},
        }))
        .unwrap();
        let mut inv = fnv_sim::Inventory::new();
        inv.add(FormId(0xF), caps);
        p.actor.inventory = Some(inv);
        p.extra.av_damage.insert(16, health_damage);
        p.character.xp = xp;
        p
    }

    /// Stage 1: what is kept is the client's character with the server's position and
    /// items.
    #[test]
    fn the_servers_parts_replace_the_clients() {
        let server = player(100.0, 5, 0.0, 10.0);
        let mut client = player(900.0, 500, 40.0, 2000.0);
        client.character.name = Some("Six".into());
        let kept = compose(&server, &client);
        assert_eq!((kept.actor.pos, kept.actor.rot, kept.actor.cell), (server.actor.pos, server.actor.rot, server.actor.cell), "the position is the server's");
        assert_eq!(kept.actor.inventory.as_ref().map(|i| i.count(FormId(0xF))), Some(5), "the items are the server's");
        assert_eq!((kept.character.xp, kept.character.name.as_deref()), (10.0, Some("Six")), "the XP is the server's, the name the client's");
        assert_eq!(owner(Part::Position), Owner::Server);
        assert_eq!(owner(Part::Inventory), Owner::Server);
        assert_eq!(kept.extra.av_damage.get(&16), Some(&0.0), "stage 2: the health is the server's");
        assert_eq!(OWNERS.iter().filter(|(_, o)| *o == Owner::Server).count(), 8, "stage 3: all but the rest");
    }

    /// Health, karma and every effect are the server's; the needs stay the client's.
    #[test]
    fn health_and_taken_effects_are_the_servers() {
        let mut server = player(1.0, 0, 10.0, 0.0);
        let mut client = player(1.0, 0, 50.0, 0.0);
        client.extra.av_damage.insert(fnv_game::actor_values::KARMA, 3.0);
        client.extra.av_damage.insert(fnv_game::aid::RAD_LEVEL, 120.0);
        server.extra.dead = true;
        let effect = |id: u32, permanent: bool| -> fnv_game::game::ActiveEffect {
            serde_json::from_value(serde_json::json!({"id": id, "target": "0x00000014", "source": "0x00015169", "effect": "0x0001EA42", "index": 0, "magnitude": 1, "duration": 10.0, "elapsed": 0.0, "permanent": permanent})).unwrap()
        };
        client.effects = vec![effect(1, true), effect(2, false)];
        server.effects = vec![effect(3, true), effect(4, false)];
        let kept = compose(&server, &client);
        assert_eq!(kept.extra.av_damage.get(&fnv_game::actor_values::HEALTH), Some(&10.0));
        assert_eq!(kept.extra.av_damage.get(&fnv_game::actor_values::KARMA), None, "the server's other values");
        assert_eq!(kept.extra.av_damage.get(&fnv_game::aid::RAD_LEVEL), Some(&120.0), "the client's radiation");
        assert!(kept.extra.dead);
        assert_eq!(kept.effects.iter().map(|e| e.id).collect::<Vec<_>>(), vec![3, 4]);
    }

    /// Each part is listed once; `Other` is the client's (`compose` starts from it).
    #[test]
    fn every_part_has_one_owner() {
        for (i, (p, _)) in OWNERS.iter().enumerate() {
            assert!(!OWNERS[..i].iter().any(|(q, _)| q == p), "{p:?} twice");
        }
        assert_eq!(owner(Part::Other), Owner::Client);
        // A part moved to the server is taken from its copy.
        let (server, client) = (player(1.0, 7, 3.0, 1.0), player(2.0, 9, 4.0, 2.0));
        let mut out = client.clone();
        take(&mut out, &server, Part::Inventory);
        take(&mut out, &server, Part::Level);
        assert_eq!(out.actor.inventory.as_ref().map(|i| i.count(FormId(0xF))), Some(7));
        assert_eq!((out.character.xp, out.actor.pos), (1.0, client.actor.pos));
    }
}
