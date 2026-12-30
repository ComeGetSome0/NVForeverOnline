//! The link's tests: messages round trip, and sessions on loopback talk.

use super::*;
use super::codec::{get_progress, put_progress, Reader};

fn state(x: f32) -> PlayerState {
    PlayerState::at(Place::Exterior(0xDA726), [x, 2.0, 3.0], 0.5)
}

#[test]
fn messages_round_trip() {
    for msg in super::fuzz::samples() {
        assert_eq!(decode(&encode(&msg)), Some(msg));
    }
}

/// The same counts give the same sum, in any order and split in any groups; another
/// count, another sum; nothing held is the empty sum.
#[test]
fn an_inventory_sum_is_its_counts() {
    let a = inventory_sum([(0xF, 250), (0x15169, 3), (0xE3D, 1)]);
    assert_eq!(a, inventory_sum([(0xE3D, 1), (0x15169, 2), (0xF, 250), (0x15169, 1), (0x4241, 0)]));
    assert_ne!(a, inventory_sum([(0xF, 249), (0x15169, 3), (0xE3D, 1)]));
    assert_eq!(inventory_sum([]), inventory_sum([(0xF, 0)]));
}

/// An intent of an unknown kind, or too many, does not read.
#[test]
fn intents_out_of_range_are_dropped() {
    let mut b = Vec::new();
    put_progress(&mut b, &Progress::Intents { serial: 1, list: vec![(intent::CARE + 1, 1, 1)] });
    assert!(get_progress(&mut Reader(&b)).is_none());
    // The last kind reads: a message is dropped whole, its uses with it.
    let mut b = Vec::new();
    let quick = Progress::Intents { serial: 1, list: vec![(intent::CARE, 1, 1), (intent::QUICK, 1, 1), (intent::USE, 1, 1)] };
    put_progress(&mut b, &quick);
    assert_eq!(get_progress(&mut Reader(&b)), Some(quick));
    let mut b = Vec::new();
    put_progress(&mut b, &Progress::Intents { serial: 1, list: vec![(intent::USE, 1, 1); INTENTS_MAX + 5] });
    assert!(matches!(get_progress(&mut Reader(&b)), Some(Progress::Intents { list, .. }) if list.len() == INTENTS_MAX));
}

#[test]
fn bad_packets_are_dropped() {
    let good = encode(&Msg::State { id: 1, seq: 1, state: state(1.0) });
    assert!(decode(&good[..good.len() - 1]).is_none(), "short");
    let mut long = good.clone();
    long.push(0);
    assert!(decode(&long).is_none(), "trailing bytes");
    let mut wrong = good.clone();
    wrong[4..6].copy_from_slice(&(VERSION + 1).to_le_bytes());
    assert!(decode(&wrong).is_none(), "other version");
    // An older game's one-byte version (158) is another protocol.
    let mut old = good.clone();
    old.remove(5);
    old[4] = 158;
    assert!(decode(&old).is_none(), "an older game's packet");
    let nan = encode(&Msg::State { id: 1, seq: 1, state: state(f32::NAN) });
    assert!(decode(&nan).is_none(), "not finite");
}

#[test]
fn sequence_wraps() {
    assert!(newer(1, 0));
    assert!(newer(0, u32::MAX));
    assert!(!newer(5, 5));
    assert!(!newer(4, 5));
}

/// Ticks every session with a shared fake clock until `done` holds (real sockets on
/// this machine, so packets take a moment to arrive).
fn run(sessions: &mut [&mut Session], clock: &mut Instant, step: Duration, mut done: impl FnMut(&[Vec<Event>]) -> bool) -> Vec<Vec<Event>> {
    let mut seen: Vec<Vec<Event>> = vec![Vec::new(); sessions.len()];
    for _ in 0..400 {
        *clock += step;
        for (s, seen) in sessions.iter_mut().zip(&mut seen) {
            s.tick(*clock);
            seen.extend(s.take_events());
        }
        if done(&seen) {
            return seen;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("never settled: {seen:?}");
}

fn host_and(n: usize) -> (Session, Vec<Session>, SocketAddr) {
    let host = Session::host(0).unwrap();
    let addr: SocketAddr = format!("127.0.0.1:{}", host.local_addr().unwrap().port()).parse().unwrap();
    let guests = (0..n).map(|i| Session::join(&[addr], &format!("G{i}"), new_token()).unwrap()).collect();
    (host, guests, addr)
}

/// Replication's streams (docs/design/online-replication.md): the host's reliable items
/// reach a guest once and in order, the guest's reach the host, the compact actor
/// stream goes to the guest it is meant for, and the traffic is counted.
#[test]
fn the_reliable_stream_and_the_actor_stream_reach_their_guest() {
    let (mut host, mut guests, _) = host_and(2);
    let (a, b) = guests.split_at_mut(1);
    let (a, b) = (&mut a[0], &mut b[0]);
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    let seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_))));
    assert!(seen[0].iter().filter(|e| matches!(e, Event::RelReset { .. })).count() >= 2);
    let ida = a.id().unwrap();
    for i in 0..50u8 {
        host.send_reliable(Some(ida), vec![7, i]);
    }
    // One lane keeps its order (`crate::repl::lane_of`: kind 7 rides the state lane).
    host.send_reliable(None, vec![7, 200]);
    let pose = ActorPose { reference: 0x1234, feet: [10.0, 20.0, 30.0], heading: 1.0, pitch: 0.0, flags: 1, attacks: 0, health: 100 };
    host.send_actors(ida, &[pose]);
    a.send_reliable(None, vec![9, 9]);
    let seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| {
        seen[1].iter().filter(|e| matches!(e, Event::Reliable { .. })).count() == 51 && seen[0].iter().any(|e| matches!(e, Event::Reliable { .. })) && seen[2].iter().any(|e| matches!(e, Event::Reliable { .. }))
    });
    let at_a: Vec<Vec<u8>> = seen[1].iter().filter_map(|e| if let Event::Reliable { id: 0, item } = e { Some(item.clone()) } else { None }).collect();
    let mut want: Vec<Vec<u8>> = (0..50u8).map(|i| vec![7, i]).collect();
    want.push(vec![7, 200]);
    assert_eq!(at_a, want);
    assert!(seen[0].iter().any(|e| *e == Event::Reliable { id: ida, item: vec![9, 9] }));
    assert!(seen[1].iter().any(|e| matches!(e, Event::Actors { poses, .. } if poses[0].reference == 0x1234)));
    assert!(!seen[2].iter().any(|e| matches!(e, Event::Actors { .. })));
    assert!(seen[2].iter().any(|e| *e == Event::Reliable { id: 0, item: vec![7, 200] }));
    let t = host.traffic();
    assert!(t.iter().any(|t| t.id == ida && t.sent > 0 && t.heard > 0));
    // Everything is acknowledged in the end.
    for _ in 0..40 {
        clock += step;
        for s in [&mut host, &mut *a, &mut *b] {
            s.tick(clock);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(host.traffic().iter().all(|t| t.pending == 0), "{:?}", host.traffic());
}

/// A guest's save reaches the host and the other guest once; the host's reward and
/// reload reach every guest; a guest's reward is not sent.
#[test]
fn progress_reaches_everyone_once() {
    let (mut host, mut guests, _) = host_and(2);
    let (a, b) = guests.split_at_mut(1);
    let (a, b) = (&mut a[0], &mut b[0]);
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    run(&mut [&mut host, a, b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let ida = a.id().unwrap();
    let progress = |v: &[Event]| v.iter().filter(|e| matches!(e, Event::Progress { .. })).cloned().collect::<Vec<_>>();
    // A guest may not credit the others (host only); its talk is the host's alone.
    a.send_progress(Progress::HitCredit { to: 2, target: 1, weapon: 0, part: u32::MAX, dealt: 5, critical: false, crippled: false, player: 0 });
    a.send_progress(Progress::TalkStart { npc: 0x0010_4C1D });
    let mut seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| !progress(&seen[0]).is_empty());
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(3));
        clock += step;
        for (i, s) in [&mut host, &mut *a, &mut *b].into_iter().enumerate() {
            s.tick(clock);
            seen[i].extend(s.take_events());
        }
    }
    assert_eq!(progress(&seen[0]), [Event::Progress { id: PlayerId::from(ida), what: Progress::TalkStart { npc: 0x0010_4C1D } }]);
    assert!(progress(&seen[1]).is_empty(), "not back to its sender");
    assert!(progress(&seen[2]).is_empty(), "a guest's credit is dropped and its talk not passed on");
    let credit = Progress::KillCredit { to: ida, target: 0x0010_4C1D, target_base: 0x0010_4C1E, npc: true, xp: 25, karma: -5, killer: true, infamy: Vec::new() };
    let hit = Progress::HitCredit { to: ida, target: 0x0010_4C1D, weapon: 0, part: u32::MAX, dealt: 9, critical: true, crippled: false, player: 0x0A0B_0C0D };
    host.send_progress(credit.clone());
    host.send_progress(hit.clone());
    let seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| progress(&seen[1]).len() == 2);
    assert_eq!(progress(&seen[1]), [Event::Progress { id: 0, what: credit }, Event::Progress { id: 0, what: hit }]);
    // A credit goes to its player only (protocol 183, §26.57): a slot's next player
    // never gets the last one's.
    assert!(progress(&seen[2]).is_empty(), "{:?}", progress(&seen[2]));
}

/// A player's message of a kind only the server sends (`crate::rules`, §26.164) is
/// dropped and counted for the guard's log, with its kind.
#[test]
fn a_players_server_only_messages_are_dropped_and_counted() {
    let (mut host, mut guests, addr) = host_and(1);
    let a = &mut guests[0];
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    run(&mut [&mut host, a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let ida = a.id().unwrap();
    // A forged client: past its own send_progress, which refuses these.
    a.sock_send(&Msg::Progress { id: 0, seq: 9, what: Progress::KillCredit { to: ida, target: 1, target_base: 1, npc: true, xp: 900, karma: 0, killer: true, infamy: Vec::new() } }, addr);
    a.sock_send(&Msg::Clock(ClockView::default()), addr);
    let mut heard = Vec::new();
    for _ in 0..200 {
        clock += step;
        host.tick(clock);
        a.tick(clock);
        heard.extend(host.take_events());
        if host.guard_counts().wrong_way >= 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!heard.iter().any(|e| matches!(e, Event::Progress { .. } | Event::Clock(_))), "{heard:?}");
    let g = host.guard_counts();
    assert_eq!((g.wrong_way, g.last_wrong_way), (2, Some("clock")));
}

/// A host takes as many guests as its cap says; one more is told the game is full.
#[test]
fn a_host_takes_guests_up_to_its_cap() {
    let (mut host, mut guests, _) = host_and(2);
    host.set_max_guests(1);
    let (a, b) = guests.split_at_mut(1);
    let (a, b) = (&mut a[0], &mut b[0]);
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    let seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| seen[1..].iter().any(|s| s.iter().any(|e| matches!(e, Event::Welcomed(_)))) && seen[1..].iter().any(|s| s.contains(&Event::Refused)));
    assert_eq!(seen[1..].iter().filter(|s| s.contains(&Event::Refused)).count(), 1);
    assert_eq!(host.peers.len(), 1);
}

/// A guest that does not hear another (interest, P4) gets none of its states, and still
/// keeps it present by the host's roster of names: never lost.
#[test]
fn a_guest_not_hearing_another_keeps_it_present_by_the_roster() {
    let (mut host, mut guests, _) = host_and(2);
    let (a, b) = guests.split_at_mut(1);
    let (a, b) = (&mut a[0], &mut b[0]);
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    run(&mut [&mut host, a, b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let (ida, idb) = (a.id().unwrap(), b.id().unwrap());
    host.set_interest(HashMap::from([(ida, vec![]), (idb, vec![ida])]));
    let state = PlayerState::at(Place::Exterior(0x3C), [1.0, 2.0, 3.0], 0.0);
    a.set_state(state);
    b.set_state(state);
    let mut heard = [false; 2];
    let mut lost = [false; 2];
    for _ in 0..400 {
        clock += step;
        for (i, s) in [&mut host, &mut *a, &mut *b].into_iter().enumerate() {
            s.tick(clock);
            for e in s.take_events() {
                match e {
                    Event::State { id, .. } if i == 1 && id == PlayerId::from(idb) => heard[0] = true,
                    Event::State { id, .. } if i == 2 && id == PlayerId::from(ida) => heard[1] = true,
                    Event::Lost(id) if i > 0 && id != 0 => lost[i - 1] = true,
                    _ => {}
                }
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!heard[0], "the first guest hears nobody but the host");
    assert!(heard[1], "the second hears the first");
    assert!(!lost[0] && !lost[1], "the roster keeps both present: {lost:?}");
}

/// A page of names round-trips; a packet with more is refused.
#[test]
fn the_names_go_in_pages() {
    let names: Vec<(PlayerId, String)> = (0..NAMES_PAGE as u32).map(|i| (i * 70_001, "N".repeat(NAME_MAX))).collect();
    let bytes = encode(&Msg::Names { you: 70_001, names: names.clone() });
    assert!(bytes.len() < 1200, "{} bytes", bytes.len());
    assert_eq!(decode(&bytes), Some(Msg::Names { you: 70_001, names }));
}

/// Each guest learns the host's name and the other guest's, never its own.
#[test]
fn guests_learn_every_players_name() {
    let (mut host, mut guests, _) = host_and(2);
    host.set_name("Alpha");
    let (a, b) = guests.split_at_mut(1);
    let (a, b) = (&mut a[0], &mut b[0]);
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    let named = |v: &[Event]| v.iter().filter_map(|e| if let Event::Named { id, name } = e { Some((*id, name.clone())) } else { None }).collect::<Vec<_>>();
    let seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| named(&seen[1]).len() >= 2 && named(&seen[2]).len() >= 2);
    let (ida, idb) = (a.id().unwrap(), b.id().unwrap());
    let sorted = |mut v: Vec<(PlayerId, String)>| {
        v.sort();
        v
    };
    assert_eq!(sorted(named(&seen[1])), sorted(vec![(0, "Alpha".into()), (PlayerId::from(idb), "G1".into())]));
    assert_eq!(sorted(named(&seen[2])), sorted(vec![(0, "Alpha".into()), (PlayerId::from(ida), "G0".into())]));
    assert!(named(&seen[0]).is_empty(), "the host has the names from the guests' Hello");
}

/// The host's NPCs' lines reach every guest, again while they last and at once when
/// they change; an empty list goes once, so the lines end on the guests too.
#[test]
fn the_hosts_lines_reach_the_guests() {
    let (mut host, mut guests, _) = host_and(2);
    let (a, b) = guests.split_at_mut(1);
    let (a, b) = (&mut a[0], &mut b[0]);
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    run(&mut [&mut host, a, b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let line = LineView { speaker: 0x0010_4C3A, target: 0x0010_4C1D, topic: 1, info: 2, remaining: 4.0, flags: 0, conversation: 1 };
    host.set_lines(vec![line]);
    let heard = |seen: &[Event], want: &[LineView]| seen.iter().any(|e| *e == Event::Lines(want.to_vec()));
    let seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| heard(&seen[1], &[line]) && heard(&seen[2], &[line]));
    assert!(!seen[0].iter().any(|e| matches!(e, Event::Lines(_))), "the host does not hear its own");
    // Sent again while it lasts.
    run(&mut [&mut host, a, b], &mut clock, step, |seen| seen[1].iter().filter(|e| matches!(e, Event::Lines(_))).count() >= 2);
    host.set_lines(Vec::new());
    run(&mut [&mut host, a, b], &mut clock, step, |seen| heard(&seen[1], &[]) && heard(&seen[2], &[]));
    // Once only: nothing is said now.
    let mut ticks = 0;
    let quiet = run(&mut [&mut host, a, b], &mut clock, step, |_| {
        ticks += 1;
        ticks > 40
    });
    assert!(!quiet[1].iter().any(|e| matches!(e, Event::Lines(_))), "{:?}", quiet[1]);
}

/// The host's world's presence reaches the guests page by page, round and round, a
/// new serial when it changes; an empty one goes too (a guest then knows the host
/// changed nothing).
#[test]
fn the_hosts_presence_reaches_the_guests_page_by_page() {
    type Page = (u16, u16, Vec<(u32, bool)>);
    let (mut host, mut guests, _) = host_and(1);
    let a = &mut guests[0];
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    run(&mut [&mut host, a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let refs: Vec<(u32, bool)> = (0..PRESENCE_PAGE as u32 + 5).map(|i| (0x0010_0000 + i, i % 2 == 0)).collect();
    host.set_presence(LIST_ENABLED, refs.clone());
    let pages = |seen: &[Event], serial: u32| -> Vec<Page> {
        seen.iter()
            .filter_map(|e| match e {
                Event::Presence { list: LIST_ENABLED, serial: s, page, pages, refs } if *s == serial => Some((*page, *pages, refs.clone())),
                _ => None,
            })
            .collect()
    };
    let seen = run(&mut [&mut host, a], &mut clock, step, |seen| pages(&seen[1], 1).len() >= 3);
    let got = pages(&seen[1], 1);
    assert_eq!((got[0].0, got[0].1, got[1].0, got[2].0), (0, 2, 1, 0), "round and round");
    assert_eq!([got[0].2.clone(), got[1].2.clone()].concat(), refs);
    assert!(!seen[0].iter().any(|e| matches!(e, Event::Presence { .. })), "not to the host");
    host.set_presence(LIST_ENABLED, Vec::new());
    let seen = run(&mut [&mut host, a], &mut clock, step, |seen| !pages(&seen[1], 2).is_empty());
    assert_eq!(pages(&seen[1], 2)[0], (0, 1, Vec::new()));
    // The doors' list goes beside it, with its own serial.
    host.set_presence(LIST_OPEN, vec![(0x0010_C0DE, true)]);
    let seen = run(&mut [&mut host, a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Presence { list: LIST_OPEN, serial: 1, .. })));
    assert!(seen[1].contains(&Event::Presence { list: LIST_OPEN, serial: 1, page: 0, pages: 1, refs: vec![(0x0010_C0DE, true)] }));
}

/// What the host's NPCs wear reaches the guests page by page, round and round, each
/// NPC's whole set in one entry (item 71: the same NPC dressed alike in both games).
#[test]
fn what_the_hosts_npcs_wear_reaches_the_guests() {
    let (mut host, mut guests, _) = host_and(1);
    let a = &mut guests[0];
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    run(&mut [&mut host, a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let npcs: Vec<(u32, Vec<u32>)> = (0..WEAR_PAGE as u32 + 3).map(|i| (0x0010_0000 + i, vec![0x0001_0000 + i, 0x0002_0000])).collect();
    host.set_wear(npcs.clone());
    let pages = |seen: &[Event]| -> Vec<Vec<(u32, Vec<u32>)>> {
        seen.iter()
            .filter_map(|e| match e {
                Event::Wear(n) => Some(n.clone()),
                _ => None,
            })
            .collect()
    };
    let seen = run(&mut [&mut host, a], &mut clock, step, |seen| pages(&seen[1]).len() >= 3);
    let got = pages(&seen[1]);
    assert_eq!((got[0].len(), got[1].len()), (WEAR_PAGE, 3));
    assert_eq!([got[0].clone(), got[1].clone()].concat(), npcs);
    assert_eq!(got[2], got[0], "round and round");
    assert!(!seen[0].iter().any(|e| matches!(e, Event::Wear(_))), "not to the host");
    // An entry carries at most WEAR_ITEMS items.
    host.set_wear(vec![(0x0010_C0DE, (0..40).collect())]);
    let seen = run(&mut [&mut host, a], &mut clock, step, |seen| pages(&seen[1]).iter().any(|p| p[0].0 == 0x0010_C0DE));
    assert!(pages(&seen[1]).iter().any(|p| p[0] == (0x0010_C0DE, (0..WEAR_ITEMS as u32).collect())));
}

/// A guest's animation reaches the host and the other guest once each (it goes three
/// times), naming the guest, and not back to it; the host's reaches the guests.
#[test]
fn animations_reach_everyone_once() {
    let (mut host, mut guests, _) = host_and(2);
    let (a, b) = guests.split_at_mut(1);
    let (a, b) = (&mut a[0], &mut b[0]);
    let mut clock = Instant::now();
    let step = Duration::from_millis(20);
    run(&mut [&mut host, a, b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let ida = a.id().unwrap();
    let cue = AnimCue { kind: AnimCue::CONSUME, style: 0, power_armor: false, item: 0x0002_2D1C, edid: "BrahminSteak".into(), clip: "x.kf".into() };
    let anims = |v: &[Event]| v.iter().filter(|e| matches!(e, Event::Anim { .. })).cloned().collect::<Vec<_>>();
    a.send_anim(cue.clone());
    let mut seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| !anims(&seen[0]).is_empty() && !anims(&seen[2]).is_empty());
    // The copies still on their way.
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(3));
        clock += step;
        for (i, s) in [&mut host, &mut *a, &mut *b].into_iter().enumerate() {
            s.tick(clock);
            seen[i].extend(s.take_events());
        }
    }
    assert_eq!(anims(&seen[0]), [Event::Anim { id: PlayerId::from(ida), cue: cue.clone() }]);
    assert_eq!(anims(&seen[2]), [Event::Anim { id: PlayerId::from(ida), cue: cue.clone() }]);
    assert!(anims(&seen[1]).is_empty(), "not back to its sender");
    host.send_anim(cue.clone());
    let seen = run(&mut [&mut host, a, b], &mut clock, step, |seen| !anims(&seen[1]).is_empty() && !anims(&seen[2]).is_empty());
    assert_eq!(anims(&seen[1])[0], Event::Anim { id: 0, cue });
}

/// Voice (online-server.md §26.145): a guest's voice reaches only the players the server
/// lists for it, naming the speaker; nothing is passed on while voice is off, and a
/// speaker past its allowance is dropped.
#[test]
fn voice_reaches_only_the_listed_players() {
    let (mut host, mut g, _) = host_and(3);
    let mut c = g.pop().unwrap();
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a, &mut b, &mut c], &mut clock, step, |seen| seen[1..].iter().all(|s| s.iter().any(|e| matches!(e, Event::Welcomed(_)))));
    let (ida, idb) = (a.id().unwrap(), b.id().unwrap());
    let settle = |host: &mut Session, a: &mut Session, b: &mut Session, c: &mut Session, clock: &mut Instant| {
        let mut heard = (Vec::new(), Vec::new());
        for _ in 0..40 {
            *clock += step;
            for s in [&mut *host, &mut *a, &mut *b, &mut *c] {
                s.tick(*clock);
                s.take_events();
            }
            heard.0.extend(b.take_voice());
            heard.1.extend(c.take_voice());
            std::thread::sleep(Duration::from_millis(2));
        }
        heard
    };
    // Off (no word from the game yet): dropped.
    a.send_voice(120, &[1, 2, 3]);
    let (at_b, at_c) = settle(&mut host, &mut a, &mut b, &mut c, &mut clock);
    assert!(at_b.is_empty() && at_c.is_empty());
    assert_eq!(host.voice_counts(), (0, 1));
    // On, `a` heard by `b` only.
    host.set_voice(Some(HashMap::from([(ida, vec![idb])])));
    a.send_voice(120, &[1, 2, 3]);
    let (at_b, at_c) = settle(&mut host, &mut a, &mut b, &mut c, &mut clock);
    assert_eq!(at_b, vec![VoiceFrame { id: PlayerId::from(ida), seq: 2, level: 120, frame: vec![1, 2, 3] }]);
    assert!(at_c.is_empty(), "not listed: hears nothing");
    // Too many at once: past the burst, dropped.
    for _ in 0..(VOICE_BURST as usize + 10) {
        a.send_voice(1, &[9]);
    }
    let (at_b, _) = settle(&mut host, &mut a, &mut b, &mut c, &mut clock);
    assert!(at_b.len() < VOICE_BURST as usize + 10 && at_b.len() >= VOICE_BURST as usize - 1, "{}", at_b.len());
}

/// Falling bodies (online-server.md §26.305): the server's reach the player they are for; a
/// player's own body goes to the others by its public id, only while it is dead or knocked
/// down, near where it is, and within its allowance.
#[test]
fn falling_bodies_reach_the_others() {
    use crate::repl::{Fall, PoseBone};
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[1..].iter().all(|s| s.iter().any(|e| matches!(e, Event::Welcomed(_)))));
    let (ida, idb) = (a.id().unwrap(), b.id().unwrap());
    let settle = |host: &mut Session, a: &mut Session, b: &mut Session, clock: &mut Instant| {
        let mut heard = (Vec::new(), Vec::new());
        for _ in 0..40 {
            *clock += step;
            for s in [&mut *host, &mut *a, &mut *b] {
                s.tick(*clock);
                s.take_events();
            }
            heard.0.extend(a.take_falls());
            heard.1.extend(b.take_falls());
            std::thread::sleep(Duration::from_millis(2));
        }
        heard
    };
    let at = |x: f32| Some(PoseBone::new([x, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]));
    // More than one packet holds: all of them come.
    let many: Vec<Fall> = (1..=12).map(|i| Fall { reference: i, rest: false, bones: vec![at(0.0); 18] }).collect();
    host.send_falls(idb, &many);
    let (at_a, at_b) = settle(&mut host, &mut a, &mut b, &mut clock);
    assert!(at_a.is_empty());
    assert!(at_b.len() > 1 && at_b.iter().all(|f| f.id == NOBODY));
    assert_eq!(at_b.into_iter().flat_map(|f| f.falls).collect::<Vec<_>>(), many);
    // Standing: nothing of its own body is passed on.
    let own = |x: f32| Fall { reference: 0, rest: false, bones: vec![at(x), None] };
    a.set_state(PlayerState { flags: 0, ..state(10.0) });
    settle(&mut host, &mut a, &mut b, &mut clock);
    a.send_own_fall(own(20.0));
    assert!(settle(&mut host, &mut a, &mut b, &mut clock).1.is_empty());
    // Dead: near its place yes, across the map no.
    a.set_state(PlayerState { flags: flag::DOWN, ..state(10.0) });
    settle(&mut host, &mut a, &mut b, &mut clock);
    a.send_own_fall(own(20.0));
    a.send_own_fall(own(10.0 + FALL_REACH * 2.0));
    let (back, at_b) = settle(&mut host, &mut a, &mut b, &mut clock);
    assert!(back.is_empty(), "not back to its sender");
    assert_eq!(at_b.iter().map(|f| (f.id, f.falls.clone())).collect::<Vec<_>>(), vec![(PlayerId::from(ida), vec![own(20.0)])]);
    for _ in 0..(FALLS_BURST as usize * 3) {
        a.send_own_fall(own(20.0));
    }
    let n = settle(&mut host, &mut a, &mut b, &mut clock).1.len();
    assert!(n >= FALLS_BURST as usize - 1 && n < FALLS_BURST as usize * 3, "{n}");
}

/// Each guest is welcomed, the host relays one guest's state to the other, and a guest
/// that leaves is dropped at once.
#[test]
fn host_relays_between_guests() {
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    let welcomed = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| {
        seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_)))
    });
    let (ida, idb) = (a.id().unwrap(), b.id().unwrap());
    assert_ne!(ida, idb);

    a.set_state(state(10.0));
    host.set_state(state(99.0));
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| {
        seen[0].contains(&Event::State { id: PlayerId::from(ida), state: state(10.0) })
            && seen[2].contains(&Event::State { id: PlayerId::from(ida), state: state(10.0) })
            && seen[1].contains(&Event::State { id: 0, state: state(99.0) })
    });
    // From its state, or earlier from the host's names (`Msg::Names`).
    let joined = Event::Joined { id: PlayerId::from(ida), name: String::new(), generation: 0 };
    assert!(seen[2].contains(&joined) || welcomed[2].contains(&joined));

    a.bye();
    drop(a);
    run(&mut [&mut host, &mut b], &mut clock, step, |seen| seen[0].contains(&Event::Left(PlayerId::from(ida))) && seen[1].contains(&Event::Left(PlayerId::from(ida))));
}

/// An online server's word on a player's state (§26.165): the other player hears the
/// server's health and nothing the stand-in does not hold; the host's game hears the state
/// as it was sent.
#[test]
fn the_others_hear_a_state_with_the_servers_word() {
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let ida = a.id().unwrap();
    let mut sent = state(10.0);
    (sent.health, sent.weapon, sent.ammo) = (100, 0x0BAD, 0x0A30);
    sent.worn[..2].copy_from_slice(&[0x0A01, 0x0BAD]);
    sent.worn_len = 2;
    host.set_server_word(HashMap::from([(ida, crate::rules::ServerWord { health: Some(35), denied: vec![0x0BAD] })]));
    a.set_state(sent);
    let mut heard = sent;
    (heard.health, heard.weapon, heard.ammo) = (35, 0, 0);
    heard.worn = [0; MAX_WORN];
    heard.worn[0] = 0x0A01;
    heard.worn_len = 1;
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| {
        seen[0].contains(&Event::State { id: PlayerId::from(ida), state: sent }) && seen[2].contains(&Event::State { id: PlayerId::from(ida), state: heard })
    });
}

/// A guest's table view reaches the host and the other guest, again while it stays;
/// leaving says so; an action sent three times is taken once everywhere.
#[test]
fn tables_are_relayed_and_actions_taken_once() {
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| {
        seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_)))
    });
    let ida = a.id().unwrap();
    let view = TableView { table: 0x0010_C1DB, game: 1, blob: vec![4, 5, 6] };
    a.set_table(Some(view.clone()));
    let shown = Event::Table { id: PlayerId::from(ida), table: view.table, game: 1, blob: vec![4, 5, 6] };
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[0].contains(&shown) && seen[2].contains(&shown));
    assert!(!seen[1].iter().any(|e| matches!(e, Event::Table { .. })), "not back to its sender");
    // Sent again while it stays: a guest that joins later sees it.
    let again = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[2].contains(&shown));
    assert!(again[2].contains(&shown));

    // The host's action, to every guest, once each.
    host.send_table_action(view.table, 1, vec![9]);
    let act = Event::Table { id: 0, table: view.table, game: 1 | TABLE_ACTION, blob: vec![9] };
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, Duration::from_millis(20), |seen| seen[1].contains(&act) && seen[2].contains(&act));
    // A few more ticks for the copies to come in.
    let more = run(&mut [&mut host, &mut a, &mut b], &mut clock, Duration::from_millis(20), |seen| seen[2].iter().filter(|e| **e == shown).count() >= 2);
    for side in [1, 2] {
        let n = seen[side].iter().chain(&more[side]).filter(|e| **e == act).count();
        assert_eq!(n, 1, "taken once by {side}");
    }

    a.set_table(None);
    let left = Event::Table { id: PlayerId::from(ida), table: view.table, game: TABLE_LEFT, blob: Vec::new() };
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[0].contains(&left) && seen[2].contains(&left));
}

#[test]
fn a_table_view_too_long_is_not_sent() {
    let mut host = Session::host(0).unwrap();
    host.set_table(Some(TableView { table: 1, game: 1, blob: vec![0; TABLE_MAX + 1] }));
    assert!(host.table.is_none());
    host.set_table(Some(TableView { table: 1, game: TABLE_LEFT, blob: Vec::new() }));
    assert!(host.table.is_none(), "left is not a game");
}


/// A game of a build before online stage 9 (magic `NVCO`) or of another protocol is
/// dropped unanswered and counted for the server's log (§26.58).
#[test]
fn another_builds_packets_are_counted_and_unanswered() {
    let mut host = Session::host(0).unwrap();
    let port = host.local_addr().unwrap().port();
    let old = UdpSocket::bind("127.0.0.1:0").unwrap();
    old.set_read_timeout(Some(Duration::from_millis(200))).unwrap();
    let mut packet = OLD_MAGIC.to_vec();
    packet.extend_from_slice(&183u16.to_le_bytes());
    packet.extend_from_slice(&[1; 40]);
    old.send_to(&packet, ("127.0.0.1", port)).unwrap();
    let mut other = MAGIC.to_vec();
    other.extend_from_slice(&(VERSION + 1).to_le_bytes());
    other.extend_from_slice(&[1; 40]);
    old.send_to(&other, ("127.0.0.1", port)).unwrap();
    let mut clock = Instant::now();
    for _ in 0..50 {
        clock += Duration::from_millis(10);
        host.tick(clock);
        if host.guard_counts().other_builds == 2 {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let g = host.guard_counts();
    assert_eq!(g.other_builds, 2);
    assert_eq!(g.last_other_build, Some((old.local_addr().unwrap(), VERSION + 1)));
    let mut buf = [0u8; 64];
    assert!(old.recv_from(&mut buf).is_err(), "no answer");
}

/// A code's first address may lead nowhere (the host's local address, seen from
/// outside its network): the guest joins through the one that answers.
#[test]
fn a_guest_joins_through_the_address_that_answers() {
    let mut host = Session::host(0).unwrap();
    let port = host.local_addr().unwrap().port();
    let dead: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let live: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let mut a = Session::join(&[dead, live], "A", new_token()).unwrap();
    let mut clock = Instant::now();
    run(&mut [&mut host, &mut a], &mut clock, Duration::from_millis(10), |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let Role::Guest { host: chosen, .. } = &a.role else { unreachable!() };
    assert_eq!(*chosen, Some(live));
}

/// A guest with no state yet (at the main menu, loading) whose Hello reached the host
/// by both of the code's addresses, the host keeping one and the guest the other, is
/// set right by the host asking who its Pings are from: it is never lost.
#[test]
fn a_waiting_guest_on_two_addresses_is_not_lost() {
    // This PC's own network address (a UDP "connect" sends nothing).
    let lan = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and(s.local_addr()));
    let Some(lan) = lan.ok().map(|a| a.ip()).filter(|ip| !ip.is_unspecified() && !ip.is_loopback()) else { return };
    let mut host = Session::host(0).unwrap();
    let port = host.local_addr().unwrap().port();
    let both: [SocketAddr; 2] = [format!("{lan}:{port}").parse().unwrap(), format!("127.0.0.1:{port}").parse().unwrap()];
    let mut a = Session::join(&both, "A", new_token()).unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(50);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    // Past LOST_AFTER twice over, Pings only.
    let mut seen = Vec::new();
    for _ in 0..((LOST_AFTER * 2).as_millis() / step.as_millis()) {
        clock += step;
        host.tick(clock);
        a.tick(clock);
        seen.extend(host.take_events());
        seen.extend(a.take_events());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!seen.iter().any(|e| matches!(e, Event::Lost(_) | Event::HostLost)), "{seen:?}");
}

/// Each player's look reaches the others, the host's too, once each until it changes.
#[test]
fn npcs_reach_guests_and_hits_reach_the_host_once() {
    let (mut host, mut g, _) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    // More than one packet's worth.
    let npcs: Vec<NpcState> = (0..NPCS_PER_PACKET as u32 + 5).map(|i| NpcState { reference: 0x100 + i, feet: [i as f32, 0.0, 0.0], heading: 0.0, pitch: 0.0, flags: 0, weapon: 0, attacks: 0, furniture: 0, base: 0, level: 0, all_levels: false, rolls: 0, hostile: false, space: 0, health: HEALTH_UNKNOWN }).collect();
    host.set_npcs(npcs.clone());
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().filter(|e| matches!(e, Event::Npcs(_))).count() >= 2);
    let mut heard: Vec<NpcState> = Vec::new();
    for e in &seen[1] {
        if let Event::Npcs(n) = e {
            heard.extend(n);
        }
    }
    for n in &npcs {
        assert!(heard.contains(n), "{n:?} not heard");
    }
    a.send_hit(vec![1, 2, 3]);
    a.send_hit(vec![4]);
    let id = a.id().unwrap();
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].iter().filter(|e| matches!(e, Event::Hit { .. })).count() >= 2);
    let hits: Vec<&Event> = seen[0].iter().filter(|e| matches!(e, Event::Hit { .. })).collect();
    assert_eq!(hits, [&Event::Hit { id, hit: vec![1, 2, 3] }, &Event::Hit { id, hit: vec![4] }]);
    // And the NPCs' hits on the guest, the other way.
    host.send_hit_to(id, vec![5, 6]);
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Hit { .. })));
    let hits: Vec<&Event> = seen[1].iter().filter(|e| matches!(e, Event::Hit { .. })).collect();
    assert_eq!(hits, [&Event::Hit { id: 0, hit: vec![5, 6] }]);
    // An unlock, to the host.
    a.send_unlock(0x0001_2345, false);
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].iter().any(|e| matches!(e, Event::Unlocked { .. })));
    assert!(seen[0].contains(&Event::Unlocked { id, reference: 0x0001_2345, terminal: false }));
}

/// A door a guest opens reaches the host alone, naming the guest (the host checks it and
/// sends on what it takes, online-server.md §26.20); one the host sends reaches the guests.
#[test]
fn doors_reach_everyone() {
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[1..].iter().all(|s| s.iter().any(|e| matches!(e, Event::Welcomed(_)))));
    let ida = a.id().unwrap();
    a.send_door(0x0001_D002, true);
    let door = |seen: &[Event]| seen.iter().any(|e| matches!(e, Event::Door { .. }));
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| door(&seen[0]));
    assert!(seen[0].contains(&Event::Door { id: ida, reference: 0x0001_D002, open: true }));
    // A few rounds more: nothing reaches the guests from the link itself.
    let mut rounds = 0;
    let later = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |_| {
        rounds += 1;
        rounds >= 30
    });
    assert!(!seen[1..].iter().chain(later[1..].iter()).any(|s| door(s)), "not passed on by the link");
    host.send_door(0x0001_D002, false);
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| door(&seen[1]) && door(&seen[2]));
    assert!(seen[1..].iter().all(|s| s.contains(&Event::Door { id: 0, reference: 0x0001_D002, open: false })));
}

#[test]
fn looks_reach_everyone_once() {
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[1..].iter().all(|s| s.iter().any(|e| matches!(e, Event::Welcomed(_)))));
    let ida = a.id().unwrap();
    host.set_look(vec![0, 7]);
    a.set_look(vec![1, 2, 3]);
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| {
        seen[0].contains(&Event::Look { id: PlayerId::from(ida), look: vec![1, 2, 3] })
            && seen[1].contains(&Event::Look { id: 0, look: vec![0, 7] })
            && seen[2].contains(&Event::Look { id: PlayerId::from(ida), look: vec![1, 2, 3] })
            && seen[2].contains(&Event::Look { id: 0, look: vec![0, 7] })
    });
    // Sent again every LOOK_EVERY, reported once.
    let mut more = seen;
    for _ in 0..3 {
        clock += LOOK_EVERY;
        for s in [&mut host, &mut a, &mut b] {
            s.tick(clock);
        }
        std::thread::sleep(Duration::from_millis(5));
        for (s, seen) in [&mut host, &mut a, &mut b].into_iter().zip(more.iter_mut()) {
            s.tick(clock);
            seen.extend(s.take_events());
        }
    }
    let looks = more[2].iter().filter(|e| matches!(e, Event::Look { .. })).count();
    assert_eq!(looks, 2, "{:?}", more[2]);
}

/// A game started again counts its states from 1: they are taken, not dropped as late.
#[test]
fn a_restarted_count_is_fresh() {
    assert!(fresh(8, 7) && !fresh(7, 8) && !fresh(7, 7));
    assert!(fresh(1, 5000));
    assert!(fresh(0, u32::MAX));
}

/// A guest whose packets stop is lost, not dropped, and gets its own id back when it
/// returns from a new address (a new socket, as after a router changed its port).
#[test]
fn a_quiet_guest_keeps_its_slot_and_comes_back() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    a.set_state(state(1.0));
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].iter().any(|e| matches!(e, Event::State { .. })));
    let id = a.id().unwrap();

    // The guest goes silent past LOST_AFTER: only the host ticks.
    clock += LOST_AFTER + Duration::from_secs(1);
    host.tick(clock);
    let events = host.take_events();
    assert!(events.contains(&Event::Lost(PlayerId::from(id))), "{events:?}");
    assert!(!events.contains(&Event::Left(PlayerId::from(id))), "dropped too soon: {events:?}");

    // It comes back on a fresh socket with the same token.
    let Role::Guest { token, .. } = a.role else { unreachable!() };
    let mut back = Session::join(&[addr], "G0", token).unwrap();
    drop(a);
    back.set_state(state(2.0));
    let seen = run(&mut [&mut host, &mut back], &mut clock, step, |seen| {
        seen[0].contains(&Event::Back(PlayerId::from(id))) && seen[0].contains(&Event::State { id: PlayerId::from(id), state: state(2.0) })
    });
    assert_eq!(back.id(), Some(id), "same slot");
    assert!(!seen[0].iter().any(|e| matches!(e, Event::Joined { .. })), "not a new guest: {:?}", seen[0]);
}

/// Queue item 201: the host's game closed and started again (a new session on the same
/// port, knowing nobody) while a guest stayed in. The guest says Hello, is welcomed as
/// the same player, and hears the new host's reliable items and actor rounds, and the
/// new host hears its own: before, the guest kept the old stream (the new one came with
/// the same number) and the old host's newest actor round, and took nothing more.
#[test]
fn a_guest_back_with_a_host_started_again_hears_its_streams() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let id = a.id().unwrap();
    // The old host's streams, well along: reliable items, and many actor rounds.
    let pose = |r: u32| ActorPose { reference: r, feet: [1.0, 2.0, 3.0], heading: 0.0, pitch: 0.0, flags: 0, attacks: 0, health: 100 };
    for i in 0..30u8 {
        host.send_reliable(Some(id), vec![1, i]);
    }
    for _ in 0..500 {
        host.send_actors(id, &[pose(0x10)]);
    }
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().filter(|e| matches!(e, Event::Reliable { .. })).count() == 30);

    // The host's game closes; another starts on the same port.
    drop(host);
    let mut host = Session::host(addr.port()).unwrap();
    clock += LOST_AFTER + Duration::from_secs(1);
    a.tick(clock);
    assert!(a.take_events().contains(&Event::HostLost));
    let back = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].contains(&Event::HostBack) && seen[0].iter().any(|e| matches!(e, Event::Joined { .. })));
    assert_eq!(a.id(), Some(id), "the same player again");
    assert!(back[1].contains(&Event::Welcomed(id)), "welcomed again in the same slot: it logs in again");

    for i in 0..5u8 {
        host.send_reliable(Some(id), vec![2, i]);
    }
    host.send_actors(id, &[pose(0x20)]);
    a.send_reliable(None, vec![9]);
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| {
        seen[1].iter().filter(|e| matches!(e, Event::Reliable { item, .. } if item[0] == 2)).count() == 5
            && seen[1].iter().any(|e| matches!(e, Event::Actors { poses, .. } if poses[0].reference == 0x20))
            && seen[0].iter().any(|e| *e == Event::Reliable { id, item: vec![9] })
    });
    let items: Vec<Vec<u8>> = seen[1].iter().filter_map(|e| if let Event::Reliable { item, .. } = e { Some(item.clone()) } else { None }).collect();
    assert_eq!(items, (0..5u8).map(|i| vec![2, i]).collect::<Vec<_>>(), "the new host's items, once and in order");
    // At the new host's Welcome, which names its stream (§26.50), or its first frame.
    assert!(back[1].iter().chain(&seen[1]).any(|e| matches!(e, Event::RelReset { id: 0 })), "the guest starts the host's stream again");
}

/// A guest that stops hearing the host reports it lost, keeps saying Hello, and
/// reports it back when the host answers; past GRACE it gives up.
#[test]
fn a_guest_rides_out_a_quiet_host() {
    let (mut host, mut g, _) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    host.set_state(state(5.0));
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::State { .. })));

    clock += LOST_AFTER + Duration::from_secs(1);
    a.tick(clock);
    let events = a.take_events();
    assert!(events.contains(&Event::HostLost) && events.contains(&Event::Lost(0)), "{events:?}");
    assert!(!events.contains(&Event::HostGone), "{events:?}");

    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].contains(&Event::HostBack) && seen[1].contains(&Event::Back(0)));

    clock += GRACE + Duration::from_secs(1);
    a.tick(clock);
    assert!(a.take_events().contains(&Event::HostGone));
}

/// A host's name for a guest (its account's) is the one the others hear, and a Hello sent
/// again (the guest came back) does not change it.
#[test]
fn the_hosts_name_for_a_guest_stands() {
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| {
        seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_)))
    });
    let ida = a.id().unwrap();
    host.name_guest(ida, "Cass");
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[2].contains(&Event::Named { id: PlayerId::from(ida), name: "Cass".into() }));
    let p = host.peers.iter().find(|p| p.id == ida).unwrap();
    let (token, addr) = (p.token, p.addr.unwrap());
    host.host_handle(Msg::Hello { token, epoch: 0, name: "Other".into() }, addr, clock);
    assert_eq!(host.peers.iter().find(|p| p.id == ida).unwrap().name, "Cass");
}

// The replication contract (online-server.md §26.50): the stream a Welcome names is the
// one followed; a Welcome or Hello again keeps it; a stream heard but stopped starts again.

/// A frame of the host's stream carrying `items`, as its first run (sequence 0 on).
fn frames_of(items: &[&[u8]], now: Instant) -> Vec<crate::rel::Frame> {
    let mut r = crate::rel::Reliable::new();
    for i in items {
        r.push(i.to_vec());
    }
    r.frames(now, 8)
}

fn reliable_items(events: &[Event]) -> Vec<Vec<u8>> {
    events.iter().filter_map(|e| if let Event::Reliable { item, .. } = e { Some(item.clone()) } else { None }).collect()
}

fn resets(events: &[Event]) -> usize {
    events.iter().filter(|e| matches!(e, Event::RelReset { id: 0 })).count()
}

/// Data before the Welcome: the host's stream heard first (its Welcome late or lost) is
/// followed, and the Welcome naming it after does not start it again: every item once, in
/// order, one reset (before, the Welcome threw away what the frames had brought).
#[test]
fn data_before_the_welcome_is_kept() {
    let host: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let mut g = Session::join(&[host], "G", new_token()).unwrap();
    let now = Instant::now();
    let frames = frames_of(&[&[1], &[2]], now);
    for f in frames.clone() {
        g.guest_handle(Msg::Rel { epoch: 7, lane: 0, frame: f }, host, now);
    }
    g.guest_handle(Msg::Welcome { id: 1, epoch: 7 }, host, now);
    // The same frames again (sent again, doubled on the way) and the next item.
    for f in frames {
        g.guest_handle(Msg::Rel { epoch: 7, lane: 0, frame: f }, host, now);
    }
    for f in frames_of(&[&[1], &[2], &[3]], now) {
        g.guest_handle(Msg::Rel { epoch: 7, lane: 0, frame: f }, host, now);
    }
    let events = g.take_events();
    assert_eq!(reliable_items(&events), vec![vec![1], vec![2], vec![3]]);
    assert_eq!(resets(&events), 1, "{events:?}");
    assert!(events.contains(&Event::Welcomed(1)));
}

/// A repeated handshake answer: a Welcome doubled, or one of an older stream late on the
/// way, changes nothing; frames of an older stream are dropped; a Welcome of a new stream
/// is followed at once.
#[test]
fn a_welcome_again_keeps_the_stream() {
    let host: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let mut g = Session::join(&[host], "G", new_token()).unwrap();
    let now = Instant::now();
    g.guest_handle(Msg::Welcome { id: 1, epoch: 7 }, host, now);
    for f in frames_of(&[&[1]], now) {
        g.guest_handle(Msg::Rel { epoch: 7, lane: 0, frame: f }, host, now);
    }
    g.guest_handle(Msg::Welcome { id: 1, epoch: 7 }, host, now);
    g.guest_handle(Msg::Welcome { id: 1, epoch: 6 }, host, now);
    for f in frames_of(&[&[9]], now) {
        g.guest_handle(Msg::Rel { epoch: 6, lane: 0, frame: f }, host, now);
    }
    for f in frames_of(&[&[1], &[2]], now) {
        g.guest_handle(Msg::Rel { epoch: 7, lane: 0, frame: f }, host, now);
    }
    let events = g.take_events();
    assert_eq!(reliable_items(&events), vec![vec![1], vec![2]], "the stream went on: {events:?}");
    assert_eq!(resets(&events), 1);
    assert_eq!(events.iter().filter(|e| matches!(e, Event::Welcomed(_))).count(), 1);
    // A new stream (the host started it again): followed, from its start.
    g.guest_handle(Msg::Welcome { id: 1, epoch: 8 }, host, now);
    for f in frames_of(&[&[5]], now) {
        g.guest_handle(Msg::Rel { epoch: 8, lane: 0, frame: f }, host, now);
    }
    let events = g.take_events();
    assert_eq!(resets(&events), 1);
    assert_eq!(reliable_items(&events), vec![vec![5]]);
}

/// A guest's Hello again naming the stream the host has for it (a Hello doubled, the
/// answer lost) keeps the stream: no reset, the same Welcome; a Hello asking for a new
/// one (epoch 0) once the guest spoke on this one starts one with another number.
#[test]
fn a_hello_again_on_the_same_stream_keeps_it() {
    let (mut host, mut g, _) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let id = a.id().unwrap();
    let p = host.peers.iter().find(|p| p.id == id).unwrap();
    let (token, addr, epoch) = (p.token, p.addr.unwrap(), p.epoch);
    host.take_events();
    host.host_handle(Msg::Hello { token, epoch, name: "G0".into() }, addr, clock);
    assert!(!host.take_events().iter().any(|e| matches!(e, Event::RelReset { .. })));
    assert_eq!(host.peers.iter().find(|p| p.id == id).unwrap().epoch, epoch);
    // A new one asked once the guest has said something on this one.
    a.send_reliable(None, vec![3]);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].contains(&Event::Reliable { id, item: vec![3] }));
    host.host_handle(Msg::Hello { token, epoch: 0, name: "G0".into() }, addr, clock);
    assert!(host.take_events().contains(&Event::RelReset { id }));
    assert_ne!(host.peers.iter().find(|p| p.id == id).unwrap().epoch, epoch);
}

/// A Hello that crossed the Welcome on the way (it names the guest's stream before this
/// one, the guest has said nothing on the new one yet) keeps the new stream: what the
/// guest sends next on it arrives. Seen live: the server started again, the bots' Hellos
/// sent while it was starting each started another stream, and the log-in the bots sent
/// on the first was thrown away with it.
#[test]
fn a_hello_that_crossed_the_welcome_keeps_the_stream() {
    let (mut host, mut g, _) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let id = a.id().unwrap();
    let p = host.peers.iter().find(|p| p.id == id).unwrap();
    let (token, addr, epoch) = (p.token, p.addr.unwrap(), p.epoch);
    host.take_events();
    host.host_handle(Msg::Hello { token, epoch: epoch.wrapping_add(100), name: "G0".into() }, addr, clock);
    assert!(!host.take_events().iter().any(|e| matches!(e, Event::RelReset { .. })), "nothing said on it yet: kept");
    a.send_reliable(None, vec![4, 2]);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].contains(&Event::Reliable { id, item: vec![4, 2] }));
    // Once the guest spoke on it, a Hello naming another stream starts a new one.
    host.host_handle(Msg::Hello { token, epoch: epoch.wrapping_add(100), name: "G0".into() }, addr, clock);
    assert!(host.take_events().contains(&Event::RelReset { id }));
}

/// A guest that sends at once when the host started again names its new stream (a log-in,
/// as the netbots and a game do) is heard by the new host (online-server.md §26.50).
#[test]
fn a_guest_speaking_at_the_new_hosts_welcome_is_heard() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    a.send_reliable(None, vec![1]);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].iter().any(|e| matches!(e, Event::Reliable { .. })));
    drop(host);
    clock += LOST_AFTER + Duration::from_secs(1);
    a.tick(clock);
    a.take_events();
    // The guest says Hello a few times before the new host is there.
    for _ in 0..4 {
        clock += HELLO_EVERY;
        a.tick(clock);
    }
    std::thread::sleep(Duration::from_millis(20));
    let mut host = Session::host(addr.port()).unwrap();
    let mut heard = Vec::new();
    for _ in 0..600 {
        clock += step;
        host.tick(clock);
        heard.extend(host.take_events());
        a.tick(clock);
        for e in a.take_events() {
            if matches!(e, Event::RelReset { .. }) {
                a.send_reliable(None, vec![7, 7]);
            }
        }
        if heard.iter().any(|e| matches!(e, Event::Reliable { item, .. } if *item == vec![7, 7])) {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the new host never heard the guest's item: {heard:?}");
}

/// A stream heard but stopped (live pings, no acknowledgement): after STALL the host
/// starts a new one and names it in a Welcome, the guest follows it, and what the host
/// sends on it arrives, once and in order. Before, such a guest sat with live pings and
/// no changes until it left.
#[test]
fn a_stalled_stream_starts_again_and_the_guest_converges() {
    let (mut host, mut g, _) = host_and(1);
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let id = a.id().unwrap();
    let addr = host.peers.iter().find(|p| p.id == id).unwrap().addr.unwrap();
    // Items the guest never acknowledges: its states come, its acknowledgements do not.
    for i in 0..5u8 {
        host.send_reliable(Some(id), vec![1, i]);
    }
    host.take_events();
    let mut stalled = false;
    for seq in 1001..1041 {
        clock += Duration::from_millis(250);
        host.host_handle(Msg::State { id: PlayerId::from(id), seq, state: state(1.0) }, addr, clock);
        host.tick(clock);
        stalled |= host.take_events().contains(&Event::Stalled { id });
    }
    assert!(stalled, "the host saw the stream stop");
    for i in 0..5u8 {
        host.send_reliable(Some(id), vec![2, i]);
    }
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().filter(|e| matches!(e, Event::Reliable { item, .. } if item[0] == 2)).count() == 5);
    let after: Vec<Vec<u8>> = reliable_items(&seen[1]).into_iter().filter(|i| i[0] == 2).collect();
    assert_eq!(after, (0..5u8).map(|i| vec![2, i]).collect::<Vec<_>>());
    assert!(seen[1].iter().any(|e| matches!(e, Event::RelReset { id: 0 })), "the guest follows the new stream");
}

/// The guest's side of a stopped stream: its items unacknowledged while the host is heard
/// ask, after STALL, for a new stream (a Hello naming another).
#[test]
fn a_guest_whose_stream_stopped_asks_for_a_new_one() {
    let host: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let mut g = Session::join(&[host], "G", new_token()).unwrap();
    let mut now = Instant::now();
    g.guest_handle(Msg::Welcome { id: 1, epoch: 7 }, host, now);
    g.send_reliable(None, vec![4]);
    let mut stalled = false;
    for i in 0..40 {
        now += Duration::from_millis(250);
        g.guest_handle(Msg::State { id: 0, seq: i, state: state(1.0) }, host, now);
        g.tick(now);
        stalled |= g.take_events().contains(&Event::Stalled { id: 0 });
    }
    assert!(stalled && g.restream, "asks for a new stream");
    assert!((0..=u16::MAX).all(|e| ![0, e].contains(&other_epoch(e))), "never as a game that follows none, nor its own stream again");
    // The host's new stream ends the ask.
    g.guest_handle(Msg::Welcome { id: 1, epoch: 8 }, host, now);
    assert!(!g.restream);
}

/// A host that says it starts again (online-server.md §26.51): its guest is lost, not gone;
/// it says Hello while it waits, takes the host back, and leaves only after [`GRACE`]
/// without a word.
#[test]
fn a_guest_waits_for_a_host_that_restarts() {
    let host: SocketAddr = "127.0.0.1:9".parse().unwrap();
    let mut g = Session::join(&[host], "G", new_token()).unwrap();
    let mut now = Instant::now();
    g.guest_handle(Msg::Welcome { id: 1, epoch: 7 }, host, now);
    g.take_events();
    for _ in 0..BYE_COPIES {
        g.guest_handle(Msg::Restarting, host, now);
    }
    let ev = g.take_events();
    assert_eq!(ev.iter().filter(|e| **e == Event::HostRestarting).count(), 1, "{ev:?}");
    now += GRACE - Duration::from_secs(1);
    g.tick(now);
    assert!(!g.take_events().contains(&Event::HostGone), "waits for GRACE");
    // Back: the new server's Welcome (a far stream number) welcomes it anew.
    g.guest_handle(Msg::Welcome { id: 1, epoch: 900 }, host, now);
    let ev = g.take_events();
    assert!(ev.contains(&Event::HostBack) && ev.contains(&Event::Welcomed(1)), "{ev:?}");
    // Another restart, and no answer this time: gone after GRACE.
    g.guest_handle(Msg::Restarting, host, now);
    now += GRACE;
    g.tick(now);
    assert!(g.take_events().contains(&Event::HostGone));
}

/// The bytes on the wire, fixed: every sample message encodes to the bytes recorded in
/// `golden-packets.txt` (protocol [`VERSION`]). A change of names in the code must leave
/// them as they are; a change of the protocol rewrites the file on purpose
/// (`NVF_GOLDEN_WRITE=1`) and bumps `VERSION`.
#[test]
fn packets_are_the_recorded_bytes() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/net/golden-packets.txt");
    let mut text = format!("# protocol {VERSION}: one sample message a line, its encoded bytes in hex\n");
    for msg in super::fuzz::samples() {
        let bytes = encode(&msg);
        text.extend(bytes.iter().map(|b| format!("{b:02x}")));
        text.push('\n');
    }
    if std::env::var_os("NVF_GOLDEN_WRITE").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let recorded = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    for (i, (now, then)) in text.lines().zip(recorded.lines()).enumerate() {
        assert_eq!(now, then, "line {i} of golden-packets.txt");
    }
    assert_eq!(text.lines().count(), recorded.lines().count(), "the number of samples");
}

// The sessions (crate::sessions, online-server.md §26.43): the six cases of the Online
// architecture's stage 3, each on a host and guests on loopback, the host's events fed to
// a `Sessions` table in their order as the server does.

use crate::sessions::{AccountId, Closed, Heard, Phase, Refusal, SessionId, Sessions};

/// Feed every event of the host to `table`, in order; what it made of them.
fn hear_all(table: &mut Sessions, events: &[Event], now: Instant) -> Vec<Heard> {
    events.iter().map(|e| table.hear(e, now)).collect()
}

/// The session a `Joined` of `seen` opened for slot `id`.
fn joined(seen: &[Event], id: u8) -> SessionId {
    seen.iter()
        .find_map(|e| match e {
            Event::Joined { id: i, generation, .. } if *i == PlayerId::from(id) => Some(SessionId::new(id, *generation)),
            _ => None,
        })
        .expect("joined")
}

/// Log `s` in to `name` at once (the database said yes).
fn log_in(table: &mut Sessions, s: SessionId, name: &str) {
    let t = table.reserve(s, name).unwrap();
    assert!(table.authenticated(&t, name));
}

/// Case 1: a slot's player leaves and a new one takes the slot, both in one frame's
/// events. The new player is another session: logged in to nothing, holding nothing;
/// what the old one sent before it left is its own, not the new player's.
#[test]
fn sessions_a_slot_reused_in_one_frame_is_a_new_session() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let mut table = Sessions::default();
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    hear_all(&mut table, &seen[0], clock);
    let id = a.id().unwrap();
    let old = joined(&seen[0], id);
    log_in(&mut table, old, "Courier");
    // The host's stream first (a guest's goes once it has heard the host's).
    host.send_reliable(Some(id), vec![1]);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Reliable { .. })));
    // In one frame of the host: A sends an item and leaves, B joins in its slot.
    a.send_reliable(None, vec![7, 7]);
    let mut b = Session::join(&[addr], "B", new_token()).unwrap();
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].iter().any(|e| matches!(e, Event::Reliable { .. })));
    let mut batch = seen[0].clone();
    a.bye();
    drop(a);
    let seen = run(&mut [&mut host, &mut b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    batch.extend(seen[0].iter().cloned());
    assert_eq!(b.id(), Some(id), "the same slot: {batch:?}");
    let heard = hear_all(&mut table, &batch, clock);
    let new = joined(&batch, id);
    assert_ne!(new, old, "another generation");
    assert!(matches!(heard.iter().find(|h| matches!(h, Heard::From(_))), Some(Heard::From(s)) if *s == old), "the item was the old session's: {heard:?}");
    assert!(heard.iter().any(|h| matches!(h, Heard::Closed(e, Closed::Left) if e.id == old)), "{heard:?}");
    assert_eq!(table.phase(new), Some(Phase::Connected));
    assert!(table.account(new).is_none(), "the new player inherits no log-in");
    assert!(table.holder(&AccountId::new("courier")).is_none(), "the account is free");
    assert!(!host.is_session(old) && host.is_session(new));
}

/// Case 2: two players log in to one account at once (both passwords being checked): the
/// second is refused before its check, whatever the database would say.
#[test]
fn sessions_one_account_one_log_in_at_a_time() {
    let (mut host, mut g, _) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let mut table = Sessions::default();
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[1..].iter().all(|s| s.iter().any(|e| matches!(e, Event::Welcomed(_)))));
    hear_all(&mut table, &seen[0], clock);
    let (sa, sb) = (joined(&seen[0], a.id().unwrap()), joined(&seen[0], b.id().unwrap()));
    let ta = table.reserve(sa, "Boone").unwrap();
    assert_eq!(table.reserve(sb, "BOONE"), Err(Refusal::Taken));
    // A's password was wrong: B may try now, and A's late answer takes nothing.
    table.check_failed(&ta);
    let tb = table.reserve(sb, "boone").unwrap();
    assert!(!table.authenticated(&ta, "Boone"), "a failed check's ticket is spent");
    assert!(table.authenticated(&tb, "Boone"));
    assert_eq!(table.reserve(sa, "Boone"), Err(Refusal::Taken));
}

/// Case 3: the database answers a log-in after its player left: nothing is logged in,
/// and the account is free for the next.
#[test]
fn sessions_a_late_answer_after_leaving_is_dropped() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let mut table = Sessions::default();
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    hear_all(&mut table, &seen[0], clock);
    let sa = joined(&seen[0], a.id().unwrap());
    let ticket = table.reserve(sa, "Veronica").unwrap();
    a.bye();
    drop(a);
    // Another player is in the slot before the answer comes.
    let mut b = Session::join(&[addr], "B", new_token()).unwrap();
    let seen = run(&mut [&mut host, &mut b], &mut clock, step, |seen| seen[0].contains(&Event::Left(PlayerId::from(sa.slot()))) && seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    hear_all(&mut table, &seen[0], clock);
    let sb = joined(&seen[0], b.id().unwrap());
    assert_eq!(sb.slot(), sa.slot());
    assert!(!table.authenticated(&ticket, "Veronica"), "the answer was for a session that is over");
    table.check_failed(&ticket);
    assert!(table.account(sb).is_none() && table.holder(&AccountId::new("veronica")).is_none());
    assert!(table.reserve(sb, "Veronica").is_ok(), "the account is free");
}

/// Case 4: a player's link drops and comes back from a new address with its token: the
/// same session, its log-in kept; no new session is opened.
#[test]
fn sessions_a_return_from_a_new_address_is_the_same_session() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let mut table = Sessions::default();
    a.set_state(state(1.0));
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].iter().any(|e| matches!(e, Event::State { .. })));
    hear_all(&mut table, &seen[0], clock);
    let id = a.id().unwrap();
    let s = joined(&seen[0], id);
    log_in(&mut table, s, "Arcade");
    clock += LOST_AFTER + Duration::from_secs(1);
    host.tick(clock);
    let heard = hear_all(&mut table, &host.take_events(), clock);
    assert!(heard.iter().any(|h| matches!(h, Heard::Lost(x) if *x == s)), "{heard:?}");
    assert!(table.get(s).unwrap().lost.is_some());
    let Role::Guest { token, .. } = a.role else { unreachable!() };
    let mut back = Session::join(&[addr], "A", token).unwrap();
    drop(a);
    back.set_state(state(2.0));
    let seen = run(&mut [&mut host, &mut back], &mut clock, step, |seen| seen[0].contains(&Event::Back(PlayerId::from(id))));
    let heard = hear_all(&mut table, &seen[0], clock);
    assert!(heard.iter().all(|h| !matches!(h, Heard::Opened { .. } | Heard::Closed(..))), "{heard:?}");
    assert_eq!(host.session(id), Some(s), "the link's generation is kept");
    assert!(table.get(s).unwrap().lost.is_none());
    assert_eq!(table.name(s), Some("Arcade"));
}

/// Case 5: a lost player's grace runs out: its session closes as expired, its account is
/// free, and logging in to it again (a new session) is taken.
#[test]
fn sessions_the_grace_running_out_closes_the_session() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let mut table = Sessions::default();
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    hear_all(&mut table, &seen[0], clock);
    let s = joined(&seen[0], a.id().unwrap());
    log_in(&mut table, s, "Raul");
    drop(a);
    // What it sent before it went quiet is read first (at the clock it came by).
    std::thread::sleep(Duration::from_millis(20));
    host.tick(clock);
    hear_all(&mut table, &host.take_events(), clock);
    clock += LOST_AFTER + Duration::from_secs(1);
    host.tick(clock);
    let heard = hear_all(&mut table, &host.take_events(), clock);
    assert!(heard.iter().any(|h| matches!(h, Heard::Lost(x) if *x == s)), "{heard:?}");
    clock += GRACE;
    host.tick(clock);
    let heard = hear_all(&mut table, &host.take_events(), clock);
    assert!(heard.iter().any(|h| matches!(h, Heard::Closed(e, Closed::Expired) if e.id == s)), "{heard:?}");
    assert!(table.get(s).is_none() && table.holder(&AccountId::new("raul")).is_none());
    let mut again = Session::join(&[addr], "Raul", new_token()).unwrap();
    // On the test's clock, which ran on past the grace.
    if let Role::Guest { last_heard, .. } = &mut again.role {
        *last_heard = clock;
    }
    let seen = run(&mut [&mut host, &mut again], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    hear_all(&mut table, &seen[0], clock);
    let s2 = joined(&seen[0], again.id().unwrap());
    assert_ne!(s2, s);
    log_in(&mut table, s2, "Raul");
}

/// Case 6: the server sends an admin away and a new player takes the freed slot before
/// the server hears the end: the new player is not the admin (nor logged in), a kick
/// still meant for the old session does not touch it, and nothing addressed to the old
/// session reaches it.
#[test]
fn sessions_a_kicked_admins_slot_goes_to_a_stranger() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let mut table = Sessions::default();
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    hear_all(&mut table, &seen[0], clock);
    let admin = joined(&seen[0], a.id().unwrap());
    log_in(&mut table, admin, "Admin");
    // The server's `kick`: the session closes, then the link drops it.
    assert!(table.closing(admin, Closed::Kicked("by the operator".into())));
    assert!(host.kick_session(admin));
    assert!(table.account(admin).is_none(), "a closing session is nobody's");
    let mut b = Session::join(&[addr], "Stranger", new_token()).unwrap();
    let seen = run(&mut [&mut host, &mut b, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    assert_eq!(b.id(), Some(admin.slot()), "the freed slot");
    // Still meant for the admin: neither a second kick nor an item reaches the stranger.
    assert!(!host.kick_session(admin));
    assert!(!host.is_session(admin));
    let heard = hear_all(&mut table, &seen[0], clock);
    assert!(heard.iter().any(|h| matches!(h, Heard::Closed(e, Closed::Kicked(_)) if e.id == admin)), "{heard:?}");
    let stranger = joined(&seen[0], admin.slot());
    assert_eq!(table.phase(stranger), Some(Phase::Connected));
    assert!(table.account(stranger).is_none() && table.name(stranger).is_none());
    assert!(table.reserve(stranger, "Admin").is_ok(), "only with the admin's password");
}

/// What an online server addresses to one player goes only to the session its game
/// names (`Session::set_sessions`): a new player the link put in the slot before the game
/// heard of it gets nothing meant for the last.
#[test]
fn sessions_what_is_meant_for_a_session_reaches_only_it() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let old = joined(&seen[0], a.id().unwrap());
    host.set_sessions(HashMap::from([(old.slot(), (old.generation, 0))]));
    a.bye();
    drop(a);
    let mut b = Session::join(&[addr], "B", new_token()).unwrap();
    run(&mut [&mut host, &mut b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    assert_eq!(b.id(), Some(old.slot()));
    // The game has not heard of B yet: its items for slot 1 are A's.
    host.send_reliable(Some(old.slot()), vec![5]);
    assert!(!host.kick(old.slot()), "nor its kick");
    host.send_reliable(None, vec![6]);
    let seen = run(&mut [&mut host, &mut b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Reliable { item, .. } if item == &vec![6])));
    assert!(!seen[1].iter().any(|e| matches!(e, Event::Reliable { item, .. } if item == &vec![5])), "{:?}", seen[1]);
    // Once the game knows B, B is addressed.
    let new = host.session(old.slot()).unwrap();
    host.set_sessions(HashMap::from([(new.slot(), (new.generation, 0))]));
    host.send_reliable(Some(new.slot()), vec![7]);
    run(&mut [&mut host, &mut b], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Reliable { item, .. } if item == &vec![7])));
}

// Stage 7 (online-server.md §26.52): a host and guests on a simulated network, its clock
// moved on by the test (`wire::SimNet`).

/// Tick every session `ms` milliseconds of the network's clock, `steps` times; the events
/// each heard, in order.
fn run_sim(net: &SimNet, sessions: &mut [&mut Session], steps: usize, ms: u64) -> Vec<Vec<Event>> {
    let mut heard: Vec<Vec<Event>> = sessions.iter().map(|_| Vec::new()).collect();
    for _ in 0..steps {
        let now = net.advance(Duration::from_millis(ms));
        for (i, s) in sessions.iter_mut().enumerate() {
            s.tick(now);
            heard[i].extend(s.take_events());
        }
    }
    heard
}

#[test]
fn a_guest_joins_on_a_simulated_network() {
    let net = SimNet::new();
    let hp = net.port();
    let mut host = Session::host_sim(hp.clone());
    let mut g = Session::join_sim(net.port(), hp.addr(), "G", new_token());
    let heard = run_sim(&net, &mut [&mut host, &mut g], 100, 10);
    assert!(heard[1].contains(&Event::Welcomed(1)), "{:?}", heard[1]);
    assert!(heard[0].iter().any(|e| matches!(e, Event::Joined { id: 1, .. })));
}

// Stage 7 (online-server.md §26.52): load on a simulated network.

use crate::rel::{Lane, Limit, Limits};
use crate::repl::kind;

/// A state item (`kind::CHANGES`) numbered `i`, `size` bytes long.
fn state_item(i: u32, size: usize) -> Vec<u8> {
    let mut v = vec![kind::CHANGES];
    v.extend(i.to_le_bytes());
    v.resize(size.max(5), 0xAB);
    v
}

/// The numbers of the state items in `events` from player `from`, in the order heard.
fn state_numbers(events: &[Event], from: u8) -> Vec<u32> {
    events.iter().filter_map(|e| match e {
        Event::Reliable { id, item } if *id == from && item.first() == Some(&kind::CHANGES) => Some(u32::from_le_bytes(item[1..5].try_into().unwrap())),
        _ => None,
    }).collect()
}

/// A host and `n` guests on `net`, joined; `slow` guests' packets go through `noise`.
fn sim_world(net: &SimNet, n: usize, slow: &[usize], noise: Noise) -> (Session, Vec<Session>) {
    let hp = net.port();
    let mut host = Session::host_sim(hp.clone());
    let mut guests: Vec<Session> = (0..n)
        .map(|i| {
            let port = net.port();
            if slow.contains(&i) {
                net.set_noise(Some(port.addr()), noise);
            }
            Session::join_sim(port, hp.addr(), &format!("G{i}"), new_token())
        })
        .collect();
    let mut all: Vec<&mut Session> = std::iter::once(&mut host).chain(guests.iter_mut()).collect();
    let heard = run_sim(net, &mut all, 200, 10);
    for (i, h) in heard.iter().enumerate().skip(1) {
        assert!(h.iter().any(|e| matches!(e, Event::Welcomed(_))), "guest {} never welcomed: {h:?}", i - 1);
    }
    (host, guests)
}

/// One step of `ms` for everyone; what each heard.
fn step_all(net: &SimNet, host: &mut Session, guests: &mut [Session], steps: usize) -> Vec<Vec<Event>> {
    let mut all: Vec<&mut Session> = std::iter::once(host).chain(guests.iter_mut()).collect();
    run_sim(net, &mut all, steps, 10)
}

/// A slow player (16 KB/s) beside fast ones: the fast ones get a large state at once, the
/// slow one's chat is not held behind its state backlog, its queue keeps to its limit,
/// and its state comes in order.
#[test]
fn a_slow_guest_holds_back_no_one_and_its_answers_pass_its_backlog() {
    let net = SimNet::new();
    let noise = Noise { rate: Some(16 * 1024), delay: Duration::from_millis(40), seed: 3, ..Noise::default() };
    let (mut host, mut guests) = sim_world(&net, 4, &[3], noise);
    let slow_id = guests[3].id().unwrap();
    for i in 0..1500u32 {
        host.send_reliable(None, state_item(i, 200));
    }
    // Half a second on, the slow one's pipe is full of state; then a chat line to all.
    let mut heard = step_all(&net, &mut host, &mut guests, 50);
    host.send_reliable(None, vec![kind::CHAT, 1, 2, 3]);
    let mut chat_at = None;
    for step in 0..300 {
        let h = step_all(&net, &mut host, &mut guests, 1);
        if chat_at.is_none() && h[4].iter().any(|e| matches!(e, Event::Reliable { item, .. } if item.first() == Some(&kind::CHAT))) {
            chat_at = Some(step);
        }
        for (a, b) in heard.iter_mut().zip(h) {
            a.extend(b);
        }
        let q = host.queues(net.now());
        let s = q.iter().find(|q| q.id == slow_id).unwrap();
        assert!(s.lanes[Lane::State as usize].items <= Limits::default().state.items);
    }
    let chat_at = chat_at.expect("the slow guest never heard the chat line");
    assert!(chat_at < 60, "the chat line waited {} ms behind the state", chat_at * 10);
    for (g, h) in heard.iter().enumerate().take(4).skip(1) {
        assert_eq!(state_numbers(h, 0), (0..1500).collect::<Vec<_>>(), "fast guest {g}");
    }
    let slow = state_numbers(&heard[4], 0);
    assert!(slow.len() < 1500, "the slow guest had everything already");
    assert_eq!(slow, (0..slow.len() as u32).collect::<Vec<_>>(), "in order, once each");
    assert!(!heard[0].iter().any(|e| matches!(e, Event::Overflow { .. } | Event::Left(_))));
}

/// A state lane that runs over is sent afresh (a new generation, `RelReset`) the first
/// time; again within a minute, the player is sent away after `DOOMED_FOR`, and nobody
/// else is touched.
#[test]
fn a_state_lane_that_runs_over_is_sent_afresh_then_its_player_is_sent_away() {
    let net = SimNet::new();
    let noise = Noise { rate: Some(2 * 1024), seed: 5, ..Noise::default() };
    let (mut host, mut guests) = sim_world(&net, 2, &[1], noise);
    host.set_limits(Limits { state: Limit { items: 100, bytes: 1 << 20 }, ..Limits::default() });
    let (fast_id, slow_id) = (guests[0].id().unwrap(), guests[1].id().unwrap());
    let mut heard: Vec<Vec<Event>> = vec![Vec::new(); 3];
    let mut n = 0;
    for _ in 0..800 {
        for _ in 0..10 {
            host.send_reliable(None, state_item(n, 50));
            n += 1;
        }
        for (a, b) in heard.iter_mut().zip(step_all(&net, &mut host, &mut guests, 1)) {
            a.extend(b);
        }
    }
    let overflows: Vec<(u8, Overflow)> = heard[0].iter().filter_map(|e| if let Event::Overflow { id, action, .. } = e { Some((*id, *action)) } else { None }).collect();
    assert_eq!(overflows.first(), Some(&(slow_id, Overflow::Restarted)), "{overflows:?}");
    assert!(overflows.contains(&(slow_id, Overflow::Closing)), "{overflows:?}");
    assert!(overflows.iter().all(|(id, _)| *id == slow_id), "{overflows:?}");
    assert!(heard[0].contains(&Event::RelReset { id: slow_id }));
    assert!(heard[0].iter().any(|e| matches!(e, Event::QueueHigh { id, lane: Lane::State, .. } if *id == slow_id)));
    // Sent away by the link (nobody kicked it), the fast one still here with all of it.
    assert!(heard[0].contains(&Event::Left(PlayerId::from(slow_id))));
    assert!(!heard[0].contains(&Event::Left(PlayerId::from(fast_id))));
    assert!(host.peers.iter().all(|p| p.id != slow_id));
    assert_eq!(state_numbers(&heard[1], 0), (0..n).collect::<Vec<_>>());
    // A new generation was started for it before it went.
    assert!(heard[2].contains(&Event::RelReset { id: 0 }) || heard[2].contains(&Event::HostGone) || heard[2].contains(&Event::HostLost), "{:?}", heard[2].iter().filter(|e| !matches!(e, Event::Reliable { .. })).collect::<Vec<_>>());
}

/// The operations' lane running over sends its player away at once (no fresh state
/// mends it); a guest's own lane drops what does not fit.
#[test]
fn an_operations_lane_that_runs_over_sends_its_player_away() {
    let net = SimNet::new();
    let noise = Noise { rate: Some(1024), seed: 9, ..Noise::default() };
    let (mut host, mut guests) = sim_world(&net, 1, &[0], noise);
    host.set_limits(Limits { ops: Limit { items: 20, bytes: 64 << 10 }, ..Limits::default() });
    let id = guests[0].id().unwrap();
    for i in 0..40u8 {
        host.send_reliable(Some(id), vec![kind::TRADE, i]);
    }
    let heard = step_all(&net, &mut host, &mut guests, 700);
    assert!(heard[0].iter().any(|e| matches!(e, Event::Overflow { lane: Lane::Ops, action: Overflow::Closing, .. })));
    assert!(heard[0].contains(&Event::Left(PlayerId::from(id))));
    // A guest's own: dropped, told.
    guests[0].set_limits(Limits { ops: Limit { items: 2, bytes: 64 << 10 }, ..Limits::default() });
    for i in 0..5u8 {
        guests[0].send_reliable(None, vec![kind::CHAT, i]);
    }
    let dropped = guests[0].take_events().iter().filter(|e| matches!(e, Event::Overflow { action: Overflow::Dropped, .. })).count();
    assert_eq!(dropped, 3);
}

/// Loss, copies and reordering both ways: every item comes once and in order.
#[test]
fn items_come_once_and_in_order_through_loss_copies_and_reordering() {
    let net = SimNet::new();
    let (mut host, mut guests) = sim_world(&net, 1, &[], Noise::default());
    net.set_noise(None, Noise { loss: 0.2, dup: 0.1, delay: Duration::from_millis(30), jitter: Duration::from_millis(60), seed: 11, ..Noise::default() });
    let id = guests[0].id().unwrap();
    for i in 0..500 {
        host.send_reliable(Some(id), state_item(i, 120));
        guests[0].send_reliable(None, state_item(10_000 + i, 60));
    }
    let heard = step_all(&net, &mut host, &mut guests, 3000);
    assert_eq!(state_numbers(&heard[1], 0), (0..500).collect::<Vec<_>>());
    assert_eq!(state_numbers(&heard[0], id), (10_000..10_500).collect::<Vec<_>>());
    assert!(!heard[0].iter().any(|e| matches!(e, Event::Left(_) | Event::Overflow { .. })));
}

/// A guest that does not hear its host sends it none of its reliable items (before, all
/// that waited went again every `RESEND`, more with each one queued: 350 KB/s by the end
/// of a 2-minute drop): its Hello and its states go on as in play. Once the host is heard
/// again, what waited comes, once and in order (online-server.md §26.317).
#[test]
fn a_lost_host_is_sent_no_reliable_items() {
    let net = SimNet::new();
    let (mut host, mut guests) = sim_world(&net, 1, &[], Noise::default());
    let id = guests[0].id().unwrap();
    guests[0].set_state(state(1.0));
    let ends = [host.local_addr().unwrap(), host.peer_addr(id).unwrap()];
    for end in ends {
        net.set_noise(Some(end), Noise { loss: 1.0, ..Noise::default() });
    }
    // An item of 1000 bytes a second, for 65 s with the link cut.
    let mut at_loss = None;
    for second in 0..65u32 {
        guests[0].send_reliable(None, state_item(second, 1000));
        let heard = step_all(&net, &mut host, &mut guests, 100);
        assert!(state_numbers(&heard[0], id).is_empty());
        if heard[1].contains(&Event::HostLost) {
            at_loss = Some((second, guests[0].traffic()[0]));
        }
    }
    let (second, before) = at_loss.expect("the host was never lost");
    let after = guests[0].traffic()[0];
    assert_eq!(after.resent, before.resent, "nothing goes again to a host not heard");
    let a_second = (after.sent - before.sent) / u64::from(64 - second);
    assert!((500..8_000).contains(&a_second), "{a_second} bytes a second");
    assert_eq!(after.pending, 65);
    for end in ends {
        net.set_noise(Some(end), Noise::default());
    }
    let heard = step_all(&net, &mut host, &mut guests, 100);
    assert!(heard[1].contains(&Event::HostBack));
    assert_eq!(state_numbers(&heard[0], id), (0..65).collect::<Vec<_>>());
    assert_eq!(guests[0].traffic()[0].pending, 0);
}

/// A host that is heard but takes nothing (only the way to it is cut) is not lost: the
/// guest sees how long its items have waited, and nothing once they are taken
/// (online-server.md §26.317).
#[test]
fn a_host_that_takes_nothing_is_seen() {
    let net = SimNet::new();
    let (mut host, mut guests) = sim_world(&net, 1, &[], Noise::default());
    let end = host.local_addr().unwrap();
    assert_eq!(guests[0].unanswered(net.now()), None);
    net.set_noise(Some(end), Noise { loss: 1.0, ..Noise::default() });
    guests[0].send_reliable(None, state_item(0, 100));
    let heard = step_all(&net, &mut host, &mut guests, 300);
    assert!(!heard[1].contains(&Event::HostLost));
    assert!(guests[0].unanswered(net.now()).is_some_and(|w| w >= Duration::from_millis(2900)));
    net.set_noise(Some(end), Noise::default());
    let heard = step_all(&net, &mut host, &mut guests, 50);
    assert_eq!(state_numbers(&heard[0], guests[0].id().unwrap()), vec![0]);
    assert_eq!(guests[0].unanswered(net.now()), None);
}

/// A large first state (1.2 MB, 12,000 items) to a player that just joined, while
/// twenty more join at once on a lossy network: it all comes, the queue empties.
#[test]
fn a_large_first_state_and_many_joins_at_once() {
    let net = SimNet::new();
    let (mut host, mut guests) = sim_world(&net, 1, &[], Noise::default());
    net.set_noise(None, Noise { loss: 0.05, delay: Duration::from_millis(20), jitter: Duration::from_millis(20), seed: 13, ..Noise::default() });
    let id = guests[0].id().unwrap();
    for i in 0..12_000 {
        host.send_reliable(Some(id), state_item(i, 100));
    }
    let hp = host.local_addr().unwrap();
    for i in 0..20 {
        guests.push(Session::join_sim(net.port(), hp, &format!("J{i}"), new_token()));
    }
    let heard = step_all(&net, &mut host, &mut guests, 1500);
    let got = state_numbers(&heard[1], 0);
    assert_eq!(got, (0..12_000).collect::<Vec<_>>());
    for (i, h) in heard.iter().enumerate().skip(2) {
        assert!(h.iter().any(|e| matches!(e, Event::Welcomed(_))), "joiner {i}");
    }
    let q = host.queues(net.now());
    assert_eq!(q.len(), 21);
    assert!(q.iter().all(|q| q.lanes.iter().all(|l| l.items == 0)), "{q:?}");
}

/// A stream of junk at the host: it is read within the tick's budget, makes no event,
/// keeps no record, and the player's items still come.
#[test]
fn a_flood_of_junk_holds_the_players_back_but_little() {
    let net = SimNet::new();
    let (mut host, mut guests) = sim_world(&net, 1, &[], Noise::default());
    let id = guests[0].id().unwrap();
    let hp = host.local_addr().unwrap();
    let junk = net.port();
    let mut rng = crate::net::wire::Rng::new(17);
    let mut heard: Vec<Vec<Event>> = vec![Vec::new(); 2];
    let mut at = None;
    for step in 0..300 {
        for _ in 0..1000 {
            let n = 20 + (rng.next_u64() % 1200) as usize;
            let bytes: Vec<u8> = (0..n).map(|_| rng.next_u64() as u8).collect();
            junk.send_raw(&bytes, hp);
        }
        if step == 100 {
            host.send_reliable(Some(id), vec![kind::CHAT, 7]);
        }
        let h = step_all(&net, &mut host, &mut guests, 1);
        if at.is_none() && h[1].iter().any(|e| matches!(e, Event::Reliable { item, .. } if item.first() == Some(&kind::CHAT))) {
            at = Some(step - 100);
        }
        for (a, b) in heard.iter_mut().zip(h) {
            a.extend(b);
        }
    }
    let at = at.expect("the chat line never came");
    assert!(at < 30, "the chat line came {} ms late", at * 10);
    assert!(heard[0].iter().all(|e| e.sender() == Some(id) || e.sender().is_none()), "{:?}", &heard[0][..heard[0].len().min(5)]);
    assert!(!heard[0].iter().any(|e| matches!(e, Event::Left(_) | Event::Lost(_))));
    assert!(host.traffic().iter().all(|t| t.id == id));
}

/// The stage-6 contract keeps on the lanes (online-server.md §26.50, §26.52): everything
/// of the world's state (a snapshot's start and end, creations and their components,
/// effects, carried items, life) rides one lane, so it keeps its order; only what touches
/// no object's state goes on the others; a plugin's parts and files only from the host.
#[test]
fn the_world_s_state_rides_one_lane_in_order() {
    use crate::repl::lane_of;
    for k in [kind::CHANGES, kind::DIGEST, kind::EFFECTS, kind::CARRY, kind::LOOSE, kind::LIFE] {
        assert_eq!(lane_of(&[k, 0, 0], true), Lane::State, "kind {k}");
        assert_eq!(lane_of(&[k, 0, 0], false), Lane::State, "kind {k}");
    }
    for k in [kind::CHAT, kind::NOTICE, kind::GM, kind::TRADE, kind::WAGER, kind::STASH, kind::ACCOUNT] {
        assert_eq!(lane_of(&[k, 0, 0], true), Lane::Ops, "kind {k}");
    }
    assert_eq!(lane_of(&[kind::ACCOUNT, 6, 0], true), Lane::Bulk);
    assert_eq!(lane_of(&[kind::ACCOUNT, 8, 0], true), Lane::Bulk);
    assert_eq!(lane_of(&[kind::ACCOUNT, 8, 0], false), Lane::Ops);
    // State, operations and bulk mixed: each lane's items in the order sent.
    let net = SimNet::new();
    let (mut host, mut guests) = sim_world(&net, 1, &[], Noise::default());
    net.set_noise(None, Noise { loss: 0.1, jitter: Duration::from_millis(40), seed: 21, ..Noise::default() });
    let id = guests[0].id().unwrap();
    for i in 0..300u32 {
        host.send_reliable(Some(id), state_item(i, 80));
        if i % 3 == 0 {
            host.send_reliable(Some(id), vec![kind::CHAT, (i / 3) as u8]);
        }
        if i % 5 == 0 {
            host.send_reliable(Some(id), vec![kind::ACCOUNT, 8, (i / 5) as u8]);
        }
    }
    let heard = step_all(&net, &mut host, &mut guests, 1000);
    let of = |k: u8, sub: Option<u8>| -> Vec<u8> {
        heard[1].iter().filter_map(|e| match e {
            Event::Reliable { item, .. } if item[0] == k && sub.is_none_or(|s| item.get(1) == Some(&s)) => item.last().copied(),
            _ => None,
        }).collect()
    };
    assert_eq!(state_numbers(&heard[1], 0), (0..300).collect::<Vec<_>>());
    assert_eq!(of(kind::CHAT, None), (0..100).collect::<Vec<u8>>());
    assert_eq!(of(kind::ACCOUNT, Some(8)), (0..60).collect::<Vec<u8>>());
}

/// On a link that reorders, a guest hears nothing of the host's stream before its Welcome
/// (online-server.md §26.52, the live check: a server's plugin list came first, the Welcome
/// after it was taken as a new server's, and the game waited for a list that never came
/// again).
#[test]
fn a_guest_hears_its_welcome_before_the_stream() {
    for seed in 1..40u64 {
        let net = SimNet::new();
        net.set_noise(None, Noise { delay: Duration::from_millis(20), jitter: Duration::from_millis(120), seed, ..Noise::default() });
        let hp = net.port();
        let mut host = Session::host_sim(hp.clone());
        let mut g = Session::join_sim(net.port(), hp.addr(), "G", new_token());
        let mut heard = Vec::new();
        for _ in 0..300 {
            let now = net.advance(Duration::from_millis(10));
            host.tick(now);
            for e in host.take_events() {
                if let Event::Joined { id, .. } = e {
                    for i in 0..20u8 {
                        host.send_reliable(Some(id as u8), vec![kind::ACCOUNT, 6, i]);
                        host.send_reliable(Some(id as u8), vec![kind::CHAT, i]);
                    }
                }
            }
            g.tick(now);
            heard.extend(g.take_events());
        }
        let welcomed = heard.iter().position(|e| matches!(e, Event::Welcomed(_))).expect("never welcomed");
        let first = heard.iter().position(|e| matches!(e, Event::Reliable { .. })).expect("nothing came");
        assert!(welcomed < first, "seed {seed}: an item came before the Welcome");
        assert_eq!(heard.iter().filter(|e| matches!(e, Event::Welcomed(_))).count(), 1, "seed {seed}");
        assert_eq!(heard.iter().filter(|e| matches!(e, Event::Reliable { .. })).count(), 40, "seed {seed}");
    }
}

/// A player whose link carries almost nothing: its stream is seen stopped, started again
/// once, and the second time within a minute it is sent away (not the whole state again
/// every 6 s).
#[test]
fn a_stream_seen_stopped_twice_in_a_minute_sends_its_player_away() {
    let net = SimNet::new();
    let (mut host, mut guests) = sim_world(&net, 2, &[], Noise::default());
    let (fast_id, slow_id) = (guests[0].id().unwrap(), guests[1].id().unwrap());
    let slow_addr = host.peer_addr(slow_id).unwrap();
    net.set_noise(Some(slow_addr), Noise { rate: Some(200), seed: 4, ..Noise::default() });
    let mut heard: Vec<Vec<Event>> = vec![Vec::new(); 3];
    for k in 0..2500u32 {
        if k % 10 == 0 {
            host.send_reliable(None, state_item(k, 600));
        }
        for (a, b) in heard.iter_mut().zip(step_all(&net, &mut host, &mut guests, 1)) {
            a.extend(b);
        }
    }
    let stalls = heard[0].iter().filter(|e| **e == Event::Stalled { id: slow_id }).count();
    assert_eq!(stalls, 2, "{:?}", heard[0].iter().filter(|e| !matches!(e, Event::Reliable { .. } | Event::State { .. })).collect::<Vec<_>>());
    assert!(heard[0].iter().any(|e| matches!(e, Event::Overflow { id, action: Overflow::Closing, .. } if *id == slow_id)));
    assert!(heard[0].contains(&Event::Left(PlayerId::from(slow_id))));
    assert!(!heard[0].contains(&Event::Left(PlayerId::from(fast_id))));
    assert!(!heard[0].contains(&Event::Stalled { id: fast_id }));
}

/// A player whose body stays ([`Session::set_bodies`], online-server.md §26.132) is not
/// dropped by its goodbye: it is lost, the other player is not told it left, and it is
/// dropped when its time is over; one not listed goes with its goodbye.
#[test]
fn a_goodbye_leaves_the_body_until_its_time() {
    let (mut host, mut g, addr) = host_and(2);
    let mut b = g.pop().unwrap();
    let mut a = g.pop().unwrap();
    let mut clock = Instant::now();
    let step = Duration::from_millis(10);
    let seen = run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| {
        seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))) && seen[2].iter().any(|e| matches!(e, Event::Welcomed(_)))
    });
    let ida = a.id().unwrap();
    let (sa, sb) = (joined(&seen[0], ida), joined(&seen[0], b.id().unwrap()));
    host.set_bodies(HashMap::from([(ida, (sa.generation, Duration::MAX))]));
    a.set_state(PlayerState { feet: [7.0, 8.0, 9.0], ..state(0.0) });
    run(&mut [&mut host, &mut a, &mut b], &mut clock, step, |seen| seen[0].iter().any(|e| matches!(e, Event::State { .. })));
    a.bye();
    drop(a);
    let seen = run(&mut [&mut host, &mut b], &mut clock, step, |seen| seen[0].contains(&Event::Lost(PlayerId::from(ida))));
    assert!(!seen[0].contains(&Event::Left(PlayerId::from(ida))) && !seen[1].contains(&Event::Left(PlayerId::from(ida))), "{seen:?}");
    assert_eq!(host.peer_addr(ida).map(|a| a.ip()), Some(addr.ip()), "the address it left from is kept");
    // The others go on hearing where it stands: its body is drawn there for them.
    let mut states = 0;
    run(&mut [&mut host, &mut b], &mut clock, step, |seen| {
        states = seen[1].iter().filter(|e| matches!(e, Event::State { id, state } if *id == PlayerId::from(ida) && state.feet == [7.0, 8.0, 9.0])).count();
        states >= 3
    });
    assert!(states >= 3, "{states}");
    // One not listed goes with its goodbye.
    b.bye();
    drop(b);
    let seen = run(&mut [&mut host], &mut clock, step, |seen| seen[0].contains(&Event::Left(PlayerId::from(sb.slot()))));
    assert!(!seen[0].contains(&Event::Left(PlayerId::from(ida))));
    // Long past the link's grace, its fight not over: still here.
    clock += GRACE * 3;
    host.tick(clock);
    assert!(!host.take_events().contains(&Event::Left(PlayerId::from(ida))));
    assert!(host.is_session(sa));
    // Its fight is over, and its three minutes were up long ago.
    host.set_bodies(HashMap::from([(ida, (sa.generation, Duration::from_secs(180)))]));
    run(&mut [&mut host], &mut clock, step, |seen| seen[0].contains(&Event::Left(PlayerId::from(ida))));
}

/// A game killed without a goodbye and started again within the grace (the same token, a
/// new socket; online-server.md §26.260): the old session closes and a new one opens, in
/// one round of events, logged in to nothing, so the new game's log-in is taken. Before,
/// it was given the old session, which was logged in already: its log-in was never
/// answered, and it waited behind the syncing screen for good. The host having started the
/// stream again meanwhile (nobody took it) changes nothing.
#[test]
fn sessions_a_game_started_again_is_a_new_session() {
    for restarted_stream in [false, true] {
        let (mut host, mut g, addr) = host_and(1);
        let mut a = g.pop().unwrap();
        let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
        let mut table = Sessions::default();
        let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
        hear_all(&mut table, &seen[0], clock);
        let (id, old) = (a.id().unwrap(), joined(&seen[0], a.id().unwrap()));
        a.send_reliable(None, vec![1]);
        run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].contains(&Event::Reliable { id, item: vec![1] }));
        log_in(&mut table, old, "Cass");
        let Role::Guest { token, .. } = a.role else { unreachable!() };
        // Bound before the old socket closes: other tests opening sockets at the same time
        // can be what hands the port just freed to this one, and from the old address it is
        // the old game's Hello, late.
        let mut again = Session::join(&[addr], "Cass", token).unwrap();
        drop(a);
        if restarted_stream {
            let p = host.peers.iter_mut().find(|p| p.id == id).unwrap();
            (p.epoch, p.rel, p.spoken) = (next_epoch(p.epoch), Lanes::new(), false);
        }
        let seen = run(&mut [&mut host, &mut again], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
        let heard = hear_all(&mut table, &seen[0], clock);
        assert!(heard.iter().any(|h| matches!(h, Heard::Closed(e, _) if e.id == old)), "{heard:?}");
        let new = joined(&seen[0], again.id().unwrap());
        assert_ne!(new, old);
        assert_eq!(table.phase(new), Some(Phase::Connected), "it logs in as any new player");
        log_in(&mut table, new, "Cass");
        again.send_reliable(None, vec![2]);
        let id = again.id().unwrap();
        run(&mut [&mut host, &mut again], &mut clock, step, |seen| seen[0].contains(&Event::Reliable { id, item: vec![2] }));
    }
}

/// The same with a body that stays ([`Session::set_bodies`]): the old session is lost as by
/// a goodbye, from its address, and the new game has a slot of its own; its log-in is the
/// one that ends the old session (`accounts`).
#[test]
fn a_game_started_again_leaves_its_body_as_a_goodbye_does() {
    let (mut host, mut g, addr) = host_and(1);
    let mut a = g.pop().unwrap();
    let (mut clock, step) = (Instant::now(), Duration::from_millis(10));
    let seen = run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    let id = a.id().unwrap();
    let old = joined(&seen[0], id);
    a.send_reliable(None, vec![1]);
    run(&mut [&mut host, &mut a], &mut clock, step, |seen| seen[0].contains(&Event::Reliable { id, item: vec![1] }));
    host.set_bodies(HashMap::from([(id, (old.generation, Duration::from_secs(180)))]));
    let Role::Guest { token, .. } = a.role else { unreachable!() };
    let mut again = Session::join(&[addr], "G0", token).unwrap();
    drop(a);
    let seen = run(&mut [&mut host, &mut again], &mut clock, step, |seen| seen[1].iter().any(|e| matches!(e, Event::Welcomed(_))));
    assert!(seen[0].contains(&Event::Lost(PlayerId::from(id))) && !seen[0].contains(&Event::Left(PlayerId::from(id))), "{:?}", seen[0]);
    let new = joined(&seen[0], again.id().unwrap());
    assert_ne!(new.slot(), old.slot());
    assert!(host.is_session(old) && host.is_session(new));
    assert_eq!(host.peer_addr(id).map(|a| a.ip()), Some(addr.ip()), "the address it left from is kept");
}
