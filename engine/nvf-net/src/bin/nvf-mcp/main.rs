//! The agent bridge's MCP adapter (docs/design/online-server.md §26.81): an MCP server on
//! stdin/stdout (JSON-RPC 2.0, one message a line) whose tools are the bridge's commands of
//! one or more NVForever games started with `--agent-bridge <port>`. An AI agent (Claude
//! Code, Claude Desktop, any MCP client) sees what each character sees and plays it the
//! player's own way; the game and, online, its server check every step.
//!
//! Usage: `nvf-mcp --client <name>=<host:port> [--client ...] [--token <token>]`. With one
//! client its name may be left out of every tool call; with several, `client` names the
//! game. The bridge listens on 127.0.0.1 only, so the adapter runs on the games' machine.
//! The connection to a game is made at its first tool call and made again after it breaks.
//!
//! Hand-written on serde_json alone [design]: the MCP's tool part is small (initialize,
//! tools/list, tools/call, ping), and the adapter needs no async runtime.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

const PROTOCOL: &str = "2025-06-18";
/// The bridge's longest step is `wait` (60 s); room above it.
const READ_TIMEOUT: Duration = Duration::from_secs(90);

struct Client {
    at: String,
    link: Option<(TcpStream, BufReader<TcpStream>)>,
    next_id: u64,
}

struct Adapter {
    clients: BTreeMap<String, Client>,
    token: Option<String>,
}

impl Adapter {
    /// Sends one command to a game and returns its result or its error.
    fn call(&mut self, client: Option<&str>, cmd: &str, args: Value) -> Result<Value, String> {
        let name = match client {
            Some(n) => n.to_string(),
            None if self.clients.len() == 1 => self.clients.keys().next().cloned().unwrap_or_default(),
            None => return Err(format!("client is needed: one of {}", self.clients.keys().cloned().collect::<Vec<_>>().join(", "))),
        };
        let token = self.token.clone();
        let c = self.clients.get_mut(&name).ok_or_else(|| format!("no client {name}"))?;
        if c.link.is_none() {
            let stream = TcpStream::connect(&c.at).map_err(|e| format!("{name} ({}): {e}: is the game running with --agent-bridge?", c.at))?;
            stream.set_read_timeout(Some(READ_TIMEOUT)).map_err(|e| e.to_string())?;
            let reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
            c.link = Some((stream, reader));
            match exchange(c, "hello", json!({ "token": token, "schema": 1 })) {
                Ok(Ok(_)) => {}
                Ok(Err(e)) | Err(Broken(e)) => {
                    c.link = None;
                    return Err(format!("{name}: hello: {e}"));
                }
            }
        }
        // A broken link is not tried again with the same command (it may have been done):
        // the next call connects anew.
        match exchange(c, cmd, args) {
            Ok(r) => r,
            Err(Broken(e)) => {
                c.link = None;
                Err(format!("{name}: {e} (the next call connects again)"))
            }
        }
    }
}

struct Broken(String);

/// One request and its answer on a client's link: `Err` when the link broke, else the
/// game's result or error.
fn exchange(c: &mut Client, cmd: &str, args: Value) -> Result<Result<Value, String>, Broken> {
    c.next_id += 1;
    let id = c.next_id;
    let Some((stream, reader)) = c.link.as_mut() else { return Err(Broken("not connected".into())) };
    let line = json!({ "id": id, "cmd": cmd, "args": args }).to_string();
    writeln!(stream, "{line}").map_err(|e| Broken(e.to_string()))?;
    let mut answer = String::new();
    match reader.read_line(&mut answer) {
        Ok(0) => return Err(Broken("the game closed the link".into())),
        Ok(_) => {}
        Err(e) => return Err(Broken(e.to_string())),
    }
    let v: Value = serde_json::from_str(&answer).map_err(|e| Broken(format!("not JSON: {e}")))?;
    Ok(if v.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(v.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(v.get("error").and_then(Value::as_str).unwrap_or("failed").to_string())
    })
}

/// A tool: its name (the bridge's command), what it does, and its arguments as
/// (name, JSON type, what), the required ones marked with a leading `!`.
type Tool = (&'static str, &'static str, &'static [(&'static str, &'static str, &'static str)]);

const TOOLS: &[Tool] = &[
    ("observe", "What the character sees: its state, place, health, what is near (references with names, the action E would do, distance, health), the crosshair's target, the open menu's rows, a script's menu (character creation: which one and what is chosen), the conversation's line and choices, messages, chat, other players, and the walk's progress. Call it after each step.", &[("radius", "number", "how far to list references, game units (default 2000)"), ("max", "integer", "most references listed (default 40)")]),
    ("inventory", "The character's items: names, counts, equipped, value.", &[]),
    ("look", "Turn to a compass heading (0 north, 90 east) and pitch (negative looks down).", &[("!heading_deg", "number", "compass heading, degrees"), ("pitch_deg", "number", "pitch, degrees"), ("smooth", "boolean", "turn as a person does, not at once")]),
    ("look_at", "Turn to face a reference (aims the crosshair at it); with hold_seconds the view follows it that long.", &[("!ref", "string", "reference FormID (hex) or Editor ID"), ("hold_seconds", "number", "keep the crosshair on it this long (0 lets go)")]),
    ("move", "Hold the movement keys for a while.", &[("forward", "number", "-1 back to 1 forward"), ("right", "number", "-1 left to 1 right"), ("walk", "boolean", "walk instead of run"), ("seconds", "number", "how long (default 1, at most 30)")]),
    ("stop", "Let go of movement, aim and fire, and stop a walk.", &[]),
    ("walk_to", "Walk to a reference or a point in this space over the navmesh. Answers at once; observe's task says when it arrived, or that a door is in the way (activate it) or it is stuck.", &[("ref", "string", "reference FormID (hex) or Editor ID"), ("x", "number", "point x"), ("y", "number", "point y"), ("z", "number", "point z"), ("within", "number", "close enough, game units (default 120)"), ("walk", "boolean", "walk instead of run"), ("doors", "boolean", "open the shut doors on the way")]),
    ("follow", "Keep by another player, at its pace, through doors too, until stop, move or walk_to.", &[("!player", "string", "the player's name"), ("back", "number", "this far behind it, game units (default 140)"), ("side", "number", "this far to its right (below 0: left; default 0)")]),
    ("emote", "Play an emote of the emote wheel: wave, salute, sit, lay, pushups, shrug, cheer, dance, sit-cross, kneel, arms-crossed, hands-up, clap, laugh, point, talk, nod and more; the loops last until cancel or a move.", &[("!emote", "string", "its name, or cancel")]),
    ("activate", "Use a reference as E does: talk, open, take, go through a door. It must be within reach (walk_to it first). Default: the crosshair's target.", &[("ref", "string", "reference FormID (hex) or Editor ID")]),
    ("dialogue", "A step in the conversation: choose a choice (its index from observe, or its topic), skip the line being said, leave (Goodbye), tab or break off. Answers once the screen took it.", &[("choose", "string", "choice index (a number) or topic Editor ID"), ("skip", "boolean", "skip the line"), ("leave", "boolean", "leave as Tab, else break off"), ("tab", "boolean", "Tab exactly"), ("break", "boolean", "break off")]),
    ("menu", "Act in the open menu (container, barter, inventory): take, store or move a row's items, equip a row, drop, take all, store all, accept the trade, close.", &[("!op", "string", "take | store | move | equip | drop | take_all | store_all | accept | close"), ("side", "string", "player | container (default: container for take, else player)"), ("row", "integer", "row index from observe"), ("count", "integer", "how many (default: the whole stack; drop: 1)")]),
    ("open_inventory", "Open the character's inventory menu.", &[]),
    ("use_item", "Use or equip an item from the inventory (a Stimpak, a weapon).", &[("!item", "string", "item FormID (hex) or Editor ID")]),
    ("control", "Sneak, draw the weapon, aim, fire for some seconds (the view is held against the weapon's kick), reload, third person.", &[("sneak", "boolean", ""), ("weapon_out", "boolean", ""), ("aim", "boolean", ""), ("fire_seconds", "number", "hold the trigger this long"), ("at", "string", "the reference to keep the crosshair on while firing (else where it looks now)"), ("reload", "boolean", ""), ("third_person", "boolean", "")]),
    ("key", "Press a key for a moment, as the keyboard does (a-z, 0-9, enter, escape, tab, space, arrows, f1-f12, shift, ctrl, alt, backspace).", &[("!key", "string", "the key"), ("seconds", "number", "held this long (default 0.1)")]),
    ("say", "Say a line in the online chat.", &[("!text", "string", "the line"), ("channel", "string", "near (default) | global")]),
    ("screenshot", "A picture of the game's window.", &[]),
    ("wait", "Wait some seconds of real time.", &[("!seconds", "number", "at most 60")]),
    ("qa", "Test commands, only when the game was started with --agent-bridge-qa: give an item, go to a point (offline); online the server's admin chat commands (give, god, xp, level, perk, line), which the server allows only to admins.", &[("!cmd", "string", "give | goto | god | xp | level | perk | line"), ("item", "string", ""), ("count", "integer", ""), ("x", "number", ""), ("y", "number", ""), ("z", "number", ""), ("on", "boolean", ""), ("amount", "integer", ""), ("level", "integer", ""), ("perk", "string", ""), ("line", "string", "a chat command line")]),
    ("raw", "Any bridge command by name with its arguments (help lists them).", &[("!cmd", "string", "the command"), ("args", "object", "its arguments")]),
];

fn tools_list(several: bool) -> Value {
    let tools: Vec<Value> = TOOLS
        .iter()
        .map(|(name, what, args)| {
            let mut props = serde_json::Map::new();
            let mut required = Vec::new();
            for (n, ty, d) in args.iter() {
                let n = match n.strip_prefix('!') {
                    Some(n) => {
                        required.push(n);
                        n
                    }
                    None => n,
                };
                // `choose` takes a number or a topic.
                let ty = if n == "choose" { json!(["string", "integer"]) } else { json!(ty) };
                props.insert(n.to_string(), json!({ "type": ty, "description": d }));
            }
            if several {
                props.insert("client".into(), json!({ "type": "string", "description": "which game (its --client name)" }));
                required.push("client");
            }
            json!({ "name": name, "description": what, "inputSchema": { "type": "object", "properties": props, "required": required } })
        })
        .collect();
    json!({ "tools": tools })
}

fn tool_call(adapter: &mut Adapter, params: &Value) -> Value {
    let name = params.get("name").and_then(Value::as_str).unwrap_or("");
    let mut args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    let client = args.as_object_mut().and_then(|o| o.remove("client")).and_then(|v| v.as_str().map(str::to_string));
    let (cmd, args) = if name == "raw" {
        (args.get("cmd").and_then(Value::as_str).unwrap_or("help").to_string(), args.get("args").cloned().unwrap_or(Value::Null))
    } else {
        (name.to_string(), args)
    };
    match adapter.call(client.as_deref(), &cmd, args) {
        Ok(result) => {
            if cmd == "screenshot" {
                if let Some(path) = result.get("path").and_then(Value::as_str) {
                    match std::fs::read(path) {
                        Ok(png) => return json!({ "content": [{ "type": "image", "data": base64(&png), "mimeType": "image/png" }, { "type": "text", "text": path }] }),
                        Err(e) => return json!({ "content": [{ "type": "text", "text": format!("{path}: {e}") }], "isError": true }),
                    }
                }
            }
            json!({ "content": [{ "type": "text", "text": result.to_string() }] })
        }
        Err(e) => json!({ "content": [{ "type": "text", "text": e }], "isError": true }),
    }
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8) | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn parse_args() -> Result<Adapter, String> {
    let mut clients = BTreeMap::new();
    let mut token = std::env::var("NVF_AGENT_BRIDGE_TOKEN").ok();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--client" => {
                let v = it.next().ok_or("--client <name>=<host:port>")?;
                let (name, at) = v.split_once('=').unwrap_or(("game", v.as_str()));
                let at = if at.contains(':') { at.to_string() } else { format!("127.0.0.1:{at}") };
                clients.insert(name.to_string(), Client { at, link: None, next_id: 0 });
            }
            "--token" => token = Some(it.next().ok_or("--token <token>")?),
            "-h" | "--help" => return Err("usage: nvf-mcp --client <name>=<host:port> [--client ...] [--token <token>]".into()),
            other => return Err(format!("{other}: not an option (--help)")),
        }
    }
    if clients.is_empty() {
        return Err("no --client given (usage: nvf-mcp --client <name>=<host:port>)".into());
    }
    Ok(Adapter { clients, token })
}

fn main() {
    let mut adapter = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("nvf-mcp: {e}");
            std::process::exit(2);
        }
    };
    let several = adapter.clients.len() > 1;
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let _ = writeln!(stdout, "{}", json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": e.to_string() } }));
                let _ = stdout.flush();
                continue;
            }
        };
        let Some(id) = msg.get("id").cloned() else { continue }; // a notification
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "nvf-mcp", "version": env!("CARGO_PKG_VERSION") },
                "instructions": "Each tool plays an NVForever character the player's own way. Call observe first and after every step; walk_to answers at once, observe's task says when the walk ended.",
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(tools_list(several)),
            "tools/call" => Ok(tool_call(&mut adapter, &params)),
            m => Err(json!({ "code": -32601, "message": format!("{m}: no such method") })),
        };
        let reply = match result {
            Ok(r) => json!({ "jsonrpc": "2.0", "id": id, "result": r }),
            Err(e) => json!({ "jsonrpc": "2.0", "id": id, "error": e }),
        };
        let _ = writeln!(stdout, "{reply}");
        let _ = stdout.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_pads() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    /// Every tool's required arguments are among its properties, and `client` is asked for
    /// only with several games.
    #[test]
    fn tool_schemas() {
        let one = tools_list(false);
        for t in one["tools"].as_array().unwrap() {
            let props = t["inputSchema"]["properties"].as_object().unwrap();
            for r in t["inputSchema"]["required"].as_array().unwrap() {
                assert!(props.contains_key(r.as_str().unwrap()), "{}: {r}", t["name"]);
            }
            assert!(!props.contains_key("client"));
        }
        assert!(tools_list(true)["tools"][0]["inputSchema"]["properties"].get("client").is_some());
    }
}
