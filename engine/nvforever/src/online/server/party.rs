//! The server's side of [`crate::online::party`]: what only an online server runs of it
//! (docs/design/online-server.md §26.153). Moved here unchanged from that file.

#[allow(unused_imports)]
pub(crate) use crate::online::party::*;
use crate::online::lang;
use crate::online::OnlineState;
use bevy::prelude::*;
use nvf_net::net::PlayerId;
use nvf_net::repl::{self, Party, PartyPlace};
use nvf_net::sessions::{Phase, SessionId};
use std::collections::BTreeMap;
use std::fmt::Display;

/// Real seconds between the members' places sent [design: a map's mark need not be newer].
pub(super) const PLACES_EVERY: f32 = 1.0;

/// The parties' settings in force (the defaults until server.toml sets them).
pub fn settings() -> Settings {
    SETTINGS.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// The session a name in the chat means, of the players in the world: its character's
/// name whole (any case), else the one name that starts so.
pub(super) fn named(name: &str, players: &[(SessionId, String)]) -> Option<SessionId> {
    let low = name.trim().to_lowercase();
    if low.is_empty() {
        return None;
    }
    if let Some(p) = players.iter().find(|p| p.1.to_lowercase() == low) {
        return Some(p.0);
    }
    let starts: Vec<&(SessionId, String)> = players.iter().filter(|p| p.1.to_lowercase().starts_with(&low)).collect();
    (starts.len() == 1).then(|| starts[0].0)
}

/// A `/party` line's words as an ask.
pub(super) fn ask_of(words: &str, players: &[(SessionId, String)]) -> Ask {
    let (verb, rest) = words.trim().split_once(char::is_whitespace).map_or((words.trim(), ""), |(v, r)| (v, r.trim()));
    match verb.to_ascii_lowercase().as_str() {
        "" | "list" | "who" => Ask::List,
        "invite" | "add" if !rest.is_empty() => Ask::Invite(named(rest, players)),
        "accept" | "yes" | "join" => Ask::Answer(true),
        "decline" | "no" => Ask::Answer(false),
        "leave" | "quit" => Ask::Leave,
        "kick" | "remove" if !rest.is_empty() => Ask::Kick(named(rest, players)),
        _ => Ask::Usage,
    }
}

/// The server, each frame (module notes).
pub fn party_server(time: Res<Time<Real>>, mut online_state: ResMut<OnlineState>, mut parties: ResMut<Parties>, sessions: Res<crate::online::Sessions>, mut script: Option<ResMut<nvf_play::script::ScriptState>>) {
    let heard = std::mem::take(&mut online_state.repl.party_in);
    let lines = std::mem::take(&mut parties.lines);
    let online_state = &*online_state;
    let parties = &mut *parties;
    let Some(link) = online_state.link.as_ref().filter(|l| l.is_host()) else { return };
    let now = time.elapsed_secs();
    let set = settings();
    // The players in the world, by their characters' names: who may ask and be asked.
    let players: Vec<(SessionId, String)> = sessions
        .iter()
        .filter(|e| e.closing.is_none() && sessions.phase(e.id) == Some(Phase::Playing))
        .filter_map(|e| Some((e.id, online_state.peers.of(e.id)?.name.clone())))
        .collect();
    let playing = |s: SessionId| players.iter().any(|p| p.0 == s);
    let name_of = |s: SessionId| super::scripting::who(online_state, &sessions, s).name;
    let lang_of = |s: SessionId| online_state.langs.get(&s).map_or(lang::ENGLISH, String::as_str).to_string();
    let say = |to: SessionId, key: &str, with: &[(&str, &dyn Display)]| {
        link.send_to(to, repl::pack_notice(&lang::text(&lang_of(to), key, with)));
    };
    // Its usage in the asker's chat, not a notice (§26.138).
    let help = |to: SessionId, key: &str| super::chat::help(link, to, &lang::text(&lang_of(to), key, &[]));
    let mut notes: Vec<Note<SessionId>> = Vec::new();
    // A session ended: out of its party, its invitations void.
    for s in parties.book.known() {
        if !sessions.live(s) {
            notes.extend(parties.book.gone(s));
        }
    }
    notes.extend(parties.book.expire(now));
    // What the players ask.
    let mut asks: Vec<(SessionId, Ask)> = Vec::new();
    for (s, m) in heard {
        match m {
            Party::Invite { player } => asks.push((s, Ask::Invite(sessions.by_public(player)))),
            Party::Answer { yes } => asks.push((s, Ask::Answer(yes))),
            Party::Leave => asks.push((s, Ask::Leave)),
            Party::Kick { player } => asks.push((s, Ask::Kick(sessions.by_public(player)))),
            // A ping: to the sender's party alone, named by the server.
            Party::Ping { blob, .. } if playing(s) && blob.len() <= repl::PARTY_PING_MAX => {
                let (Some(from), Some(party)) = (sessions.public(s), parties.book.party_of(s)) else {
                    debug!("party: {}'s ping dropped: in no party", name_of(s));
                    continue;
                };
                let item = repl::pack_party(&Party::Ping { from, blob });
                for m in parties.book.members(party).map_or(&[][..], |g| g.1).iter().filter(|m| **m != s) {
                    link.send_to(*m, item.clone());
                }
            }
            _ => {}
        }
    }
    asks.extend(lines.into_iter().map(|(s, words)| (s, ask_of(&words, &players))));
    for (s, ask) in asks {
        if !playing(s) {
            continue;
        }
        let done = match ask {
            Ask::Invite(Some(to)) if playing(to) => parties.book.invite(s, to, now, set.max_members).map_err(|r| (r, Some(to))),
            Ask::Kick(Some(to)) if playing(to) => parties.book.kick(s, to).map_err(|r| (r, Some(to))),
            Ask::Invite(_) | Ask::Kick(_) => {
                say(s, "party.refused-no-player", &[]);
                continue;
            }
            Ask::Answer(yes) => {
                let by = parties.book.invited_by(s);
                parties.book.answer(s, yes, set.max_members).map_err(|r| (r, by))
            }
            Ask::Leave => parties.book.leave(s).map_err(|r| (r, None)),
            Ask::List => {
                match parties.book.party_of(s).and_then(|p| parties.book.members(p)) {
                    Some((leader, members)) => {
                        let names = members.iter().map(|m| name_of(*m)).collect::<Vec<_>>().join(", ");
                        say(s, "party.list", &[("count", &members.len()), ("max", &set.max_members), ("names", &names), ("leader", &name_of(leader))]);
                    }
                    None => say(s, "party.none", &[]),
                }
                continue;
            }
            Ask::Usage => {
                help(s, "party.usage");
                continue;
            }
        };
        match done {
            Ok(n) => notes.extend(n),
            Err((why, other)) => {
                let other = other.map_or(String::new(), name_of);
                info!("party: {}'s ask refused: {why:?}{}", name_of(s), if other.is_empty() { String::new() } else { format!(" ({other})") });
                say(s, why.key(), &[("name", &other), ("max", &set.max_members)]);
            }
        }
    }
    // What happened, told to those it concerns, each in its language; and to the scripts.
    for note in &notes {
        match note {
            Note::Invited { by, to } => {
                info!("party: {} invites {}", name_of(*by), name_of(*to));
                say(*by, "party.invited", &[("name", &name_of(*to))]);
            }
            Note::Joined { party, who, members } => {
                let leader = parties.book.members(*party).map_or(*who, |g| g.0);
                info!("party: {} joined party {party} ({} members, leader {})", name_of(*who), members.len(), name_of(leader));
                for m in members {
                    if m == who {
                        say(*m, "party.you-joined", &[("name", &name_of(leader))]);
                    } else {
                        say(*m, "party.joined", &[("name", &name_of(*who))]);
                    }
                }
                super::scripting::emit(nvf_lua::Event::PartyJoin { who: super::scripting::who(online_state, &sessions, *who), party: *party });
            }
            Note::Declined { by, who, expired } => {
                info!("party: {} {} {}'s invitation", name_of(*who), if *expired { "did not answer" } else { "declined" }, name_of(*by));
                if sessions.live(*by) {
                    say(*by, if *expired { "party.expired" } else { "party.declined" }, &[("name", &name_of(*who))]);
                }
            }
            Note::Left { party, who, kicked, rest } => {
                info!("party: {} {} party {party} ({} left in it)", name_of(*who), if *kicked { "was sent out of" } else { "left" }, rest.len());
                if sessions.live(*who) {
                    say(*who, if *kicked { "party.you-kicked" } else { "party.you-left" }, &[]);
                }
                for m in rest {
                    say(*m, if *kicked { "party.kicked" } else { "party.left" }, &[("name", &name_of(*who))]);
                }
                super::scripting::emit(nvf_lua::Event::PartyLeave { who: super::scripting::who(online_state, &sessions, *who), party: *party });
            }
            Note::Leader { party, who, members } => {
                info!("party: {} leads party {party} now", name_of(*who));
                for m in members {
                    say(*m, "party.leader", &[("name", &name_of(*who))]);
                }
            }
            Note::Disbanded { party, last } => {
                info!("party: party {party} is no more");
                say(*last, "party.disbanded", &[]);
                super::scripting::emit(nvf_lua::Event::PartyLeave { who: super::scripting::who(online_state, &sessions, *last), party: *party });
            }
        }
    }
    // Each player's party and invitation, told when they change.
    parties.told.retain(|s, _| sessions.live(*s));
    parties.told_invite.retain(|s, _| sessions.live(*s));
    let public = |s: SessionId| sessions.public(s).unwrap_or(0);
    for &(s, _) in &players {
        let state: (PlayerId, Vec<(PlayerId, String)>) = match parties.book.party_of(s).and_then(|p| parties.book.members(p)) {
            Some((leader, members)) => (public(leader), members.iter().map(|m| (public(*m), name_of(*m))).collect()),
            None => (0, Vec::new()),
        };
        if parties.told.get(&s).map_or(!state.1.is_empty(), |t| *t != state) {
            link.send_to(s, repl::pack_party(&Party::State { leader: state.0, members: state.1.clone() }));
            parties.told.insert(s, state);
        }
        let by = parties.book.invited_by(s);
        let by_public = by.map_or(0, public);
        if parties.told_invite.get(&s).copied().unwrap_or(0) != by_public {
            link.send_to(s, repl::pack_party(&Party::Invited { by: by_public, name: by.map_or(String::new(), name_of) }));
            parties.told_invite.insert(s, by_public);
        }
    }
    // Where the members are, for each other's maps.
    if now - parties.places_at >= PLACES_EVERY {
        parties.places_at = now;
        for party in parties.book.parties() {
            let Some((_, members)) = parties.book.members(party) else { continue };
            let places: Vec<(SessionId, PartyPlace)> = members
                .iter()
                .filter_map(|m| {
                    let &(_, st) = online_state.peers.of(*m)?.samples.back()?;
                    Some((*m, PartyPlace { player: sessions.public(*m)?, place: st.place, feet: st.feet, yaw: st.yaw, health: st.health.min(100) }))
                })
                .collect();
            for m in members.iter().filter(|m| playing(**m)) {
                let others: Vec<PartyPlace> = places.iter().filter(|p| p.0 != *m).map(|p| p.1).collect();
                if !others.is_empty() {
                    link.send_to(*m, repl::pack_party(&Party::Places { places: others }));
                }
            }
        }
    }
    // The membership by stand-in actor, for the game's rules and the scripts.
    if let Some(rt) = script.as_deref_mut().and_then(|s| s.rt.as_mut()) {
        let actor = |s: SessionId| online_state.peers.of(s).and_then(|p| p.actor);
        let mut of = BTreeMap::new();
        let mut leaders = BTreeMap::new();
        for party in parties.book.parties() {
            let Some((leader, members)) = parties.book.members(party) else { continue };
            of.extend(members.iter().filter_map(|m| Some((actor(*m)?, party))));
            leaders.extend(actor(leader).map(|a| (party, a)));
        }
        let want: Option<OnGame> = Some((of, leaders, set));
        if parties.on_game != want {
            if let Some((of, leaders, set)) = &want {
                rt.game.set_online_parties(of.clone(), leaders.clone());
                rt.game.online_parties.xp_range = set.xp_range;
                rt.game.online_parties.xp_bonus = set.xp_bonus;
            }
            parties.on_game = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The first invitation taken makes the party; only its leader invites and sends out;
    /// it holds no more than its most.
    #[test]
    fn a_party_is_made_by_an_invitation_and_led() {
        let mut b: Book<u32> = Book::default();
        assert_eq!(b.invite(1, 1, 0.0, 3), Err(Refusal::Yourself));
        assert_eq!(b.invite(1, 2, 0.0, 3), Ok(vec![Note::Invited { by: 1, to: 2 }]));
        assert_eq!(b.invite(3, 2, 0.0, 3), Err(Refusal::Invited), "it holds 1's invitation");
        assert_eq!((b.party_of(1), b.invited_by(2)), (None, Some(1)), "no party until it is taken");
        assert_eq!(b.answer(2, true, 3), Ok(vec![Note::Joined { party: 1, who: 2, members: vec![1, 2] }]));
        assert_eq!(b.members(1), Some((1, &[1, 2][..])));
        assert_eq!(b.answer(2, true, 3), Err(Refusal::NoInvite));
        assert_eq!(b.invite(2, 3, 1.0, 3), Err(Refusal::NotLeader));
        assert_eq!(b.invite(3, 1, 1.0, 3), Err(Refusal::InParty));
        assert!(b.invite(1, 3, 1.0, 3).is_ok() && b.answer(3, true, 3).is_ok());
        assert_eq!(b.invite(1, 4, 2.0, 3), Err(Refusal::Full));
        assert_eq!(b.kick(2, 3), Err(Refusal::NotLeader));
        assert_eq!(b.kick(1, 4), Err(Refusal::NotMember));
        assert_eq!(b.kick(1, 3), Ok(vec![Note::Left { party: 1, who: 3, kicked: true, rest: vec![1, 2] }]));
        assert_eq!(b.party_of(3), None);
    }

    /// The leader leaving hands the party on; a party of one is no more; a declined or
    /// late invitation is gone.
    #[test]
    fn leaving_hands_the_party_on_or_ends_it() {
        let mut b: Book<u32> = Book::default();
        for who in [2, 3] {
            b.invite(1, who, 0.0, 6).unwrap();
            b.answer(who, true, 6).unwrap();
        }
        assert_eq!(b.leave(1), Ok(vec![Note::Left { party: 1, who: 1, kicked: false, rest: vec![2, 3] }, Note::Leader { party: 1, who: 2, members: vec![2, 3] }]));
        assert_eq!(b.gone(3), vec![Note::Left { party: 1, who: 3, kicked: false, rest: vec![2] }, Note::Disbanded { party: 1, last: 2 }]);
        assert_eq!((b.party_of(2), b.parties().count()), (None, 0));
        assert_eq!(b.leave(2), Err(Refusal::NotInParty));
        b.invite(2, 3, 10.0, 6).unwrap();
        assert_eq!(b.answer(3, false, 6), Ok(vec![Note::Declined { by: 2, who: 3, expired: false }]));
        b.invite(2, 3, 10.0, 6).unwrap();
        assert!(b.expire(10.0 + INVITE_SECONDS - 1.0).is_empty());
        assert_eq!(b.expire(10.0 + INVITE_SECONDS), vec![Note::Declined { by: 2, who: 3, expired: true }]);
        assert_eq!(b.answer(3, true, 6), Err(Refusal::NoInvite));
        // An inviter gone takes its invitation along.
        b.invite(2, 3, 50.0, 6).unwrap();
        assert!(b.gone(2).is_empty());
        assert_eq!(b.invited_by(3), None);
    }

    /// The chat's words: a name whole or the one that starts so.
    #[test]
    fn the_chats_words_name_a_player() {
        let s = |n: u8| SessionId::new(n, 1);
        let players = vec![(s(1), "Ann".to_string()), (s(2), "Annabel".to_string()), (s(3), "Bob".to_string())];
        assert_eq!(named("ann", &players), Some(s(1)), "the whole name first");
        assert_eq!(named("anna", &players), Some(s(2)));
        assert_eq!(named("b", &players), Some(s(3)));
        assert_eq!(named("an", &players), None, "two start so");
        assert_eq!(ask_of("invite bob", &players), Ask::Invite(Some(s(3))));
        assert_eq!(ask_of("kick nobody", &players), Ask::Kick(None));
        assert_eq!(ask_of("", &players), Ask::List);
        assert_eq!(ask_of("accept", &players), Ask::Answer(true));
        assert_eq!(ask_of("invite", &players), Ask::Usage);
    }

    #[test]
    fn the_settings_read_their_keys() {
        let one = |k: &str, v: &str| (k.to_string(), crate::server_config::Val::One(v.to_string()));
        assert_eq!(settings_from(&[]), Ok(Settings::default()));
        assert_eq!(settings_from(&[one("max_members", "4"), one("xp-range", "3000"), one("xp-bonus", "10")]), Ok(Settings { max_members: 4, xp_range: 3000.0, xp_bonus: 0.1 }));
        assert!(settings_from(&[one("max-members", "1")]).is_err());
        assert!(settings_from(&[one("size", "4")]).is_err());
        assert!(shown(&Settings::default()).starts_with("at most 6 members"));
    }
}
