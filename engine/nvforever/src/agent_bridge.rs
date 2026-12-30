//! The agent bridge (docs/design/online-server.md §26.81): a program on the same machine
//! (an AI agent through the `nvf-mcp` adapter, a test script) plays this game's
//! character. It reads structured observations (the player, what is near, the crosshair's
//! target, the open menu, the conversation, the messages and the chat) and sends meaning-
//! level commands (walk to, activate, choose a line, take an item) that go the player's own
//! way: the same activation, menu commands and dialogue steps the keys give, so an online
//! server checks them as it checks a player's. The `qa` commands, which are not a player's
//! (give an item, move the player), need `--agent-bridge-qa`; on an online server they go as
//! the admin's chat commands, which the server allows only to its admins.
//!
//! Transport [design]: TCP on 127.0.0.1 only, one JSON object a line each way. A request is
//! `{"id": any, "cmd": "observe", "args": {...}}`; its answer `{"id", "ok": true, "result"}`
//! or `{"id", "ok": false, "error": "..."}`. A connection starts with `hello` (with the
//! token when `--agent-bridge-token` is set). Requests are served in the frame's Input set,
//! at most [`PER_FRAME`] a frame; a step that takes time (a dialogue step, `wait`, a
//! screenshot) answers when it is done, a walk answers at once and is followed in
//! `observe`'s `task`.

use crate::nav::NavState;
use crate::online::OnlineState;
use bevy::ecs::system::SystemParam;
use bevy::prelude::*;
use bevy::render::view::screenshot::{save_to_disk, Screenshot};
use fnv_nav::follow::{heading_delta, heading_of, turn_towards};
use fnv_nav::{Follower, Space, Steer};
use fnv_sim::FormId;
use nvf_play::activate::{ActivateNext, Target};
use nvf_play::control::PlayerControl;
use nvf_play::corner_messages::CornerMessages;
use nvf_play::dialogue::{DialogueScreen, Step};
use nvf_play::doors::Doors;
use nvf_play::emotes::{by_key, EmoteAsk, CATALOG};
use nvf_play::menu::model::{Command, Mode, Side};
use nvf_play::menu::{ActiveMenu, MenuInput, OpenInventory};
use nvf_play::phys::PhysState;
use nvf_play::player::{MoveIntent, Player};
use nvf_play::script::ScriptState;
use nvf_play::sim::SimState;
use nvf_play::{ItemUsed, Location, PlayState, PlayWorld};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

/// The protocol's version, given by `hello`.
pub const SCHEMA: u32 = 1;
/// Requests served in one frame, at most.
const PER_FRAME: usize = 16;
/// How far from the player's eye a reference may be to be activated, game units: the
/// activation's reach (`nvf_play::activate::pick::REACH`, 150) measured to the crosshair's
/// hit, plus room for the reference's own size, since the bridge measures to its middle.
const ACTIVATE_REACH: f32 = 250.0;
/// A walk is stuck after this long without moving [`STUCK_UNITS`].
const STUCK_SECS: f64 = 3.0;
const STUCK_UNITS: f32 = 32.0;
/// A walk gives up after this long.
const WALK_SECS: f64 = 120.0;
/// Turning while walking, radians a second.
const TURN_RATE: f32 = 6.0;
/// Turning on the spot (`look` with `smooth`), radians a second.
const LOOK_RATE: f32 = 3.0;
/// A follower stands within this of its place, and sets off again beyond this.
const FOLLOW_STAND: f32 = 40.0;
const FOLLOW_START: f32 = 130.0;
/// It walks while the player it follows does and it is no further behind than this.
const FOLLOW_WALK: f32 = 260.0;
/// The player it follows walks below this speed, and stands below [`LEAD_STANDS`], units a
/// second (a walk is 77, a run 308: docs/spec-notes/physics.md).
const LEAD_WALKS: f32 = 170.0;
const LEAD_STANDS: f32 = 25.0;
/// A new way is looked for this often, once the goal has moved this far.
const REPLAN_SECS: f64 = 0.5;
const REPLAN_UNITS: f32 = 48.0;
/// A door is tried again after this long.
const DOOR_SECS: f64 = 2.5;
/// A follower tries a door that stays shut (a lock, or the server says so) this long, then
/// goes on as if it were open, and tries it again only after the second time.
const DOOR_GIVE_UP_SECS: f64 = 7.0;
const DOOR_FORGET_SECS: f64 = 30.0;
/// An emote that is left has this long for its getting up before the feet move.
const EMOTE_EXIT_SECS: f64 = 1.7;
/// A step that waits (a dialogue step, a screenshot) answers with an error after this long.
const STEP_SECS: f64 = 10.0;

pub(crate) struct AgentBridgePlugin {
    pub port: u16,
    pub qa: bool,
    pub token: Option<String>,
}

impl Plugin for AgentBridgePlugin {
    fn build(&self, app: &mut App) {
        let (tx, rx) = channel();
        let (port, token) = (self.port, self.token.clone());
        match TcpListener::bind(("127.0.0.1", port)) {
            Ok(listener) => {
                eprintln!("agent bridge: listening on 127.0.0.1:{port}{}{}", if token.is_some() { ", token required" } else { "" }, if self.qa { ", qa commands on" } else { "" });
                let qa = self.qa;
                let spawned = std::thread::Builder::new().name("agent-bridge".into()).spawn(move || {
                    for stream in listener.incoming().flatten() {
                        let (tx, token) = (tx.clone(), token.clone());
                        let _ = std::thread::Builder::new().name("agent-bridge-conn".into()).spawn(move || serve_connection(stream, token, qa, tx));
                    }
                });
                if let Err(e) = spawned {
                    eprintln!("agent bridge: no thread: {e}");
                }
            }
            Err(e) => eprintln!("agent bridge: cannot listen on 127.0.0.1:{port}: {e}"),
        }
        // A conversation the agent holds is not left by the screen's unattended rule.
        nvf_play::dialogue::set_piloted(true);
        app.insert_resource(AgentBridge { rx: Mutex::new(Some(rx)), qa: self.qa, ..default() })
            .add_systems(PreUpdate, (press_keys, press_touches).after(bevy::input::InputSystems))
            .add_systems(Update, serve.in_set(nvf_play::PlaySet::Input).after(nvf_play::control::read_controls));
    }
}

/// A request from a connection, and where its answer goes.
struct Incoming {
    id: Value,
    cmd: String,
    args: Value,
    reply: Sender<String>,
}

fn answer(reply: &Sender<String>, id: &Value, r: Result<Value, String>) {
    let line = match r {
        Ok(result) => json!({ "id": id, "ok": true, "result": result }),
        Err(error) => json!({ "id": id, "ok": false, "error": error }),
    };
    let _ = reply.send(line.to_string());
}

/// One connection: `hello` first, then each request is handed to the game and its answer
/// written back, in order.
fn serve_connection(stream: TcpStream, token: Option<String>, qa: bool, tx: Sender<Incoming>) {
    let Ok(mut out) = stream.try_clone() else { return };
    let mut greeted = false;
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let (rtx, rrx) = channel();
        match serde_json::from_str::<Value>(&line) {
            Err(e) => answer(&rtx, &Value::Null, Err(format!("not JSON: {e}"))),
            Ok(v) => {
                let id = v.get("id").cloned().unwrap_or(Value::Null);
                let cmd = v.get("cmd").and_then(Value::as_str).unwrap_or("").to_string();
                let args = v.get("args").cloned().unwrap_or(Value::Null);
                if cmd == "hello" {
                    let given = args.get("token").and_then(Value::as_str);
                    if token.as_deref().is_some_and(|t| given != Some(t)) {
                        answer(&rtx, &id, Err("wrong token".into()));
                    } else {
                        greeted = true;
                        answer(&rtx, &id, Ok(json!({ "game": "nvforever", "schema": SCHEMA, "qa": qa, "commands": HELP })));
                    }
                } else if !greeted {
                    answer(&rtx, &id, Err("say hello first".into()));
                } else if tx.send(Incoming { id, cmd, args, reply: rtx.clone() }).is_err() {
                    break;
                }
            }
        }
        let Ok(reply) = rrx.recv() else { break };
        if writeln!(out, "{reply}").is_err() {
            break;
        }
    }
}

const HELP: &[&str] = &[
    "observe {radius?, max?}: the player, what is near, the crosshair's target, the menu, the conversation, messages, chat, other players, the task",
    "inventory: the player's items",
    "look {heading_deg, pitch_deg?, smooth?} | look_at {ref, hold_seconds?}",
    "move {forward, right?, walk?, seconds?} | stop",
    "walk_to {ref | x, y, z, within?, walk?, doors?}: runs (or walks) over the navmesh in this space; a shut door on the way stops it (activate the door) unless `doors`",
    "activate {ref?}: as E does, on the reference (default: the crosshair's target), within reach",
    "dialogue {choose: index or topic | skip | leave | tab | break}",
    "menu {op: take|store|move, side?, row, count?} | {op: take_all|store_all|accept|close} | {op: equip|drop, row, count?} | open_inventory",
    "use_item {item}",
    "follow {player, back?, side?}: keeps by another player (that far behind and to the right of it, game units), through doors too, until stop, walk_to or move",
    "emote {emote: a name of the emote wheel's (wave, sit, dance, laugh...) | cancel}",
    "control {sneak?, weapon_out?, aim?, fire_seconds?, at?, reload?, third_person?}: firing holds the view (on ref `at`, else where it looks) against the weapon's kick",
    "click {x, y, seconds?}: a click on the window at that point (logical pixels, as a screenshot's), given as a touch: the menus' rows and buttons take it",
    "key {key, seconds?}: presses a key (a-z, 0-9, enter, escape, tab, space, up, down, left, right, f1-f12, shift, ctrl, alt, backspace)",
    "say {text, channel?: near|global}: online chat",
    "screenshot: a PNG of the window, its path",
    "wait {seconds}",
    "qa {cmd: give|goto|god|xp|level|perk|line, ...}: needs --agent-bridge-qa; online they are the admin's chat commands",
];

/// Something asked that answers later.
enum Pending {
    Dialogue,
    Wait(f64),
    Shot(PathBuf),
}

struct Waiting {
    id: Value,
    reply: Sender<String>,
    since: f64,
    what: Pending,
}

/// Movement keys held for a while.
#[derive(Clone, Copy)]
struct Held {
    forward: f32,
    right: f32,
    walk: bool,
    until: f64,
}

struct Walk {
    goal: [f32; 3],
    within: f32,
    follower: Option<Follower>,
    seen: (f64, [f32; 3]),
    started: f64,
    note: String,
    /// Walk, not run.
    walk: bool,
    /// Doors that open in place are opened on the way; the one tried, and when.
    doors: bool,
    door_tried: Option<(u32, f64)>,
}

/// Keeping by another player (`follow`).
struct Follow {
    who: String,
    /// Its place: this far behind and to the right of the way the player goes.
    back: f32,
    side: f32,
    follower: Option<Follower>,
    /// The goal the way was looked for to, and when.
    planned: (f64, Option<fnv_nav::Place>),
    /// The player as measured a moment ago: when, where; its speed and the way it goes.
    lead: Option<(f64, [f32; 3])>,
    speed: f32,
    heading: f32,
    moving: bool,
    /// Its place could not be reached (a wall): where the player stood then. It stays where
    /// it got to until the player has gone from there.
    settled: Option<[f32; 3]>,
    /// Where it stood when it last got on, and how often it has been caught since.
    seen: (f64, [f32; 3]),
    caught: u32,
    /// Stepping aside until then, to this side.
    dodge: Option<(f64, f32)>,
    door_tried: Option<(u32, f64)>,
    /// The shut door it stands at, and since when.
    door_held: Option<(u32, f64)>,
}

/// What the last task (a walk) came to.
#[derive(Default)]
struct TaskState {
    kind: String,
    status: String,
}

#[derive(Resource, Default)]
pub(crate) struct AgentBridge {
    rx: Mutex<Option<Receiver<Incoming>>>,
    qa: bool,
    waiting: Vec<Waiting>,
    held: Option<Held>,
    walk: Option<Walk>,
    follow: Option<Follow>,
    task: TaskState,
    /// An emote asked for and not ended since (whether a loop, to be got up from); the feet
    /// wait until then for its end.
    emoting: Option<bool>,
    getting_up: f64,
    /// A smooth turn: the heading and pitch wanted.
    turn: Option<(f32, f32)>,
    aim: Option<bool>,
    fire_until: Option<f64>,
    /// The view held against a weapon's kick, until when (`look_at`'s `hold_seconds`,
    /// `control`'s `fire_seconds`).
    track: Option<(Track, f64)>,
    /// Keys to press (PreUpdate, [`press_keys`]): the key and for how long; and those down,
    /// until when.
    keys: Vec<(KeyCode, f64)>,
    down: Vec<(KeyCode, f64)>,
    /// Clicks to make ([`press_touches`]): where in the window (logical pixels) and for how
    /// long; and those held, with their touch's number, until when.
    clicks: Vec<(Vec2, f64)>,
    touching: Vec<(u64, Vec2, f64)>,
    touch_id: u64,
    shots: u32,
}

/// What a held view looks at: a reference (followed as it moves), or a heading and pitch.
#[derive(Clone, Copy)]
enum Track {
    Ref(u32),
    View(f32, f32),
}

impl AgentBridge {
    fn take(&self) -> Vec<Incoming> {
        let Ok(rx) = self.rx.lock() else { return Vec::new() };
        let Some(rx) = rx.as_ref() else { return Vec::new() };
        std::iter::from_fn(|| rx.try_recv().ok()).take(PER_FRAME).collect()
    }
}

/// The keys the bridge presses, after the frame's input was read, as a key held down.
fn press_keys(time: Res<Time<Real>>, mut bridge: ResMut<AgentBridge>, mut keys: ResMut<ButtonInput<KeyCode>>) {
    let now = time.elapsed_secs_f64();
    let b = &mut *bridge;
    b.down.retain(|&(k, until)| {
        if now >= until {
            keys.release(k);
            false
        } else {
            true
        }
    });
    for (k, secs) in std::mem::take(&mut b.keys) {
        keys.press(k);
        b.down.push((k, now + secs));
    }
}

/// A click is a touch on the window: the menus take a touch as they take the mouse
/// (`nvf_play::ui_pointer`), and the desktop's own pointer is left where it is.
fn press_touches(time: Res<Time<Real>>, mut bridge: ResMut<AgentBridge>, mut touches: MessageWriter<bevy::input::touch::TouchInput>, window: Query<Entity, With<bevy::window::PrimaryWindow>>) {
    use bevy::input::touch::{TouchInput, TouchPhase};
    let Ok(window) = window.single() else { return };
    let now = time.elapsed_secs_f64();
    let b = &mut *bridge;
    b.touching.retain(|&(id, position, until)| {
        if now >= until {
            touches.write(TouchInput { phase: TouchPhase::Ended, position, window, force: None, id });
            false
        } else {
            true
        }
    });
    for (position, secs) in std::mem::take(&mut b.clicks) {
        b.touch_id += 1;
        touches.write(TouchInput { phase: TouchPhase::Started, position, window, force: None, id: b.touch_id });
        b.touching.push((b.touch_id, position, now + secs));
    }
}

#[derive(SystemParam)]
struct Here<'w> {
    state: Res<'w, State<PlayState>>,
    loc: Res<'w, Location>,
    player: ResMut<'w, Player>,
    intent: ResMut<'w, MoveIntent>,
    control: ResMut<'w, PlayerControl>,
    phys: ResMut<'w, PhysState>,
    sim: ResMut<'w, SimState>,
    script: Option<ResMut<'w, ScriptState>>,
    play: Res<'w, PlayWorld>,
    nav: Option<Res<'w, NavState>>,
}

#[derive(SystemParam)]
struct Screens<'w> {
    target: Option<Res<'w, Target>>,
    next: Option<ResMut<'w, ActivateNext>>,
    menu: Option<Res<'w, ActiveMenu>>,
    dialogue: Option<ResMut<'w, DialogueScreen>>,
    corner: Option<Res<'w, CornerMessages>>,
    chat: Option<ResMut<'w, nvf_play::chat::ChatBox>>,
    online: Option<Res<'w, OnlineState>>,
    chargen: Option<Res<'w, nvf_play::chargen::ChargenMenus>>,
    special: Option<Res<'w, nvf_play::special_window::SpecialWindow>>,
    downed: Option<Res<'w, nvf_play::online::downed::DownedScreen>>,
}

#[derive(SystemParam)]
struct Out<'w> {
    menu: MessageWriter<'w, MenuInput>,
    inventory: MessageWriter<'w, OpenInventory>,
    used: MessageWriter<'w, ItemUsed>,
    emote: MessageWriter<'w, EmoteAsk>,
    doors: Option<Res<'w, Doors>>,
}

/// Each frame: the steps that finished are answered, the new requests served, and what
/// is held (movement, aim, fire, a walk) given to the player's controls.
fn serve(time: Res<Time<Real>>, mut bridge: ResMut<AgentBridge>, mut here: Here, mut screens: Screens, mut out: Out, mut commands: Commands) {
    let now = time.elapsed_secs_f64();
    let dt = time.delta_secs();
    finish_waiting(now, &mut bridge, &mut screens);
    for r in bridge.take() {
        let result = run(&r, now, &mut bridge, &mut here, &mut screens, &mut out, &mut commands);
        match result {
            Ok(Some(what)) => bridge.waiting.push(Waiting { id: r.id, reply: r.reply, since: now, what }),
            Ok(None) => {}
            Err(e) => answer(&r.reply, &r.id, Err(e)),
        }
    }
    drive(now, dt, &mut bridge, &mut here, &mut screens, &out);
    keep_by(now, dt, &mut bridge, &mut here, &mut screens, &mut out);
}

fn finish_waiting(now: f64, bridge: &mut AgentBridge, screens: &mut Screens) {
    let mut keep = Vec::new();
    for w in std::mem::take(&mut bridge.waiting) {
        let done: Option<Result<Value, String>> = match &w.what {
            Pending::Dialogue => screens.dialogue.as_mut().and_then(|d| d.agent_done.take()).map(|r| r.map(|s| json!({ "did": s }))),
            Pending::Wait(until) => (now >= *until).then(|| Ok(json!({ "waited": true }))),
            Pending::Shot(path) => path.is_file().then(|| Ok(json!({ "path": path.display().to_string() }))),
        };
        match done {
            Some(r) => answer(&w.reply, &w.id, r),
            None if now - w.since > STEP_SECS && !matches!(w.what, Pending::Wait(_)) => {
                if let (Pending::Dialogue, Some(d)) = (&w.what, screens.dialogue.as_mut()) {
                    d.agent = None;
                }
                answer(&w.reply, &w.id, Err(format!("not done in {STEP_SECS:.0} s")));
            }
            None => keep.push(w),
        }
    }
    bridge.waiting = keep;
}

fn hex(id: u32) -> String {
    format!("{id:08X}")
}

fn f(args: &Value, key: &str) -> Option<f32> {
    args.get(key).and_then(Value::as_f64).map(|v| v as f32)
}

fn b(args: &Value, key: &str) -> Option<bool> {
    args.get(key).and_then(Value::as_bool)
}

/// A reference or form named by a number, a hex string (`"0x0010C0FE"` or `"0010C0FE"`)
/// or an Editor ID.
fn form_arg(sim: &SimState, v: Option<&Value>) -> Result<u32, String> {
    match v {
        Some(Value::Number(n)) => n.as_u64().map(|n| n as u32).ok_or_else(|| format!("{n}: not a FormID")),
        Some(Value::String(s)) => {
            let t = s.trim().trim_start_matches("0x").trim_start_matches("0X");
            if let Ok(id) = u32::from_str_radix(t, 16) {
                return Ok(id);
            }
            sim.refs.by_edid(s).map(|r| r.0).or_else(|| fnv_sim::actions::resolve_form(&sim.world, s).ok().map(|f| f.0)).ok_or_else(|| format!("{s}: no such reference or form"))
        }
        _ => Err("a reference or form is needed (number, hex or Editor ID)".into()),
    }
}

fn hdist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt()
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Where a reference is now: an actor's body, a physics body's middle, else its state's or
/// its placed position.
fn ref_pos(here: &Here, id: u32) -> Option<[f32; 3]> {
    here.phys.world.actor_aim_point(id).or_else(|| here.phys.world.ref_center(id)).or_else(|| here.sim.world.peek(FormId(id)).map(|s| s.pos)).or_else(|| here.sim.refs.get(FormId(id)).map(|r| r.pos))
}

fn space(loc: &Location) -> Space {
    match loc.interior {
        Some(c) => Space::Interior(c),
        None => Space::World(loc.world),
    }
}

#[allow(clippy::too_many_arguments)]
fn run(r: &Incoming, now: f64, bridge: &mut AgentBridge, here: &mut Here, screens: &mut Screens, out: &mut Out, commands: &mut Commands) -> Result<Option<Pending>, String> {
    let a = &r.args;
    let ok = |v: Value| {
        answer(&r.reply, &r.id, Ok(v));
        Ok(None)
    };
    match r.cmd.as_str() {
        "help" => ok(json!(HELP)),
        "observe" => {
            let radius = f(a, "radius").unwrap_or(2000.0);
            let max = a.get("max").and_then(Value::as_u64).unwrap_or(40) as usize;
            ok(observe(bridge, here, screens, radius, max))
        }
        "inventory" => {
            let l = nvf_play::menu::model::listing(&mut here.sim.world, FormId::PLAYER_REF).map_err(|e| e.to_string())?;
            let rows: Vec<Value> = l.rows.iter().map(|r| json!({ "item": hex(r.item.0), "name": r.name, "count": r.count, "equipped": r.equipped, "value": r.value, "kind": r.kind.map(|k| format!("{k:?}")), "condition": r.condition, "quest": r.quest })).collect();
            ok(json!({ "items": rows, "weight": l.weight }))
        }
        "look" => {
            let h = f(a, "heading_deg").ok_or("heading_deg is needed")?;
            if b(a, "smooth") == Some(true) {
                let pitch = f(a, "pitch_deg").map_or(here.player.pitch, |p| p.to_radians().clamp(-1.5, 1.5));
                bridge.turn = Some((h.to_radians().rem_euclid(std::f32::consts::TAU), pitch));
                return ok(json!({ "turning": true }));
            }
            bridge.turn = None;
            here.player.heading = h.to_radians().rem_euclid(std::f32::consts::TAU);
            if let Some(p) = f(a, "pitch_deg") {
                here.player.pitch = p.to_radians().clamp(-1.5, 1.5);
            }
            ok(json!({ "heading_deg": here.player.heading.to_degrees(), "pitch_deg": here.player.pitch.to_degrees() }))
        }
        "look_at" => {
            let id = form_arg(&here.sim, a.get("ref"))?;
            let at = ref_pos(here, id).ok_or_else(|| format!("{}: not in the world here", hex(id)))?;
            let cross = here.control.crosshair;
            (here.player.heading, here.player.pitch) = nvf_play::control::Crosshair::aim_at(cross.as_ref(), here.player.eye(), at);
            if let Some(s) = f(a, "hold_seconds") {
                bridge.track = (s > 0.0).then(|| (Track::Ref(id), now + f64::from(s.clamp(0.0, 30.0))));
            }
            ok(json!({ "heading_deg": here.player.heading.to_degrees(), "pitch_deg": here.player.pitch.to_degrees(), "distance": dist(here.player.eye(), at), "held": bridge.track.is_some() }))
        }
        "move" => {
            let forward = f(a, "forward").unwrap_or(0.0).clamp(-1.0, 1.0);
            let right = f(a, "right").unwrap_or(0.0).clamp(-1.0, 1.0);
            let secs = f64::from(f(a, "seconds").unwrap_or(1.0).clamp(0.0, 30.0));
            (bridge.walk, bridge.follow) = (None, None);
            get_up(now, bridge, out);
            bridge.held = Some(Held { forward, right, walk: b(a, "walk").unwrap_or(false), until: now + secs });
            ok(json!({ "until_seconds": secs }))
        }
        "stop" => {
            bridge.held = None;
            if bridge.walk.take().is_some() | bridge.follow.take().is_some() {
                bridge.task.status = "stopped".into();
            }
            (bridge.aim, bridge.fire_until, bridge.track, bridge.turn) = (None, None, None, None);
            ok(json!({ "stopped": true }))
        }
        "walk_to" => {
            let goal = match a.get("ref") {
                Some(v) => {
                    let id = form_arg(&here.sim, Some(v))?;
                    ref_pos(here, id).ok_or_else(|| format!("{}: not in the world here", hex(id)))?
                }
                None => [f(a, "x").ok_or("ref or x, y, z")?, f(a, "y").ok_or("y is needed")?, f(a, "z").unwrap_or(here.player.feet[2])],
            };
            let within = f(a, "within").unwrap_or(120.0).max(16.0);
            let feet = here.player.feet;
            let sp = space(&here.loc);
            let (follower, note) = match here.nav.as_deref() {
                None => (None, "no navmesh loaded: straight line".to_string()),
                Some(nav) => {
                    let params = fnv_nav::PathParams { opens_doors: true, ..Default::default() };
                    match nav.graph.find_path(fnv_nav::Place { space: sp, pos: feet }, fnv_nav::Place { space: sp, pos: goal }, &params) {
                        Ok(p) => (Some(Follower::new(p)), "over the navmesh".to_string()),
                        Err(e) => (None, format!("no path ({e}): straight line")),
                    }
                }
            };
            (bridge.held, bridge.follow, bridge.turn) = (None, None, None);
            get_up(now, bridge, out);
            bridge.task = TaskState { kind: "walk_to".into(), status: "walking".into() };
            let d = hdist(feet, goal);
            bridge.walk = Some(Walk { goal, within, follower, seen: (now, feet), started: now, note: note.clone(), walk: b(a, "walk").unwrap_or(false), doors: b(a, "doors").unwrap_or(false), door_tried: None });
            ok(json!({ "started": true, "goal": goal, "distance": d, "how": note }))
        }
        "follow" => {
            let who = a.get("player").and_then(Value::as_str).ok_or("player is needed")?.to_string();
            let seen = screens.online.as_ref().filter(|o| o.is_guest()).ok_or("this game is not on a server")?.agent_view().2;
            if !seen.iter().any(|p| p.name.eq_ignore_ascii_case(&who)) {
                return Err(format!("{who}: no such player here"));
            }
            (bridge.held, bridge.walk, bridge.turn) = (None, None, None);
            bridge.task = TaskState { kind: "follow".into(), status: format!("following {who}") };
            bridge.follow = Some(Follow {
                who,
                back: f(a, "back").unwrap_or(140.0),
                side: f(a, "side").unwrap_or(0.0),
                follower: None,
                planned: (f64::NEG_INFINITY, None),
                lead: None,
                speed: 0.0,
                heading: here.player.heading,
                moving: true,
                settled: None,
                seen: (now, here.player.feet),
                caught: 0,
                dodge: None,
                door_tried: None,
                door_held: None,
            });
            ok(json!({ "following": true }))
        }
        "emote" => {
            let key = a.get("emote").and_then(Value::as_str).ok_or("emote is needed")?;
            if key == "cancel" {
                bridge.emoting = None;
                out.emote.write(EmoteAsk::Cancel);
                return ok(json!({ "cancelled": true }));
            }
            let e = by_key(key).ok_or_else(|| format!("{key}: no such emote ({})", CATALOG.iter().map(|e| e.key).collect::<Vec<_>>().join(", ")))?;
            bridge.emoting = Some(CATALOG[e].is_loop());
            out.emote.write(EmoteAsk::Play { emote: e, cancel_after: None, variant: None });
            ok(json!({ "emote": CATALOG[e].key, "loop": CATALOG[e].is_loop() }))
        }
        "activate" => {
            let id = match a.get("ref") {
                Some(v) => form_arg(&here.sim, Some(v))?,
                None => screens.target.as_ref().and_then(|t| t.0.as_ref()).map(|t| t.form_id).ok_or("nothing under the crosshair")?,
            };
            if !here.sim.present(id) {
                return Err(format!("{}: not in the world", hex(id)));
            }
            let at = ref_pos(here, id).ok_or_else(|| format!("{}: not in the world here", hex(id)))?;
            let d = dist(here.player.eye(), at);
            if d > ACTIVATE_REACH {
                return Err(format!("{}: {d:.0} units away, out of reach ({ACTIVATE_REACH:.0}): walk_to it first", hex(id)));
            }
            let what = nvf_play::activate::describe(&here.sim, here.play.0.index, id).map(|(n, act)| format!("{act:?} {n}"));
            let next = screens.next.as_mut().ok_or("activation is not running")?;
            next.0 = Some(id);
            ok(json!({ "activated": hex(id), "what": what, "distance": d }))
        }
        "dialogue" => {
            if *here.state.get() != PlayState::Dialogue {
                return Err("no conversation".into());
            }
            let step = if let Some(c) = a.get("choose") {
                match c {
                    Value::Number(n) => Step::Index(n.as_u64().ok_or("choose: an index from 0")? as usize),
                    Value::String(s) => Step::Named(s.clone()),
                    _ => return Err("choose: an index or a topic".into()),
                }
            } else if b(a, "skip") == Some(true) {
                Step::Skip
            } else if b(a, "leave") == Some(true) {
                Step::Leave
            } else if b(a, "tab") == Some(true) {
                Step::Tab
            } else if b(a, "break") == Some(true) {
                Step::Break
            } else {
                return Err("one of choose, skip, leave, tab, break".into());
            };
            let d = screens.dialogue.as_mut().ok_or("the dialogue screen is not running")?;
            if d.agent.is_some() {
                return Err("a step is still waiting".into());
            }
            d.agent_done = None;
            d.agent = Some(step);
            Ok(Some(Pending::Dialogue))
        }
        "open_inventory" => {
            out.inventory.write(OpenInventory);
            ok(json!({ "asked": true }))
        }
        "menu" => {
            let m = screens.menu.as_ref().and_then(|m| m.0.as_ref()).ok_or("no menu is open")?;
            let op = a.get("op").and_then(Value::as_str).ok_or("op is needed")?;
            let row = a.get("row").and_then(Value::as_u64).map(|r| r as usize);
            let count = a.get("count").and_then(Value::as_i64).map(|c| c as i32);
            let side = match a.get("side").and_then(Value::as_str) {
                Some("player") => Side::Player,
                Some("container") | Some("other") => Side::Container,
                Some(s) => return Err(format!("side {s}: player or container")),
                None if op == "take" => Side::Container,
                None => Side::Player,
            };
            let rows = m.list(side).rows.len();
            let need_row = || -> Result<usize, String> {
                let r = row.ok_or("row is needed")?;
                if r >= rows {
                    return Err(format!("row {r}: the list has {rows}"));
                }
                Ok(r)
            };
            let mut send = |c: Command| {
                out.menu.write(MenuInput(c));
            };
            match op {
                "take" | "store" | "move" | "equip" => {
                    let r = need_row()?;
                    send(Command::Focus(side));
                    send(Command::Hover(side, r));
                    match count {
                        Some(n) if op != "equip" => {
                            send(Command::One);
                            send(Command::Amount(n));
                            send(Command::AmountOk);
                        }
                        None if op != "equip" => send(Command::Stack),
                        _ => send(Command::One),
                    }
                }
                "drop" => {
                    let r = need_row()?;
                    send(Command::Hover(Side::Player, r));
                    send(Command::Drop);
                    send(Command::Amount(count.unwrap_or(1)));
                    send(Command::AmountOk);
                }
                "take_all" => send(Command::TakeAll),
                "store_all" => send(Command::StoreAll),
                "accept" => send(Command::Accept),
                "close" => send(Command::Close),
                o => return Err(format!("op {o}: take, store, move, equip, drop, take_all, store_all, accept or close")),
            }
            ok(json!({ "sent": op }))
        }
        "use_item" => {
            let item = form_arg(&here.sim, a.get("item"))?;
            let r = nvf_play::hotkeys::use_slot(&mut here.sim.world, Some(nvf_play::hotkeys::Slot { item, mods: 0 }));
            let said = r.describe("the item");
            if let nvf_play::hotkeys::Used::UsedUp(i) = r {
                out.used.write(ItemUsed { item: i.0, limb: None });
            }
            ok(json!({ "result": said }))
        }
        "control" => {
            // Firing holds the view: on `at`, else where it looks now (a weapon's kick
            // would walk the shots off the target), else on what `look_at` holds already.
            if let Some(s) = f(a, "fire_seconds") {
                let until = now + f64::from(s.clamp(0.0, 10.0));
                let on = match a.get("at") {
                    Some(v) => {
                        let id = form_arg(&here.sim, Some(v))?;
                        ref_pos(here, id).ok_or_else(|| format!("{}: not in the world here", hex(id)))?;
                        Track::Ref(id)
                    }
                    None => bridge.track.filter(|t| t.1 > now).map_or(Track::View(here.player.heading, here.player.pitch), |t| t.0),
                };
                bridge.track = Some((on, bridge.track.map_or(until, |t| t.1.max(until))));
            }
            let c = &mut here.control;
            if let Some(v) = b(a, "sneak") {
                c.sneak = v;
            }
            if let Some(v) = b(a, "weapon_out") {
                c.weapon_out = v;
            }
            if let Some(v) = b(a, "aim") {
                bridge.aim = v.then_some(true);
            }
            if let Some(s) = f(a, "fire_seconds") {
                bridge.fire_until = Some(now + f64::from(s.clamp(0.0, 10.0)));
            }
            if b(a, "reload") == Some(true) {
                c.reload = true;
            }
            if let Some(v) = b(a, "third_person") {
                c.pov = if v { nvf_play::control::Pov::Third } else { nvf_play::control::Pov::First };
                // The free camera round a holstered player is a view from outside too.
                if !v {
                    c.orbit = Default::default();
                }
            }
            ok(json!({ "sneak": c.sneak, "weapon_out": c.weapon_out, "aiming": bridge.aim.is_some() }))
        }
        "key" => {
            let name = a.get("key").and_then(Value::as_str).ok_or("key is needed")?;
            let k = key_code(name).ok_or_else(|| format!("key {name}: not known"))?;
            bridge.keys.push((k, f64::from(f(a, "seconds").unwrap_or(0.1).clamp(0.02, 10.0))));
            ok(json!({ "pressed": name }))
        }
        "click" => {
            let (x, y) = (f(a, "x").ok_or("x is needed")?, f(a, "y").ok_or("y is needed")?);
            bridge.clicks.push((Vec2::new(x, y), f64::from(f(a, "seconds").unwrap_or(0.1).clamp(0.02, 10.0))));
            ok(json!({ "clicked": [x, y] }))
        }
        "say" => {
            let text = a.get("text").and_then(Value::as_str).ok_or("text is needed")?;
            let channel = match a.get("channel").and_then(Value::as_str) {
                Some("global") => nvf_play::chat::GLOBAL,
                Some("faction") => nvf_play::chat::FACTION,
                _ => nvf_play::chat::NEAR,
            };
            let chat = screens.chat.as_mut().filter(|c| c.on).ok_or("no online chat: this game is not on a server")?;
            chat.said.push((channel, text.to_string()));
            ok(json!({ "said": text }))
        }
        "screenshot" => {
            bridge.shots += 1;
            let dir = std::env::temp_dir().join("nvf-agent-bridge");
            let _ = std::fs::create_dir_all(&dir);
            let path = dir.join(format!("shot-{}-{}.png", std::process::id(), bridge.shots));
            let _ = std::fs::remove_file(&path);
            commands.spawn(Screenshot::primary_window()).observe(save_to_disk(path.clone()));
            Ok(Some(Pending::Shot(path)))
        }
        "wait" => {
            let s = f64::from(f(a, "seconds").unwrap_or(1.0).clamp(0.0, 60.0));
            Ok(Some(Pending::Wait(now + s)))
        }
        "qa" => {
            if !bridge.qa {
                return Err("qa commands need --agent-bridge-qa".into());
            }
            qa(a, here, screens).and_then(ok)
        }
        c => Err(format!("{c}: not a command (help lists them)")),
    }
}

/// The `qa` commands: on an online server, the admin's chat commands (the server checks
/// that this player is an admin); offline, done here.
fn qa(a: &Value, here: &mut Here, screens: &mut Screens) -> Result<Value, String> {
    let cmd = a.get("cmd").and_then(Value::as_str).ok_or("cmd is needed")?;
    let s = |k: &str| a.get(k).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string));
    if let Some(chat) = screens.chat.as_mut().filter(|c| c.on) {
        let line = match cmd {
            "give" => format!("/give {} {}", s("item").ok_or("item is needed")?, s("count").unwrap_or_else(|| "1".into())),
            "god" => format!("/god {}", s("on").map_or("", |v| if v == "false" { "off" } else { "on" })),
            "xp" => format!("/xp {}", s("amount").ok_or("amount is needed")?),
            "level" => format!("/level {}", s("level").ok_or("level is needed")?),
            "perk" => format!("/perk {}", s("perk").ok_or("perk is needed")?),
            "line" => s("line").ok_or("line is needed")?,
            "goto" => return Err("goto: an online server moves no player for a client".into()),
            c => return Err(format!("qa {c}: give, god, xp, level, perk or line")),
        };
        let line = if line.starts_with('/') { line } else { format!("/{line}") };
        chat.said.push((nvf_play::chat::GLOBAL, line.trim().to_string()));
        return Ok(json!({ "sent_to_server": line.trim() }));
    }
    match cmd {
        "give" => {
            let item = form_arg(&here.sim, a.get("item"))?;
            let n = a.get("count").and_then(Value::as_i64).unwrap_or(1).clamp(1, 100_000) as i32;
            here.sim.world.add_item(FormId::PLAYER_REF, FormId(item), n).map_err(|e| e.to_string())?;
            Ok(json!({ "gave": hex(item), "count": n }))
        }
        "goto" => {
            let at = [f(a, "x").ok_or("x is needed")?, f(a, "y").ok_or("y is needed")?, f(a, "z").unwrap_or(here.player.feet[2])];
            let hit = here.phys.place_player(at, 60.0, 1000.0);
            Ok(json!({ "placed": at, "ground": hit.is_some() }))
        }
        c => Err(format!("qa {c}: offline only give and goto")),
    }
}

/// What is held, given to the controls; the walk followed.
fn drive(now: f64, dt: f32, bridge: &mut AgentBridge, here: &mut Here, screens: &mut Screens, out: &Out) {
    let playing = *here.state.get() == PlayState::Playing;
    if let Some(h) = bridge.held {
        if now >= h.until {
            bridge.held = None;
        } else if playing {
            (here.intent.forward, here.intent.right, here.intent.walk) = (h.forward, h.right, h.walk);
        }
    }
    if let Some((h, p)) = bridge.turn.filter(|_| playing) {
        here.player.heading = turn_towards(here.player.heading, h, LOOK_RATE * dt);
        here.player.pitch = turn_towards(here.player.pitch, p, LOOK_RATE * dt);
        if heading_delta(here.player.heading, h).abs() < 0.01 && (here.player.pitch - p).abs() < 0.01 {
            bridge.turn = None;
        }
    }
    if let Some(a) = bridge.aim {
        here.control.aiming = a;
    }
    if let Some((on, until)) = bridge.track {
        if now >= until {
            bridge.track = None;
        } else if playing {
            match on {
                Track::Ref(id) => {
                    if let Some(at) = ref_pos(here, id) {
                        let cross = here.control.crosshair;
                        (here.player.heading, here.player.pitch) = nvf_play::control::Crosshair::aim_at(cross.as_ref(), here.player.eye(), at);
                    }
                }
                Track::View(h, p) => (here.player.heading, here.player.pitch) = (h, p),
            }
        }
    }
    if let Some(until) = bridge.fire_until {
        if now >= until {
            bridge.fire_until = None;
        } else {
            here.control.trigger = here.control.weapon_out;
        }
    }
    let Some(w) = bridge.walk.as_mut() else { return };
    if !playing {
        // In a menu or a conversation the player stands: the stuck clock waits too.
        w.seen = (now, here.player.feet);
        return;
    }
    if now < bridge.getting_up {
        w.seen = (now, here.player.feet);
        return;
    }
    if let Some(status) = walk_step(now, dt, w, here, screens, out) {
        bridge.walk = None;
        bridge.task.status = status;
    }
}

/// One frame of a walk: how it ended, if it did.
fn walk_step(now: f64, dt: f32, w: &mut Walk, here: &mut Here, screens: &mut Screens, out: &Out) -> Option<String> {
    let feet = here.player.feet;
    if hdist(feet, w.goal) <= w.within {
        return Some("arrived".into());
    }
    if now - w.started > WALK_SECS {
        return Some(format!("gave up after {WALK_SECS:.0} s, {:.0} units short", hdist(feet, w.goal)));
    }
    if hdist(feet, w.seen.1) > STUCK_UNITS {
        w.seen = (now, feet);
    } else if now - w.seen.0 > STUCK_SECS {
        return Some(format!("stuck at ({:.0}, {:.0}, {:.0}), {:.0} units short ({})", feet[0], feet[1], feet[2], hdist(feet, w.goal), w.note));
    }
    let dir = match w.follower.as_mut().map(|f| f.steer(feet)) {
        Some(Steer::Walk { dir, .. }) => dir,
        Some(Steer::Arrived) => return Some("arrived".into()),
        // Open already: through it.
        Some(Steer::OpenDoor { door, .. }) if out.doors.as_ref().and_then(|d| d.is_open(door)) == Some(true) => {
            if let Some(f) = w.follower.as_mut() {
                f.door_opened();
            }
            return None;
        }
        Some(Steer::OpenDoor { door, .. }) if w.doors => {
            // It may stay shut (a lock): then the walk ends as stuck.
            if w.door_tried.is_none_or(|(d, t)| d != door || now - t > DOOR_SECS) {
                w.door_tried = Some((door, now));
                if let Some(next) = screens.next.as_mut() {
                    next.0 = Some(door);
                }
            }
            return None;
        }
        Some(Steer::OpenDoor { door, .. }) => return Some(format!("door {} on the way: activate it, then walk_to again", hex(door))),
        Some(Steer::Door(d)) => return Some(format!("load door {} on the way: activate it to go through", hex(d.door))),
        Some(Steer::OffPath) | None => {
            w.follower = None;
            let (dx, dy) = (w.goal[0] - feet[0], w.goal[1] - feet[1]);
            let l = (dx * dx + dy * dy).sqrt().max(1e-3);
            [dx / l, dy / l]
        }
    };
    step_along(here, dir, w.walk, dt);
    None
}

/// The keys and the view for one frame's going the way `dir`: turned to it first.
fn step_along(here: &mut Here, dir: [f32; 2], walk: bool, dt: f32) {
    let want = heading_of(dir);
    here.player.heading = turn_towards(here.player.heading, want, TURN_RATE * dt);
    here.player.pitch = turn_towards(here.player.pitch, 0.0, TURN_RATE * dt);
    if heading_delta(here.player.heading, want).abs() < 0.7 {
        (here.intent.forward, here.intent.right, here.intent.walk) = (1.0, 0.0, walk || here.control.sneak);
    }
}

/// An emote is ended before the feet move; one that sits or lies has a moment to get up.
fn get_up(now: f64, bridge: &mut AgentBridge, out: &mut Out) {
    if let Some(is_loop) = bridge.emoting.take() {
        out.emote.write(EmoteAsk::Cancel);
        bridge.getting_up = now + if is_loop { EMOTE_EXIT_SECS } else { 0.2 };
    }
}

/// The place `back` behind and `side` to the right of `feet`, for one going the way
/// `heading` (0 north, clockwise).
fn beside(feet: [f32; 3], heading: f32, back: f32, side: f32) -> [f32; 3] {
    let (s, c) = heading.sin_cos();
    [feet[0] - s * back + c * side, feet[1] - c * back - s * side, feet[2]]
}

/// One frame of `follow`: the way to the place by the player looked for again as it moves,
/// walked at its pace, doors on the way used as E does.
fn keep_by(now: f64, dt: f32, bridge: &mut AgentBridge, here: &mut Here, screens: &mut Screens, out: &mut Out) {
    let Some(mut w) = bridge.follow.take() else { return };
    let status = follow_step(now, dt, &mut w, bridge, here, screens, out);
    bridge.task.status = status;
    bridge.follow = Some(w);
}

fn follow_step(now: f64, dt: f32, w: &mut Follow, bridge: &mut AgentBridge, here: &mut Here, screens: &mut Screens, out: &mut Out) -> String {
    let feet = here.player.feet;
    if *here.state.get() != PlayState::Playing {
        w.seen = (now, feet);
        return "waiting: a menu or a loading screen".into();
    }
    let Some(p) = screens.online.as_ref().and_then(|o| o.agent_view().2.into_iter().find(|p| p.name.eq_ignore_ascii_case(&w.who))) else {
        return format!("{} is not on the server", w.who);
    };
    let there = match p.place {
        nvf_net::net::Place::Interior(c) => Space::Interior(c),
        nvf_net::net::Place::Exterior(c) => Space::World(c),
    };
    let mine = space(&here.loc);
    match w.lead {
        Some((t, at)) if now - t >= 0.25 => {
            let speed = hdist(at, p.feet) / (now - t) as f32;
            // A jump of the player's (a fast travel, a door) is no speed.
            w.speed = if speed > 2000.0 { 0.0 } else { w.speed * 0.4 + speed * 0.6 };
            if speed > LEAD_STANDS && speed < 2000.0 {
                w.heading = heading_of([p.feet[0] - at[0], p.feet[1] - at[1]]);
            }
            w.lead = Some((now, p.feet));
        }
        Some(_) => {}
        None => {
            w.lead = Some((now, p.feet));
            w.heading = p.yaw;
        }
    }
    let same = there == mine;
    let goal = if same { beside(p.feet, w.heading, w.back, w.side) } else { p.feet };
    let d = if same { hdist(feet, goal) } else { f32::INFINITY };
    let stands = w.speed < LEAD_STANDS;
    // By the player already (its place may be inside a wall): near enough while it stands.
    let near = same && stands && w.caught > 0 && hdist(feet, p.feet) < w.back.hypot(w.side) + 120.0;
    if near {
        w.settled = Some(p.feet);
    } else if w.settled.is_some_and(|at| !same || dist(at, p.feet) > FOLLOW_STAND) {
        w.settled = None;
    }
    if d <= FOLLOW_STAND || w.settled.is_some() {
        w.moving = false;
    } else if d > FOLLOW_START || !stands {
        w.moving = true;
    }
    if !w.moving {
        (w.seen, w.caught, w.follower, w.planned.1) = ((now, feet), 0, None, None);
        return format!("by {}", w.who);
    }
    bridge.turn = None;
    get_up(now, bridge, out);
    if now < bridge.getting_up {
        w.seen = (now, feet);
        return "getting up".into();
    }
    // The way, looked for again as the goal moves.
    let to = fnv_nav::Place { space: there, pos: goal };
    let moved = w.planned.1.is_none_or(|g| g.space != there || dist(g.pos, goal) > REPLAN_UNITS);
    if moved && now - w.planned.0 > REPLAN_SECS {
        w.planned = (now, Some(to));
        let params = fnv_nav::PathParams { opens_doors: true, ..Default::default() };
        let from = fnv_nav::Place { space: mine, pos: feet };
        w.follower = here.nav.as_deref().and_then(|nav| {
            // Its place may be off the navmesh: then the player's own.
            nav.graph.find_path(from, to, &params).or_else(|_| nav.graph.find_path(from, fnv_nav::Place { space: there, pos: p.feet }, &params)).ok().map(Follower::new)
        });
    }
    // Not getting on: a jump, then a step aside and a new way.
    if hdist(feet, w.seen.1) > STUCK_UNITS {
        (w.seen, w.caught) = ((now, feet), 0);
    } else if now - w.seen.0 > 1.2 {
        w.seen.0 = now;
        w.caught += 1;
        here.intent.jump = true;
        if w.caught > 1 {
            w.dodge = Some((now + 0.7, if w.caught.is_multiple_of(2) { 1.0 } else { -1.0 }));
            w.planned = (f64::NEG_INFINITY, None);
        }
    }
    if let Some((until, side)) = w.dodge {
        if now < until {
            (here.intent.forward, here.intent.right, here.intent.walk) = (0.3, side, false);
            return format!("caught at ({:.0}, {:.0}, {:.0})", feet[0], feet[1], feet[2]);
        }
        w.dodge = None;
    }
    let tried = |w: &Follow, door: u32| w.door_tried.is_some_and(|(d, t)| d == door && now - t < DOOR_SECS);
    let dir = match w.follower.as_mut().map(|f| f.steer(feet)) {
        Some(Steer::Walk { dir, .. }) => dir,
        Some(Steer::OpenDoor { door, .. }) => {
            let since = w.door_held.filter(|&(d, t)| d == door && now - t < DOOR_FORGET_SECS).map_or(now, |(_, t)| t);
            w.door_held = Some((door, since));
            if out.doors.as_ref().and_then(|d| d.is_open(door)) == Some(true) || now - since > DOOR_GIVE_UP_SECS {
                if let Some(f) = w.follower.as_mut() {
                    f.door_opened();
                }
            } else if !tried(w, door) {
                w.door_tried = Some((door, now));
                if let Some(next) = screens.next.as_mut() {
                    next.0 = Some(door);
                }
            }
            return format!("opens door {}", hex(door));
        }
        Some(Steer::Door(d)) => {
            if !tried(w, d.door) {
                w.door_tried = Some((d.door, now));
                w.planned = (now, None);
                if let Some(next) = screens.next.as_mut() {
                    next.0 = Some(d.door);
                }
            }
            return format!("goes through door {}", hex(d.door));
        }
        Some(Steer::Arrived | Steer::OffPath) | None if !same => return format!("no way to {}", w.who),
        Some(Steer::Arrived | Steer::OffPath) | None => {
            let (dx, dy) = (goal[0] - feet[0], goal[1] - feet[1]);
            let l = (dx * dx + dy * dy).sqrt().max(1e-3);
            [dx / l, dy / l]
        }
    };
    step_along(here, dir, w.speed < LEAD_WALKS && d < FOLLOW_WALK, dt);
    format!("following {}, {:.0} units off", w.who, hdist(feet, p.feet))
}

fn observe(bridge: &AgentBridge, here: &mut Here, screens: &Screens, radius: f32, max: usize) -> Value {
    let feet = here.player.feet;
    let eye = here.player.eye();
    let state = format!("{:?}", here.state.get());
    let loc = *here.loc;
    let cell = match loc.interior {
        Some(c) => json!({ "interior": hex(c), "name": here.play.0.index.cells.get(&c).and_then(|c| c.name.clone().or(c.edid.clone())) }),
        None => json!({ "world": hex(loc.world), "grid": [(feet[0] / 4096.0).floor() as i32, (feet[1] / 4096.0).floor() as i32] }),
    };
    // Near: the activatable references of this cell (an interior) or of the 3 × 3 cells
    // round the player and the world's persistent cell, and those made in play.
    let mut cells: Vec<FormId> = Vec::new();
    match loc.interior {
        Some(c) => cells.push(FormId(c)),
        None => {
            let (gx, gy) = ((feet[0] / 4096.0).floor() as i32, (feet[1] / 4096.0).floor() as i32);
            if let Some(grid) = here.sim.refs.world_grid.get(&FormId(loc.world)) {
                for dx in -1..=1 {
                    for dy in -1..=1 {
                        cells.extend(grid.get(&(gx + dx, gy + dy)).copied());
                    }
                }
            }
            cells.extend(here.sim.refs.world_persistent.get(&FormId(loc.world)).copied());
        }
    }
    let mut ids: Vec<u32> = cells.iter().filter_map(|c| here.sim.refs.by_cell.get(c)).flatten().map(|r| r.0).collect();
    ids.extend(here.sim.world.changed().filter(|(id, s)| here.sim.refs.get(*id).is_none() && s.cell.is_some_and(|c| cells.contains(&c))).map(|(id, _)| id.0));
    ids.sort_unstable();
    ids.dedup();
    let mut near: Vec<(f32, u32, [f32; 3], String, String)> = ids
        .into_iter()
        .filter(|&id| id != FormId::PLAYER_REF.0)
        .filter_map(|id| {
            let at = ref_pos(here, id)?;
            let d = dist(eye, at);
            if d > radius {
                return None;
            }
            let (name, act) = nvf_play::activate::describe(&here.sim, here.play.0.index, id)?;
            Some((d, id, at, name, format!("{act:?}")))
        })
        .collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.truncate(max);
    // The actors: placed ones by their record, those made in play (a spawn, a body of
    // one) by what `describe` says of their base (an actor's is Talk).
    let actor = |sim: &SimState, id: u32, act: &str| sim.refs.get(FormId(id)).map_or(act == "Talk", |r| &r.sig == b"ACHR" || &r.sig == b"ACRE");
    let actors: Vec<u32> = near.iter().filter(|n| actor(&here.sim, n.1, &n.4)).map(|n| n.1).chain([FormId::PLAYER_REF.0]).collect();
    // Health, from the scripts' game (its world swapped in for the reads).
    // Dead by the game's word (a body another player's game killed keeps the health this
    // game last reckoned).
    let health: std::collections::HashMap<u32, (f64, f64, bool, bool)> = match here.script.as_mut().and_then(|s| s.rt.as_mut()) {
        Some(rt) => nvf_play::script::with_world(rt, &mut here.sim, |rt| {
            actors.iter().filter_map(|&id| Some((id, (fnv_game::functions::actor_health(&mut rt.game, FormId(id)).ok()?, rt.game.max_health(FormId(id)), rt.game.is_dead(FormId(id)), id != FormId::PLAYER_REF.0 && fnv_game::rest::hostile_to_player(&mut rt.game, FormId(id)))))).collect()
        }),
        None => Default::default(),
    };
    let near: Vec<Value> = near
        .iter()
        .map(|(d, id, at, name, act)| {
            let mut v = json!({ "ref": hex(*id), "name": name, "action": act, "distance": d.round(), "pos": [at[0].round(), at[1].round(), at[2].round()] });
            if let Some((h, m, dead, hostile)) = health.get(id) {
                let dead = *dead || *h <= 0.0;
                v["health"] = json!(if dead { 0.0 } else { h.round() });
                v["max_health"] = json!(m.round());
                v["dead"] = json!(dead);
                v["hostile"] = json!(*hostile && !dead);
                // A body is searched, not talked to (`describe` knows no deaths).
                if dead && act == "Talk" {
                    v["action"] = json!("Search");
                }
            }
            v
        })
        .collect();
    let (hp, max_hp) = health.get(&FormId::PLAYER_REF.0).map(|h| (h.0, h.1)).unzip();
    // A script's menu (character creation's name, attributes, tag skills and traits, a
    // message box): its code, and what is chosen in those drawn by `nvf_play::chargen`.
    let script_menu = here.script.as_ref().and_then(|s| nvf_play::chargen::open_code(s)).map(|code| {
        use fnv_game::game::menus;
        let kind = match code {
            menus::RACE => "race and looks",
            menus::NAME => "name",
            menus::LOVE_TESTER => "attributes",
            menus::TAG_SKILLS => "tag skills or attributes",
            menus::TRAITS => "traits",
            menus::LEVEL_UP => "level up",
            menus::MESSAGE => "message",
            _ => "other",
        };
        let chosen = screens.chargen.as_ref().and_then(|c| c.progress().map(|(_, p)| format!("{p:?}")));
        json!({ "code": code, "kind": kind, "chosen": chosen })
    });
    // An online game's own attributes window (`nvf_play::special_window`), no script's menu.
    let script_menu = script_menu.or_else(|| {
        let (sheet, row) = screens.special.as_ref()?.view()?;
        let left = sheet.total - sheet.values.iter().sum::<i32>();
        Some(json!({ "code": fnv_game::game::menus::LOVE_TESTER, "kind": "attributes", "values": sheet.values, "points_left": left, "row": row, "keys": "up/down choose, left/right lower/raise, enter is Done once no point is left" }))
    });
    let target = screens.target.as_ref().and_then(|t| t.0.as_ref()).map(|t| json!({ "ref": hex(t.form_id), "name": t.name, "action": format!("{:?}", t.action), "distance": t.distance.round(), "crime": t.crime }));
    let menu = screens.menu.as_ref().and_then(|m| m.0.as_ref()).map(|m| {
        let list = |side: Side| -> Vec<Value> { m.list(side).rows.iter().take(200).enumerate().map(|(i, r)| json!({ "row": i, "item": hex(r.item.0), "name": r.name, "count": r.count, "equipped": r.equipped, "value": r.value, "price": r.price, "quest": r.quest })).collect() };
        let (mode, other) = match m.mode {
            Mode::Inventory => ("inventory".to_string(), None),
            Mode::Container(c) => (format!("container {}", hex(c.0)), Some(list(Side::Container))),
            Mode::Barter(c) => (format!("barter {}", hex(c.0)), Some(list(Side::Container))),
        };
        json!({ "mode": mode, "player": list(Side::Player), "other": other, "how_many_prompt": m.quantity.is_some() })
    });
    let dialogue = here.script.as_ref().and_then(|s| s.rt.as_ref()).and_then(|rt| {
        let conv = rt.game.dialogue.as_ref()?;
        let offers: Vec<Value> = nvf_play::dialogue::offers(&rt.game, &conv.choices).iter().enumerate().map(|(i, o)| json!({ "index": i, "text": o.text, "topic": o.edid, "goodbye": o.goodbye })).collect();
        Some(json!({ "with": hex(conv.actor.0), "name": here.sim.ref_name(Some(&rt.game), conv.actor.0), "saying": nvf_play::dialogue::subtitle(&rt.game, &here.sim), "speaking": conv.line.is_some(), "choices": offers }))
    });
    let messages = screens.corner.as_ref().map(|c| {
        let (taken, texts) = c.recent();
        json!({ "count": taken, "recent": texts })
    });
    let chat = screens.chat.as_ref().filter(|c| c.on).map(|c| {
        let lines: Vec<&(f32, u8, String, String)> = c.heard().collect();
        let from = lines.len().saturating_sub(20);
        lines[from..].iter().map(|(t, ch, who, text)| json!({ "at": t, "channel": if *ch == nvf_play::chat::GLOBAL { "global" } else { "near" }, "from": who, "text": text })).collect::<Vec<_>>()
    });
    let online = screens.online.as_ref().filter(|o| o.is_guest()).map(|o| {
        let (server, heard, others) = o.agent_view();
        let here_place = match loc.interior {
            Some(c) => nvf_net::net::Place::Interior(c),
            None => nvf_net::net::Place::Exterior(loc.world),
        };
        let players: Vec<Value> = others.iter().map(|p| json!({ "name": p.name, "ref": p.actor.map(|a| hex(a.0)), "here": p.place == here_place, "distance": (p.place == here_place).then(|| dist(feet, p.feet).round()), "pos": [p.feet[0].round(), p.feet[1].round(), p.feet[2].round()],
            "heading_deg": p.yaw.to_degrees().rem_euclid(360.0).round(), "pitch_deg": p.pitch.to_degrees().round(),
            "sneaking": p.flags & nvf_net::net::flag::SNEAKING != 0, "weapon_out": p.flags & nvf_net::net::flag::DRAWN != 0, "down": p.flags & nvf_net::net::flag::DOWN != 0 })).collect();
        json!({ "server": server, "connected": heard, "players": players })
    });
    let task = (!bridge.task.kind.is_empty()).then(|| json!({ "kind": bridge.task.kind, "status": bridge.task.status }));
    json!({
        "state": state,
        "player": {
            "pos": [feet[0].round(), feet[1].round(), feet[2].round()],
            "heading_deg": here.player.heading.to_degrees().round(),
            "pitch_deg": here.player.pitch.to_degrees().round(),
            "cell": cell,
            "health": hp.map(f64::round),
            "max_health": max_hp.map(f64::round),
            "sneaking": here.control.sneak,
            "weapon_out": here.control.weapon_out,
            // Down on a server (the respawn screen is up): its lines, as with the keys E
            // and Space; the state stays Playing and the health reads as the server's.
            "down": screens.downed.as_ref().and_then(|d| d.0.as_ref()).map(|d| {
                let (line, under, _) = d.lines();
                json!({ "line": line, "under": under })
            }),
        },
        "target": target,
        "near": near,
        "menu": menu,
        "script_menu": script_menu,
        "dialogue": dialogue,
        "messages": messages,
        "chat": chat,
        "online": online,
        "task": task,
    })
}

fn key_code(name: &str) -> Option<KeyCode> {
    let n = name.trim().to_ascii_lowercase();
    let letters = [
        KeyCode::KeyA, KeyCode::KeyB, KeyCode::KeyC, KeyCode::KeyD, KeyCode::KeyE, KeyCode::KeyF, KeyCode::KeyG, KeyCode::KeyH, KeyCode::KeyI, KeyCode::KeyJ, KeyCode::KeyK, KeyCode::KeyL, KeyCode::KeyM,
        KeyCode::KeyN, KeyCode::KeyO, KeyCode::KeyP, KeyCode::KeyQ, KeyCode::KeyR, KeyCode::KeyS, KeyCode::KeyT, KeyCode::KeyU, KeyCode::KeyV, KeyCode::KeyW, KeyCode::KeyX, KeyCode::KeyY, KeyCode::KeyZ,
    ];
    let digits = [KeyCode::Digit0, KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3, KeyCode::Digit4, KeyCode::Digit5, KeyCode::Digit6, KeyCode::Digit7, KeyCode::Digit8, KeyCode::Digit9];
    let fkeys = [KeyCode::F1, KeyCode::F2, KeyCode::F3, KeyCode::F4, KeyCode::F5, KeyCode::F6, KeyCode::F7, KeyCode::F8, KeyCode::F9, KeyCode::F10, KeyCode::F11, KeyCode::F12];
    let mut chars = n.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_lowercase() {
            return Some(letters[(c as u8 - b'a') as usize]);
        }
        if let Some(d) = c.to_digit(10) {
            return Some(digits[d as usize]);
        }
    }
    if let Some(i) = n.strip_prefix('f').and_then(|s| s.parse::<usize>().ok()).filter(|i| (1..=12).contains(i)) {
        return Some(fkeys[i - 1]);
    }
    Some(match n.as_str() {
        "enter" | "return" => KeyCode::Enter,
        "escape" | "esc" => KeyCode::Escape,
        "tab" => KeyCode::Tab,
        "space" => KeyCode::Space,
        "up" => KeyCode::ArrowUp,
        "down" => KeyCode::ArrowDown,
        "left" => KeyCode::ArrowLeft,
        "right" => KeyCode::ArrowRight,
        "shift" => KeyCode::ShiftLeft,
        "ctrl" | "control" => KeyCode::ControlLeft,
        "alt" => KeyCode::AltLeft,
        "backspace" => KeyCode::Backspace,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A follower's place: behind, and to the right of, the way the player goes.
    #[test]
    fn places_by_a_player() {
        let near = |a: [f32; 3], b: [f32; 3]| dist(a, b) < 0.01;
        assert!(near(beside([0.0; 3], 0.0, 100.0, 50.0), [50.0, -100.0, 0.0]), "north: behind is south, right is east");
        assert!(near(beside([0.0; 3], std::f32::consts::FRAC_PI_2, 100.0, 50.0), [-100.0, -50.0, 0.0]), "east: behind is west, right is south");
    }

    /// The key names the bridge knows.
    #[test]
    fn key_names() {
        assert_eq!(key_code("E"), Some(KeyCode::KeyE));
        assert_eq!(key_code("7"), Some(KeyCode::Digit7));
        assert_eq!(key_code("f12"), Some(KeyCode::F12));
        assert_eq!(key_code("Escape"), Some(KeyCode::Escape));
        assert_eq!(key_code("f13"), None);
        assert_eq!(key_code("nope"), None);
    }
}
