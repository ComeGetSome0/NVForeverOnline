//! The online server's light load-test bots (docs/design/online-server.md P4): many
//! players on the wire, without a game each. A headless game as a bot takes 2 GB or more
//! (`tools/stress/bots.py`); these take kilobytes, so 50 or 150 run on one machine.
//!
//! Each bot joins the server as a player of its own (its own socket and token), is given
//! a spot on a grid round Goodsprings in the Mojave (worldspace `0x000DA726`), and walks a
//! circle there, sending its state as a game does ([`nvf_coop::net::SEND_HZ`]). The server
//! makes each one its stand-in actor and loads and simulates the cells round it, as for a
//! real player; it is not logged in to an account (the server keeps no character for it).
//!
//! Usage: `netbot <server address> <bots> <seconds> [spacing]`: `spacing` (game units,
//! 16384 by default: four cells) between the grid's spots. Prints when each bot is
//! welcomed or refused, and at the end how many joined, the bytes each sent and heard on
//! average, and the events each heard.
//!
//! Test aids, for the server's checks (docs/design/online-server.md §26.1, the smoke
//! scenarios `online-*`): `NVF_NETBOT_CHAT=<seconds>` says a chat line that often (a bot
//! logs in to no account, so the server's gate drops it); `NVF_NETBOT_FLOOD=<n>` sends
//! `n` movement steps a round (20 rounds a second), past the gate's rate.

use nvf_coop::net::{new_token, Event, InputFrame, Place, PlayerState, Session, DEFAULT_PORT};
use nvf_coop::repl::{self, chat_channel, Chat};
use std::net::{SocketAddr, ToSocketAddrs};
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
    let mut bots: Vec<(Session, [f32; 3], usize)> = Vec::new();
    for i in 0..n {
        match Session::join(&server, &format!("NetBot{}", i + 1), new_token()) {
            Ok(s) => bots.push((s, spot(i, n, spacing), 0)),
            Err(e) => eprintln!("netbot {}: cannot open a socket: {e}", i + 1),
        }
    }
    let aid = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| *v > 0.0);
    let (chat_every, flood) = (aid("NVF_NETBOT_CHAT"), aid("NVF_NETBOT_FLOOD").map_or(0, |n| n as u32));
    let mut said = 0.0f32;
    let mut first_step = 0u32;
    let start = Instant::now();
    let (mut joined, mut refused) = (0, 0);
    while start.elapsed().as_secs_f32() < secs {
        let now = Instant::now();
        let t = start.elapsed().as_secs_f32();
        for (i, (s, home, events)) in bots.iter_mut().enumerate() {
            let a = std::f32::consts::TAU * (t / LAP_SECS + i as f32 / n.max(1) as f32);
            let feet = [home[0] + LAP_RADIUS * a.cos(), home[1] + LAP_RADIUS * a.sin(), home[2]];
            s.set_state(PlayerState::at(Place::Exterior(MOJAVE), feet, a + std::f32::consts::FRAC_PI_2));
            if chat_every.is_some_and(|e| t - said >= e) && s.id().is_some() {
                s.send_reliable(None, repl::pack_chat(&Chat::Say { channel: chat_channel::GLOBAL, text: format!("NetBot{} says hello", i + 1) }));
            }
            for _ in 0..flood {
                first_step = first_step.wrapping_add(1);
                s.send_inputs(first_step, &[InputFrame::default()]);
            }
            s.tick(now);
            for e in s.take_events() {
                *events += 1;
                match e {
                    Event::Welcomed(id) => {
                        joined += 1;
                        println!("netbot {}: welcomed as player {id} at ({:.0}, {:.0})", i + 1, home[0], home[1]);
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
}
