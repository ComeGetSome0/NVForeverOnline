//! The bot's own status line (presence) through Discord's gateway (docs/design/online-server.md
//! §26.171): a WebSocket kept open on a thread of its own, the status the main loop asks for
//! set at the log-in (identify) and again whenever it changes.
//!
//! What the gateway asks of a bot, as Discord's developer documentation describes it
//! [documented: discord.com/developers/docs/events/gateway]: after its Hello (op 10, with
//! the heartbeat interval) the bot identifies (op 2: token, intents, presence), sends a
//! heartbeat (op 1, the last sequence number) every interval and expects its ack (op 11); a
//! presence is changed with op 3. Op 7 (reconnect) and op 9 (invalid session) ask for a new
//! connection. No intents are asked for: the bot hears no events, it only shows a status.
//! Each connection identifies anew (no resume), at most once in [`LEAST_GAP`].

use serde_json::{json, Value};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

/// The gateway, version 10, JSON with no compression.
const GATEWAY: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
/// Test aid: another gateway (`ws://127.0.0.1:<port>`, a stand-in), as the tests run one.
const GATEWAY_ENV: &str = "NVF_DISCORD_GATEWAY";
/// How long a read waits before the loop looks at the heartbeat and the wanted status.
const TICK: Duration = Duration::from_millis(500);
/// The least time between two connections.
const LEAST_GAP: Duration = Duration::from_secs(5);
/// The longest wait after failures in a row.
const MOST_GAP: Duration = Duration::from_secs(300);

/// How the status text is shown (settings `activity`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    /// Only the text, as a person's custom status.
    Custom,
    /// "Playing <text>".
    Playing,
    /// "Watching <text>".
    Watching,
}

impl Activity {
    /// `custom` (default), `playing`, `watching`.
    pub fn named(word: &str) -> Result<Activity, String> {
        match word.trim().to_ascii_lowercase().as_str() {
            "" | "custom" => Ok(Activity::Custom),
            "playing" => Ok(Activity::Playing),
            "watching" => Ok(Activity::Watching),
            other => Err(format!("`activity` is custom, playing or watching, not {other:?}")),
        }
    }
}

/// The status the bot should show.
#[derive(Clone, Debug, PartialEq)]
pub struct Presence {
    pub text: String,
    /// Green dot when true; "do not disturb" (red) when the server does not answer.
    pub up: bool,
}

/// The gateway's `presence` object for `p`.
pub fn presence_json(p: &Presence, activity: Activity) -> Value {
    let text: String = p.text.chars().take(128).collect();
    let act = match activity {
        Activity::Custom => json!({ "name": "Custom Status", "type": 4, "state": text }),
        Activity::Playing => json!({ "name": text, "type": 0 }),
        Activity::Watching => json!({ "name": text, "type": 3 }),
    };
    json!({ "since": null, "activities": [act], "status": if p.up { "online" } else { "dnd" }, "afk": false })
}

/// The identify payload (op 2).
pub fn identify(token: &str, p: &Presence, activity: Activity) -> Value {
    json!({
        "op": 2,
        "d": {
            "token": token,
            "intents": 0,
            "properties": { "os": std::env::consts::OS, "browser": "nvf-discord", "device": "nvf-discord" },
            "presence": presence_json(p, activity),
        }
    })
}

/// How a connection ended.
#[derive(Debug, PartialEq)]
enum End {
    /// Connect again.
    Again(String),
    /// Connecting again would fail the same way (a wrong token): wait long.
    Fatal(String),
}

/// A close code that a new connection cannot help [documented: the gateway's close codes].
fn fatal_close(code: u16) -> Option<&'static str> {
    match code {
        4004 => Some("the token is wrong (Discord Developer Portal → the app → Bot → Reset Token)"),
        4010..=4012 => Some("Discord refused the bot's log-in settings"),
        4013 | 4014 => Some("Discord refused the bot's intents"),
        _ => None,
    }
}

/// Start the gateway thread: it keeps the bot logged in and shows what `wanted` holds.
pub fn start(token: String, activity: Activity, wanted: Arc<Mutex<Presence>>) {
    let spawned = std::thread::Builder::new().name("discord-gateway".into()).spawn(move || {
        let mut gap = LEAST_GAP;
        loop {
            let began = Instant::now();
            let url = std::env::var(GATEWAY_ENV).ok().filter(|u| !u.is_empty()).unwrap_or_else(|| GATEWAY.into());
            let end = session(&url, &token, activity, &wanted);
            match &end {
                End::Again(why) => eprintln!("nvf-discord: gateway: {why}; connecting again"),
                End::Fatal(why) => eprintln!("nvf-discord: gateway: {why}"),
            }
            let wait = wait_after(&end, began.elapsed(), gap);
            std::thread::sleep(wait);
            gap = (wait * 2).min(MOST_GAP);
        }
    });
    if let Err(e) = spawned {
        eprintln!("nvf-discord: gateway: no thread ({e})");
    }
}

/// How long to wait after a connection that ended as `end` after `lasted`, `gap` being the
/// wait its failures had grown to: one that lasted a while starts the waits over, also
/// from the longest one.
fn wait_after(end: &End, lasted: Duration, gap: Duration) -> Duration {
    match end {
        End::Fatal(_) => MOST_GAP,
        End::Again(_) if lasted > Duration::from_secs(120) => LEAST_GAP,
        End::Again(_) => gap,
    }
}

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

fn send(ws: &mut Ws, v: &Value) -> Result<(), End> {
    ws.send(Message::text(v.to_string())).map_err(|e| End::Again(format!("send: {e}")))
}

/// Reads one message, or `None` when nothing came within [`TICK`].
fn read(ws: &mut Ws) -> Result<Option<Value>, End> {
    match ws.read() {
        Ok(Message::Text(t)) => Ok(serde_json::from_str(t.as_str()).ok()),
        Ok(Message::Close(c)) => {
            let code = c.as_ref().map_or(0, |c| u16::from(c.code));
            let reason = c.as_ref().map(|c| c.reason.to_string()).unwrap_or_default();
            Err(match fatal_close(code) {
                Some(why) => End::Fatal(format!("closed {code} {reason}: {why}")),
                None => End::Again(format!("closed {code} {reason}")),
            })
        }
        Ok(_) => Ok(None),
        Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => Ok(None),
        Err(e) => Err(End::Again(format!("read: {e}"))),
    }
}

/// A heartbeat's first wait is a part of the interval, as the gateway asks (jitter), taken
/// from the clock rather than a random crate.
fn jitter(interval: Duration) -> Duration {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos());
    interval.mul_f64(f64::from(nanos % 1000) / 1000.0)
}

/// One connection, until it ends.
fn session(url: &str, token: &str, activity: Activity, wanted: &Mutex<Presence>) -> End {
    let mut ws = match tungstenite::connect(url) {
        Ok((ws, _)) => ws,
        Err(e) => return End::Again(format!("connect: {e}")),
    };
    let timeout = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(Some(TICK)),
        MaybeTlsStream::NativeTls(s) => s.get_ref().set_read_timeout(Some(TICK)),
        _ => Ok(()),
    };
    if let Err(e) = timeout {
        return End::Again(format!("read timeout: {e}"));
    }
    match run(&mut ws, token, activity, wanted) {
        Ok(()) => End::Again("ended".into()),
        Err(end) => {
            let _ = ws.close(None);
            end
        }
    }
}

fn run(ws: &mut Ws, token: &str, activity: Activity, wanted: &Mutex<Presence>) -> Result<(), End> {
    // Hello first.
    let hello_by = Instant::now() + Duration::from_secs(20);
    let interval = loop {
        if Instant::now() > hello_by {
            return Err(End::Again("no hello".into()));
        }
        if let Some(v) = read(ws)? {
            if v["op"] == 10 {
                break Duration::from_millis(v["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250).max(1000));
            }
        }
    };
    let mut shown = wanted.lock().map(|p| p.clone()).map_err(|_| End::Fatal("state lost".into()))?;
    send(ws, &identify(token, &shown, activity))?;
    let mut seq: Option<u64> = None;
    let mut beat_at = Instant::now() + jitter(interval);
    let mut acked = true;
    let mut ready = false;
    loop {
        if Instant::now() >= beat_at {
            if !acked {
                return Err(End::Again("no heartbeat ack".into()));
            }
            send(ws, &json!({ "op": 1, "d": seq }))?;
            acked = false;
            beat_at = Instant::now() + interval;
        }
        if ready {
            let now = wanted.lock().map(|p| p.clone()).map_err(|_| End::Fatal("state lost".into()))?;
            if now != shown {
                send(ws, &json!({ "op": 3, "d": presence_json(&now, activity) }))?;
                shown = now;
            }
        }
        let Some(v) = read(ws)? else { continue };
        if let Some(s) = v["s"].as_u64() {
            seq = Some(s);
        }
        match v["op"].as_u64() {
            Some(0) if v["t"] == "READY" => {
                ready = true;
                let name = v["d"]["user"]["username"].as_str().unwrap_or("?");
                println!("nvf-discord: gateway: logged in as {name}; its status: {}", shown.text);
            }
            Some(1) => {
                send(ws, &json!({ "op": 1, "d": seq }))?;
            }
            Some(7) => return Err(End::Again("Discord asks to reconnect".into())),
            Some(9) => return Err(End::Again("invalid session".into())),
            Some(11) => acked = true,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_presence_is_the_text_in_the_activity_asked_for() {
        let p = Presence { text: "🟢 Online: 3/40".into(), up: true };
        let v = presence_json(&p, Activity::Custom);
        assert_eq!(v["activities"][0], json!({ "name": "Custom Status", "type": 4, "state": "🟢 Online: 3/40" }));
        assert_eq!(v["status"], "online");
        let v = presence_json(&Presence { up: false, ..p.clone() }, Activity::Playing);
        assert_eq!(v["activities"][0], json!({ "name": "🟢 Online: 3/40", "type": 0 }));
        assert_eq!(v["status"], "dnd");
        assert_eq!(presence_json(&p, Activity::Watching)["activities"][0]["type"], 3);
        let id = identify("T", &p, Activity::Custom);
        assert_eq!((id["op"].as_u64(), id["d"]["token"].as_str(), id["d"]["intents"].as_u64()), (Some(2), Some("T"), Some(0)));
        assert_eq!(Activity::named(""), Ok(Activity::Custom));
        assert!(Activity::named("streaming").is_err());
    }

    /// A stand-in gateway: the bot identifies with its status, beats, changes its status
    /// when asked, and connects again on op 7.
    #[test]
    fn a_session_identifies_beats_and_updates() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let url = format!("ws://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let wanted = Arc::new(Mutex::new(Presence { text: "🟢 Online: 1/40".into(), up: true }));
        let w = wanted.clone();
        let bot = std::thread::spawn(move || session(&url, "T", Activity::Custom, &w));
        let (tcp, _) = listener.accept().unwrap();
        let mut ws = tungstenite::accept(tcp).unwrap();
        let next = |ws: &mut WebSocket<TcpStream>| -> Value { serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap() };
        ws.send(Message::text(json!({ "op": 10, "d": { "heartbeat_interval": 1000 } }).to_string())).unwrap();
        let id = next(&mut ws);
        assert_eq!(id["op"], 2);
        assert_eq!(id["d"]["presence"]["activities"][0]["state"], "🟢 Online: 1/40");
        // The first heartbeat comes within the interval, with no sequence yet.
        let beat = next(&mut ws);
        assert_eq!(beat, json!({ "op": 1, "d": null }));
        ws.send(Message::text(json!({ "op": 11 }).to_string())).unwrap();
        ws.send(Message::text(json!({ "op": 0, "t": "READY", "s": 1, "d": { "user": { "username": "bot" } } }).to_string())).unwrap();
        *wanted.lock().unwrap() = Presence { text: "🔴 offline".into(), up: false };
        let update = loop {
            let v = next(&mut ws);
            match v["op"].as_u64() {
                Some(1) => {
                    assert_eq!(v["d"], 1);
                    ws.send(Message::text(json!({ "op": 11 }).to_string())).unwrap();
                }
                _ => break v,
            }
        };
        assert_eq!(update["op"], 3);
        assert_eq!((update["d"]["status"].as_str(), update["d"]["activities"][0]["state"].as_str()), (Some("dnd"), Some("🔴 offline")));
        ws.send(Message::text(json!({ "op": 7 }).to_string())).unwrap();
        assert!(matches!(bot.join().unwrap(), End::Again(why) if why.contains("reconnect")));
    }

    #[test]
    fn a_wrong_token_is_not_tried_again_soon() {
        assert!(fatal_close(4004).is_some());
        assert!(fatal_close(4000).is_none() && fatal_close(1000).is_none());
        assert!(jitter(Duration::from_secs(40)) < Duration::from_secs(40));
    }

    /// After an outage the waits grew to the longest; a link that then lasted starts them over.
    #[test]
    fn a_link_that_lasted_starts_the_waits_over() {
        let again = End::Again("op 7".into());
        assert_eq!(wait_after(&again, Duration::from_secs(3600), MOST_GAP), LEAST_GAP);
        assert_eq!(wait_after(&again, Duration::from_secs(1), MOST_GAP), MOST_GAP);
        assert_eq!(wait_after(&End::Fatal("4004".into()), Duration::from_secs(1), LEAST_GAP), MOST_GAP);
    }
}
