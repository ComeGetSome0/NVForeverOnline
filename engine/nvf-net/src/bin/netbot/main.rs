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
//! **An action script** (`--script <file>` or `NVF_NETBOT_SCRIPT=<file>`, online-server.md
//! §26.49; the steps: [`script`]): each bot named in it plays its steps once logged in, with
//! a player's game's own messages (equip, use, drop, pick up, containers, steal, hits, a
//! death and a respawn, chat, barter, crafting, stakes, a walk), and prints one line a step:
//! the server's answer and its state after. A scripted bot stands where it is put (or
//! walks where told) instead of walking its circle. `NVF_NETBOT_NAME=<name>` names the bots
//! `<name>1`, `<name>2`... (`NetBot` by default; the server lets its own `NetBot`s be in its
//! hit and place checks, so a bot that should be judged as a player takes another name).
//! `NVF_NETBOT_SPOTS=<x>,<y>,<z>;<x>,<y>,<z>;...` (online-server.md §26.72; a spot in
//! the Mojave, or `w<worldspace hex>:<x>,<y>,<z>` in another worldspace, or
//! `i<interior cell hex>:<x>,<y>,<z>` in an interior):
//! the bots stand at these spots in turn instead of the grid round Goodsprings, bot `i` at
//! spot `i` mod their count, those sharing a spot on a ring round it ([`spot_in`]), so a
//! load test fills several busy places of the map at once.
//! `NVF_NETBOT_LANG=<id>`: the language its log-in says (`en` by default).
//! `NVF_NETBOT_SILENT=<at>:<for>`: the first bot sends and reads nothing from second `at`
//! for `for` seconds, then goes on with the same socket and token (a dropout it rides out,
//! online-server.md §26.50); every bot prints when its stream with the server starts again
//! or stops while heard.
//! `NVF_NETBOT_NOISE=loss=5,dup=2,delay=80,jitter=60,rate=20,seed=1` (percents,
//! milliseconds, KB a second; online-server.md §26.52): every bot's packets, both ways,
//! are lost, doubled, held back and reordered so, and what comes in is squeezed through a
//! pipe of that rate (a slow client), each bot with a seed of its own; the end line says
//! what the noise did.
//! The older aids are short scripts for the first bot ([`script::shortcuts`]):
//! `NVF_NETBOT_STASH=<file>`: once the file names a container reference (hex), it works that
//! container as a player's menu would (open, put and take caps and Stimpaks, a take of more
//! than is there, a take sent twice under one number; online-server.md §26.44, §26.46).
//! `NVF_NETBOT_DROP=<n>`: 5 seconds after it logged in, it drops `n` caps at its feet, sent
//! twice under one number; with `NVF_NETBOT_PICKUP=1` it picks the dropped reference up
//! again 4 seconds after the server made it, or with `NVF_NETBOT_PICKUP=0x<reference>`
//! that reference (the loose items the server keeps, §26.45).

mod script;

use nvf_net::net::{new_token, Event, InputFrame, Noise, PipeCounts, Place, PlayerState, Progress, Session, DEFAULT_PORT, VERSION};
use nvf_net::repl::{self, chat_channel, Account, Chat};
use nvf_net::secure::{Identity, Links, Opened};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

/// The Mojave's worldspace and a spot in Goodsprings to build the grid round
/// [observed: a player standing in Goodsprings, the online test of 2026-11-29].
const MOJAVE: u32 = script::MOJAVE;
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

/// `NVF_NETBOT_SPOTS`' spots, `[w<hex>:|i<hex>:]x,y,z` each, `;` between them.
fn parse_spots(v: &str) -> Result<Vec<(Place, [f32; 3])>, String> {
    v.split(';')
        .filter(|s| !s.trim().is_empty())
        .map(|s| {
            let bad = || format!("{s:?}: [w<worldspace hex>:|i<cell hex>:]<x>,<y>,<z>");
            let (place, xyz) = match s.trim().split_once(':') {
                Some((p, xyz)) => {
                    let id = |h: &str| u32::from_str_radix(h.trim_start_matches("0x"), 16).map_err(|_| bad());
                    match p.split_at_checked(1) {
                        Some(("w", h)) => (Place::Exterior(id(h)?), xyz),
                        Some(("i", h)) => (Place::Interior(id(h)?), xyz),
                        _ => return Err(bad()),
                    }
                }
                None => (Place::Exterior(MOJAVE), s),
            };
            match xyz.split(',').map(|x| x.trim().parse::<f32>()).collect::<Result<Vec<_>, _>>() {
                Ok(p) if p.len() == 3 && p.iter().all(|x| x.is_finite()) => Ok((place, [p[0], p[1], p[2]])),
                _ => Err(bad()),
            }
        })
        .collect()
}

/// Bot `i`'s spot among `spots`: spot `i` mod their count; the `k`th bot there stands on a
/// ring round it, 200 units out, eight to a ring and each ring 200 units further.
fn spot_in(i: usize, spots: &[(Place, [f32; 3])]) -> (Place, [f32; 3]) {
    let (place, [x, y, z]) = spots[i % spots.len()];
    let k = i / spots.len();
    if k == 0 {
        return (place, [x, y, z]);
    }
    let (ring, at) = ((k - 1) / 8 + 1, (k - 1) % 8);
    let a = at as f32 * std::f32::consts::TAU / 8.0 + ring as f32 * 0.4;
    (place, [x + a.cos() * 200.0 * ring as f32, y + a.sin() * 200.0 * ring as f32, z])
}

/// A bot's character's sheet (`fnv_game::chargen::Sheet` as JSON; `{}` is the bot's
/// number): the attributes add up to 40, three taggable skills (Medicine, Guns, Speech:
/// actor values 37, 41, 43), no traits, the default look.
const SHEET: &str = r#"{"look":null,"name":"NetBot {}","special":[6,6,6,6,6,5,5],"tags":[37,41,43],"traits":[]}"#;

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
    let mut args: Vec<String> = std::env::args().collect();
    let mut script_file = std::env::var("NVF_NETBOT_SCRIPT").ok().filter(|f| !f.trim().is_empty());
    if let Some(k) = args.iter().position(|a| a == "--script") {
        script_file = args.get(k + 1).cloned();
        args.drain(k..(k + 2).min(args.len()));
    }
    if args.len() < 4 {
        eprintln!("usage: netbot <server address> <bots> <seconds> [spacing] [--script <file>]");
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
    // The language its log-in says (the server's pages are written in it; online-server.md §26.59).
    let lang = std::env::var("NVF_NETBOT_LANG").ok().filter(|l| !l.trim().is_empty()).unwrap_or_else(|| "en".to_string());
    let prefix = std::env::var("NVF_NETBOT_NAME").ok().filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "NetBot".to_string());
    let noise = match std::env::var("NVF_NETBOT_NOISE").ok().filter(|v| !v.trim().is_empty()).map(|v| Noise::parse(&v)) {
        Some(Ok(n)) => {
            println!("netbot: noise on every bot's packets: {n:?}");
            Some(n)
        }
        Some(Err(e)) => {
            eprintln!("netbot: NVF_NETBOT_NOISE: {e}");
            std::process::exit(2);
        }
        None => None,
    };
    let spots = match std::env::var("NVF_NETBOT_SPOTS").ok().filter(|v| !v.trim().is_empty()).map(|v| parse_spots(&v)) {
        Some(Ok(s)) if !s.is_empty() => {
            println!("netbot: {} bots at {} spots", n, s.len());
            s
        }
        Some(Ok(_)) => Vec::new(),
        Some(Err(e)) => {
            eprintln!("netbot: NVF_NETBOT_SPOTS: {e}");
            std::process::exit(2);
        }
        None => Vec::new(),
    };
    let mut bots: Vec<(Session, [f32; 3], usize, Login)> = Vec::new();
    // Each bot's place: the Mojave, or its spot's (`NVF_NETBOT_SPOTS`).
    let mut places: Vec<Place> = Vec::new();
    for i in 0..n {
        match Session::join(&server, &format!("{prefix}{}", i + 1), new_token()) {
            Ok(mut s) => {
                if let Some(z) = noise {
                    s.set_noise(Noise { seed: z.seed.wrapping_add(i as u64 * 7919), ..z });
                }
                let (place, home) = if spots.is_empty() { (Place::Exterior(MOJAVE), spot(i, n, spacing)) } else { spot_in(i, &spots) };
                places.push(place);
                bots.push((s, home, 0, if i < no_account { Login::Off } else { Login::Ask }))
            }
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
    // The scripts: a file's, or the older aids' (`script::shortcuts`).
    let text = match script_file.as_deref() {
        Some(f) => match std::fs::read_to_string(f) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("netbot: cannot read the script {f}: {e}");
                std::process::exit(2);
            }
        },
        None => {
            let pick = std::env::var("NVF_NETBOT_PICKUP").ok();
            let pick_ref = pick.as_deref().and_then(|v| v.strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()));
            let pick_up = pick_ref.is_none() && aid("NVF_NETBOT_PICKUP").is_some();
            script::shortcuts(std::env::var("NVF_NETBOT_STASH").ok().as_deref(), aid("NVF_NETBOT_DROP").map(|n| n as i32), pick_up, pick_ref)
        }
    };
    let mut runners: Vec<Option<script::Runner>> = match script::parse(&text) {
        Ok(mut by_bot) => (0..bots.len()).map(|i| by_bot.remove(&i).map(|steps| script::Runner::new(i, steps, bots[i].1))).collect(),
        Err(e) => {
            eprintln!("netbot: the script does not read: {e}");
            std::process::exit(2);
        }
    };
    let scripted = runners.iter().any(Option::is_some);
    let mut all_done: Option<f32> = None;
    let mut last = 0.0f32;
    // A bot that is not one of the server's own NetBots logs in as a player's game does: once
    // it has told the server its plugins (the server's own list, as a game that loads the
    // same plugins says it; nvforever `online::plugins`).
    let own_bots = prefix == "NetBot";
    let mut manifests: Vec<nvf_net::parts::Reassembly> = (0..bots.len()).map(|_| Default::default()).collect();
    let mut told: Vec<bool> = vec![own_bots; bots.len()];
    let silent: Option<(f32, f32)> = std::env::var("NVF_NETBOT_SILENT").ok().and_then(|v| {
        let (a, b) = v.split_once(':')?;
        Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
    });
    let mut was_silent = false;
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
        let dt = t - last;
        last = t;
        for (i, (s, home, events, login)) in bots.iter_mut().enumerate() {
            if i == 0 {
                let quiet = silent.is_some_and(|(at, len)| t >= at && t < at + len);
                if quiet != was_silent {
                    println!("netbot 1: {} at {t:.1} s", if quiet { "goes silent" } else { "speaks again" });
                    was_silent = quiet;
                }
                if quiet {
                    continue;
                }
            }
            let runner = runners[i].as_mut();
            match runner {
                Some(r) => {
                    if *login == Login::In {
                        r.logged_in(s, t);
                    }
                    r.tick(s, t, dt);
                    // Nowhere before the server put it somewhere (as a game loading in).
                    if r.placed {
                        s.set_state(r.state());
                    }
                }
                None => {
                    let a = std::f32::consts::TAU * (t / LAP_SECS + i as f32 / n.max(1) as f32);
                    let feet = [home[0] + LAP_RADIUS * a.cos(), home[1] + LAP_RADIUS * a.sin(), home[2]];
                    s.set_state(PlayerState::at(places[i], feet, a + std::f32::consts::FRAC_PI_2));
                }
            }
            if chat_every.is_some_and(|e| t - said >= e) && s.id().is_some() {
                s.send_reliable(None, repl::pack_chat(&Chat::Say { channel: chat_channel::GLOBAL, text: format!("{prefix}{} says hello", i + 1) }));
            }
            for _ in 0..flood {
                first_step = first_step.wrapping_add(1);
                s.send_inputs(first_step, &[InputFrame::default()]);
            }
            if *login == Login::Ask && s.id().is_some() && told[i] {
                *login = Login::Registering;
                s.send_reliable(None, repl::pack_account(&Account::Register { name: format!("{prefix}{}", i + 1), password: password.clone(), lang: lang.clone() }));
            }
            s.tick(now);
            for e in s.take_events() {
                *events += 1;
                if let Some(r) = runners[i].as_mut() {
                    r.hear(&e);
                }
                match e {
                    Event::RelReset { .. } => println!("netbot {}: the server's stream starts (again) at {t:.1} s", i + 1),
                    Event::Stalled { .. } => println!("netbot {}: the stream with the server stopped while heard at {t:.1} s: a new one asked", i + 1),
                    Event::HostLost => println!("netbot {}: the server is lost at {t:.1} s", i + 1),
                    Event::HostBack => println!("netbot {}: the server is back at {t:.1} s", i + 1),
                    Event::Welcomed(id) => {
                        joined += 1;
                        println!("netbot {}: welcomed as player {id} at ({:.0}, {:.0})", i + 1, home[0], home[1]);
                        if *login != Login::Off {
                            *login = Login::Ask;
                        }
                        // A server started again asks for its plugins again, as of a game.
                        told[i] = own_bots;
                        manifests[i] = Default::default();
                    }
                    Event::Reliable { item, .. } => {
                        if let Some(Account::ManifestPart { serial, index, total, bytes }) = repl::unpack_account(&item).filter(|_| !told[i]) {
                            if let Some(list) = manifests[i].take(0, serial, index, total, bytes).as_deref().and_then(game_report) {
                                let parts = nvf_net::parts::pack(list.as_bytes());
                                let total = parts.len() as u16;
                                for (k, bytes) in parts.into_iter().enumerate() {
                                    s.send_reliable(None, repl::pack_account(&Account::PluginsPart { serial: 1, index: k as u16, total, bytes }));
                                }
                                told[i] = true;
                                println!("netbot {}: told the server its plugins (the server's own list)", i + 1);
                            }
                        } else if let Some(Account::Answer { name, why }) = repl::unpack_account(&item) {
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
                                    s.send_reliable(None, repl::pack_account(&Account::LogIn { name: format!("{prefix}{}", i + 1), password: password.clone(), lang: lang.clone() }));
                                }
                                (_, true) => println!("netbot {}: not logged in: {why}", i + 1),
                            }
                        } else if let Some(Account::SheetAnswer { why }) = repl::unpack_account(&item) {
                            if why.is_empty() {
                                println!("netbot {}: its character's sheet was taken", i + 1);
                                // A scripted bot's game sends its new character, as a game does
                                // once its menus made it: a character with nothing on it
                                // (the server gives the starting kit), where the bot stands.
                                if let (Some(r), Some(id)) = (runners[i].as_ref(), s.id()) {
                                    let f = r.feet;
                                    let json = format!(r#"{{"slot":{id},"actor":{{"base":"0x00000007","cell":null,"pos":[{},{},{}],"rot":[0.0,0.0,0.0],"enabled":true,"deleted":false,"count":1,"open":false}},"character":{{}}}}"#, f[0], f[1], f[2]);
                                    let parts = nvf_net::parts::pack(json.as_bytes());
                                    let total = parts.len() as u16;
                                    for (k, bytes) in parts.into_iter().enumerate() {
                                        s.send_progress(Progress::CharacterPart { to: 0, serial: 1, index: k as u16, total, bytes });
                                    }
                                    println!("netbot {}: sent its new character to the server", i + 1);
                                }
                            } else {
                                println!("netbot {}: its character's sheet was refused: {why}", i + 1);
                            }
                        }
                    }
                    // None kept: one made from the sheet.
                    Event::Progress { what: Progress::CharacterPart { total: 0, .. }, .. } => {
                        let sheet = SHEET.replace("NetBot {}", &format!("{prefix} {}", i + 1));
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
        // Every script played: a few seconds more for the last answers, then the end.
        if scripted && runners.iter().flatten().all(script::Runner::finished) && t - *all_done.get_or_insert(t) > 4.0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    for r in runners.iter_mut().flatten() {
        r.end();
    }
    let traffic: Vec<(u64, u64)> = bots.iter().map(|(s, ..)| s.traffic().iter().fold((0, 0), |(a, b), t| (a + t.sent, b + t.heard))).collect();
    let k = traffic.len().max(1) as u64;
    let (sent, heard) = traffic.iter().fold((0, 0), |(a, b), t| (a + t.0, b + t.1));
    let events = bots.iter().map(|b| b.2).sum::<usize>() / bots.len().max(1);
    println!("netbot: {joined} of {n} joined, {refused} refused; per bot over {secs:.0} s: {} KB sent, {} KB heard, {events} events", sent / k / 1024, heard / k / 1024);
    if !shakers.is_empty() {
        println!("netbot: {} sockets started {shakes} handshakes, {answered} answered", shakers.len());
    }
    if noise.is_some() {
        let add = |a: PipeCounts, b: PipeCounts| PipeCounts { put: a.put + b.put, delivered: a.delivered + b.delivered, lost: a.lost + b.lost, doubled: a.doubled + b.doubled, squeezed: a.squeezed + b.squeezed };
        let (out, inn) = bots.iter().filter_map(|(s, ..)| s.noise_counts()).fold((PipeCounts::default(), PipeCounts::default()), |(o, i), (a, b)| (add(o, a), add(i, b)));
        println!("netbot: noise, out: {} packets, {} lost, {} doubled; in: {} packets, {} lost, {} doubled, {} dropped by the narrow pipe", out.put, out.lost, out.doubled, inn.put, inn.lost, inn.doubled, inn.squeezed);
    }
}

/// What a game loading the server's own plugins and archives reports of them (nvforever
/// `online::resources::Report`: `{"plugins":[...],"archives":[...]}`), from the server's
/// manifest's own lists.
fn game_report(manifest: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(manifest).ok()?;
    let plugins = json_array(s, "plugins")?;
    let archives = json_array(s, "archives").unwrap_or("[]");
    Some(format!("{{\"plugins\":{plugins},\"archives\":{archives}}}"))
}

/// The JSON array under `key` in `s` (the first one), as it is written.
fn json_array<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let at = s.find(&format!("\"{key}\""))? + key.len() + 2;
    let open = at + s[at..].find('[')?;
    let (mut depth, mut quoted, mut escaped) = (0i32, false, false);
    for (k, c) in s[open..].char_indices() {
        match c {
            _ if escaped => escaped = false,
            '\\' if quoted => escaped = true,
            '"' => quoted = !quoted,
            '[' | '{' if !quoted => depth += 1,
            ']' | '}' if !quoted => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[open..=open + k]);
                }
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_manifests_lists_are_the_games_report() {
        let m = br#"{"plugins":[{"name":"A [x].esm","size":3,"sha256":"ab"}],"share_max":0,"archives":[{"a":"b]"}]}"#;
        assert_eq!(super::game_report(m).unwrap(), r#"{"plugins":[{"name":"A [x].esm","size":3,"sha256":"ab"}],"archives":[{"a":"b]"}]}"#);
        assert_eq!(super::game_report(br#"{"plugins":[],"share_max":0}"#).unwrap(), r#"{"plugins":[],"archives":[]}"#);
    }
}
