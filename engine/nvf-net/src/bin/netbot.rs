//! The online server's light load-test bots (docs/design/online-server.md P4): many
//! players on the wire, without a game each. A headless game as a bot takes 2 GB or more
//! (`tools/stress/bots.py`); these take kilobytes, so 50 or 150 run on one machine.
//!
//! Each bot joins the server as a player of its own (its own socket and token), is given
//! a spot on a grid round Goodsprings in the Mojave (worldspace `0x000DA726`), and walks a
//! circle there, sending its state as a game does ([`nvf_net::net::SEND_HZ`]). The server
//! makes each one its stand-in actor and loads and simulates the cells round it, as for a
//! real player. Once welcomed it registers its account (`NetBot<n>`) and, when that name is
//! taken, logs in to it, as a player does (online-server.md §26.2: a server takes a
//! player's movement only once it is logged in), with the password in
//! `NVF_NETBOT_PASSWORD` (the server's `bots` passes its own; `netbot` alone without it).
//! Logged in, it asks for its kept character and, when there is none, sends a character's
//! sheet ([`SHEET`]): the server takes a player's movement only once it keeps a character.
//!
//! Usage: `netbot <server address> <bots> <seconds> [spacing]`: `spacing` (game units,
//! 16384 by default: four cells) between the grid's spots. Prints when each bot is
//! welcomed or refused, and at the end how many joined, the bytes each sent and heard on
//! average, and the events each heard.
//!
//! Test aids, for the server's checks (docs/design/online-server.md §26.1, the smoke
//! scenarios `online-*`): `NVF_NETBOT_CHAT=<seconds>` says a chat line that often (a bot
//! is logged in, so the server passes it on); `NVF_NETBOT_FLOOD=<n>` sends `n` movement
//! steps a round (20 rounds a second), past the gate's rate; `NVF_NETBOT_NO_ACCOUNT=<k>`:
//! the first `k` bots log in to no account (the server drops their movement and chat, and
//! sends them away after its `--login-seconds`); `NVF_NETBOT_SHAKES=<n>`: `n` more sockets
//! each start a new handshake every round from the third second and leave it there (a
//! flood of handshakes, for the server's guard, `nvf_net::secure`).
//! `NVF_NETBOT_STASH=<file>`: the first bot stands at its spot, and once logged in and the
//! file names a container reference (hex), works that container as a player's menu would,
//! a step every 2 seconds ([`STASH_STEPS`]), printing each view and refusal it hears (the
//! server's operations, online-server.md §26.44).
//! `NVF_NETBOT_DROP=<n>`: the first bot, 5 seconds after it logged in, drops `n` caps at its feet (its
//! cell given as the Mojave's worldspace, the space the server checks), and prints the
//! server's answer; with `NVF_NETBOT_PICKUP=1` it picks the dropped reference up again 4
//! seconds after the server made it, or with `NVF_NETBOT_PICKUP=0x<reference>` that
//! reference 5 seconds after the log-in (the loose items the server keeps, §26.45). The
//! drop and the pickup are each sent twice under one number (§26.46).

use nvf_net::net::{new_token, Event, InputFrame, Place, PlayerState, Progress, Session, DEFAULT_PORT, VERSION};
use nvf_net::repl::{self, chat_channel, Account, Chat, Loose, Stash};
use nvf_net::secure::{Identity, Links, Opened};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// The Mojave's worldspace and a spot in Goodsprings to build the grid round
/// [observed: a player standing in Goodsprings, the online test of 2026-11-29].
const MOJAVE: u32 = 0x000D_A726;
const GOODSPRINGS: [f32; 3] = [-71_680.0, 2_048.0, 8_373.0];
/// How far a bot walks from its spot (game units) and how long a lap takes (seconds).
const LAP_RADIUS: f32 = 300.0;
const LAP_SECS: f32 = 30.0;

/// Bot `i` of `n`'s spot: a square grid of spots `spacing` apart, centred on Goodsprings.
fn spot(i: usize, n: usize, spacing: f32) -> [f32; 3] {
    let side = (n as f32).sqrt().ceil() as i32 | 1;
    let half = side / 2;
    let (x, y) = ((i as i32) % side - half, (i as i32) / side - half);
    [GOODSPRINGS[0] + x as f32 * spacing, GOODSPRINGS[1] + y as f32 * spacing, GOODSPRINGS[2]]
}

/// A bot's character's sheet (`fnv_game::chargen::Sheet` as JSON; `{}` is the bot's
/// number): the attributes add up to 40, three taggable skills (Medicine, Guns, Speech:
/// actor values 37, 41, 43), no traits, the default look.
const SHEET: &str = r#"{"look":null,"name":"NetBot {}","special":[6,6,6,6,6,5,5],"tags":[37,41,43],"traits":[]}"#;

/// The first bot's steps with a container (`NVF_NETBOT_STASH`): caps (`0x0000000F`) put
/// and taken, a take of more than is there, a put of Stimpaks (`0x00015169`), a take of 2
/// of them sent twice under one number (taken once, §26.46), a take of caps that are not
/// there sent twice (refused, and the copy answered the same); `None` asks the contents
/// again.
const STASH_STEPS: [Option<(bool, u32, i32, u8)>; 8] = [
    None,
    Some((true, 0x0000_000F, 10, 1)),
    Some((false, 0x0000_000F, 4, 1)),
    Some((false, 0x0000_000F, 1000, 1)),
    Some((true, 0x0001_5169, 5, 1)),
    Some((false, 0x0001_5169, 2, 2)),
    Some((false, 0x0000_000F, 4, 2)),
    None,
];

/// A bot's account: none asked yet, its registration or log-in asked, logged in, or none
/// (`NVF_NETBOT_NO_ACCOUNT`).
#[derive(Clone, Copy, PartialEq)]
enum Login {
    Ask,
    Registering,
    LoggingIn,
    In,
    Off,
}

/// A socket that floods the server with handshakes (`NVF_NETBOT_SHAKES`).
struct Shaker {
    sock: UdpSocket,
    links: Links,
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: netbot <server address> <bots> <seconds> [spacing]");
        std::process::exit(2);
    }
    let at = if args[1].contains(':') { args[1].clone() } else { format!("{}:{DEFAULT_PORT}", args[1]) };
    let server: Vec<SocketAddr> = at.to_socket_addrs().map(|a| a.collect()).unwrap_or_default();
    if server.is_empty() {
        eprintln!("netbot: cannot find {at}");
        std::process::exit(1);
    }
    let n: usize = args[2].parse().unwrap_or(1);
    let secs: f32 = args[3].parse().unwrap_or(60.0);
    let spacing: f32 = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(16_384.0);
    let aid = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| *v > 0.0);
    let (chat_every, flood) = (aid("NVF_NETBOT_CHAT"), aid("NVF_NETBOT_FLOOD").map_or(0, |n| n as u32));
    let no_account = aid("NVF_NETBOT_NO_ACCOUNT").map_or(0, |k| k as usize);
    let password = std::env::var("NVF_NETBOT_PASSWORD").unwrap_or_else(|_| "netbot-password".to_string());
    let mut bots: Vec<(Session, [f32; 3], usize, Login)> = Vec::new();
    for i in 0..n {
        match Session::join(&server, &format!("NetBot{}", i + 1), new_token()) {
            Ok(s) => bots.push((s, spot(i, n, spacing), 0, if i < no_account { Login::Off } else { Login::Ask })),
            Err(e) => eprintln!("netbot {}: cannot open a socket: {e}", i + 1),
        }
    }
    let local = if server[0].ip().is_loopback() { "127.0.0.1:0" } else { "0.0.0.0:0" };
    let mut shakers: Vec<Shaker> = (0..aid("NVF_NETBOT_SHAKES").map_or(0, |k| k as usize))
        .filter_map(|_| UdpSocket::bind(local).ok())
        .filter(|s| s.set_nonblocking(true).is_ok())
        .map(|sock| Shaker { sock, links: Links::new(Identity::generate()) })
        .collect();
    let (mut shakes, mut answered) = (0u64, 0u64);
    let mut said = 0.0f32;
    let mut first_step = 0u32;
    let start = Instant::now();
    let (mut joined, mut refused) = (0, 0);
    let stash_file = std::env::var("NVF_NETBOT_STASH").ok();
    // The container, once the file names it, the next step and when it is due.
    let (mut stash, mut step, mut step_at): (Option<u32>, usize, f32) = (None, 0, 0.0);
    // The drop (`NVF_NETBOT_DROP`): asked once; the server's reference and when it came;
    // the pickup asked.
    let drop_caps = aid("NVF_NETBOT_DROP").map(|n| n as i32);
    // The first bot's commands' numbers (§26.46).
    let mut serial: u32 = 0;
    let pick_up = aid("NVF_NETBOT_PICKUP").is_some();
    // Or a reference named (hex, `0x...`): picked up 5 seconds after the log-in.
    let pick_ref = std::env::var("NVF_NETBOT_PICKUP").ok().and_then(|v| v.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()));
    let (mut drop_sent, mut made, mut took): (Option<f32>, Option<(u32, f32)>, bool) = (None, None, false);
    // When the first bot logged in: the drop waits for its stand-in to be made.
    let mut in_at: Option<f32> = None;
    while start.elapsed().as_secs_f32() < secs {
        let now = Instant::now();
        let t = start.elapsed().as_secs_f32();
        // The flood of handshakes, from the third second (the bots have joined by then): what
        // came back answered, then a new first message each.
        for sh in shakers.iter_mut().filter(|_| t >= 3.0) {
            let mut buf = [0u8; 1500];
            while let Ok((len, from)) = sh.sock.recv_from(&mut buf) {
                match sh.links.open(from, VERSION, &buf[..len], false, now) {
                    Opened::Reply(r) => {
                        let _ = sh.sock.send_to(&r, from);
                    }
                    Opened::Ready(_) => answered += 1,
                    _ => {}
                }
            }
            sh.links.forget(server[0]);
            let _ = sh.sock.send_to(&sh.links.hello(server[0], VERSION), server[0]);
            shakes += 1;
        }
        for (i, (s, home, events, login)) in bots.iter_mut().enumerate() {
            let a = std::f32::consts::TAU * (t / LAP_SECS + i as f32 / n.max(1) as f32);
            let r = if i == 0 && stash_file.is_some() { 0.0 } else { LAP_RADIUS };
            let feet = [home[0] + r * a.cos(), home[1] + r * a.sin(), home[2]];
            s.set_state(PlayerState::at(Place::Exterior(MOJAVE), feet, a + std::f32::consts::FRAC_PI_2));
            if chat_every.is_some_and(|e| t - said >= e) && s.id().is_some() {
                s.send_reliable(None, repl::pack_chat(&Chat::Say { channel: chat_channel::GLOBAL, text: format!("NetBot{} says hello", i + 1) }));
            }
            for _ in 0..flood {
                first_step = first_step.wrapping_add(1);
                s.send_inputs(first_step, &[InputFrame::default()]);
            }
            if *login == Login::Ask && s.id().is_some() {
                *login = Login::Registering;
                s.send_reliable(None, repl::pack_account(&Account::Register { name: format!("NetBot{}", i + 1), password: password.clone() }));
            }
            if i == 0 && *login == Login::In {
                let since = t - *in_at.get_or_insert(t);
                // Each sent twice under one number (§26.46): the copy is answered as the
                // first and not made again.
                if let Some(n) = drop_caps.filter(|_| drop_sent.is_none() && since >= 5.0) {
                    serial += 1;
                    let m = Loose::Dropped { serial, local: 0xFF80_0001, base: 0x0000_000F, count: n, cell: MOJAVE, pos: feet, rot: [0.0; 3], mods: 0, condition: None };
                    s.send_reliable(None, repl::pack_loose(&m));
                    s.send_reliable(None, repl::pack_loose(&m));
                    println!("netbot 1: dropped {n} caps at ({:.0}, {:.0}, {:.0}), sent twice as #{serial}", feet[0], feet[1], feet[2]);
                    drop_sent = Some(t);
                }
                if let Some(r) = pick_ref.filter(|_| !took && since >= 5.0) {
                    serial += 1;
                    let m = repl::pack_loose(&Loose::Took { serial, reference: r });
                    s.send_reliable(None, m.clone());
                    s.send_reliable(None, m);
                    println!("netbot 1: picked up {r:#010X}, sent twice as #{serial}");
                    took = true;
                }
                if let Some((host, at)) = made.filter(|_| pick_up && !took && t >= made.map_or(0.0, |m| m.1) + 4.0) {
                    serial += 1;
                    let m = repl::pack_loose(&Loose::Took { serial, reference: host });
                    s.send_reliable(None, m.clone());
                    s.send_reliable(None, m);
                    println!("netbot 1: picked up {host:#010X} (made {:.1} s ago), sent twice as #{serial}", t - at);
                    took = true;
                }
                if let (None, Some(f)) = (stash, stash_file.as_deref()) {
                    stash = std::fs::read_to_string(f).ok().and_then(|t| u32::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok());
                    step_at = t;
                }
                if let Some(c) = stash.filter(|_| step < STASH_STEPS.len() && t >= step_at) {
                    serial += 1;
                    // A step sent more than once is one command (one number) heard again.
                    let (m, times) = match STASH_STEPS[step] {
                        None => (Stash::Open { container: c }, 1),
                        Some((true, item, count, k)) => (Stash::Put { serial, container: c, item, count }, k),
                        Some((false, item, count, k)) => (Stash::Take { serial, container: c, item, count }, k),
                    };
                    for _ in 0..times {
                        s.send_reliable(None, repl::pack_stash(&m));
                    }
                    println!("netbot 1: stash step {step}: {m:?} x{times}");
                    (step, step_at) = (step + 1, t + 2.0);
                }
            }
            s.tick(now);
            for e in s.take_events() {
                *events += 1;
                match e {
                    Event::Welcomed(id) => {
                        joined += 1;
                        println!("netbot {}: welcomed as player {id} at ({:.0}, {:.0})", i + 1, home[0], home[1]);
                        if *login != Login::Off {
                            *login = Login::Ask;
                        }
                    }
                    Event::Reliable { item, .. } => {
                        if let Some(Account::Answer { name, why }) = repl::unpack_account(&item) {
                            match (*login, name.is_empty()) {
                                (_, false) => {
                                    *login = Login::In;
                                    println!("netbot {}: logged in as {name}", i + 1);
                                    // Its kept character, if any.
                                    s.send_progress(Progress::CharacterPart { to: 0, serial: 0, index: 0, total: 0, bytes: Vec::new() });
                                }
                                // The name is taken (an earlier run's): log in to it.
                                (Login::Registering, true) => {
                                    *login = Login::LoggingIn;
                                    s.send_reliable(None, repl::pack_account(&Account::LogIn { name: format!("NetBot{}", i + 1), password: password.clone() }));
                                }
                                (_, true) => println!("netbot {}: not logged in: {why}", i + 1),
                            }
                        } else if let Some(l @ (Loose::Made { .. } | Loose::Refused { .. })) = repl::unpack_loose(&item).filter(|_| i == 0 && drop_sent.is_some()) {
                            println!("netbot 1: loose heard {l:?}");
                            if let Loose::Made { host, .. } = l {
                                made = Some((host, t));
                            }
                        } else if let Some(m @ (Stash::View { .. } | Stash::Refused { .. })) = repl::unpack_stash(&item).filter(|_| stash.is_some()) {
                            println!("netbot {}: stash heard {m:?}", i + 1);
                        } else if let Some(Account::SheetAnswer { why }) = repl::unpack_account(&item) {
                            println!("netbot {}: its character's sheet was refused: {why}", i + 1);
                        }
                    }
                    // None kept: one made from the sheet.
                    Event::Progress { what: Progress::CharacterPart { total: 0, .. }, .. } => {
                        let sheet = SHEET.replace("{}", &(i + 1).to_string());
                        let parts = nvf_net::parts::pack(sheet.as_bytes());
                        let total = parts.len() as u16;
                        for (k, bytes) in parts.into_iter().enumerate() {
                            s.send_reliable(None, repl::pack_account(&Account::SheetPart { serial: 1, index: k as u16, total, bytes }));
                        }
                    }
                    Event::Refused => {
                        refused += 1;
                        println!("netbot {}: refused (the server is full)", i + 1);
                    }
                    Event::HostGone => println!("netbot {}: the server is gone", i + 1),
                    _ => {}
                }
            }
        }
        if chat_every.is_some_and(|e| t - said >= e) {
            said = t;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let traffic: Vec<(u64, u64)> = bots.iter().map(|(s, ..)| s.traffic().iter().fold((0, 0), |(a, b), t| (a + t.sent, b + t.heard))).collect();
    let k = traffic.len().max(1) as u64;
    let (sent, heard) = traffic.iter().fold((0, 0), |(a, b), t| (a + t.0, b + t.1));
    let events = bots.iter().map(|b| b.2).sum::<usize>() / bots.len().max(1);
    println!("netbot: {joined} of {n} joined, {refused} refused; per bot over {secs:.0} s: {} KB sent, {} KB heard, {events} events", sent / k / 1024, heard / k / 1024);
    if !shakers.is_empty() {
        println!("netbot: {} sockets started {shakes} handshakes, {answered} answered", shakers.len());
    }
}
