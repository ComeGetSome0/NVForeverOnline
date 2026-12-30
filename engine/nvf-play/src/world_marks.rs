//! Marks drawn on the HUD over points of the world (the fork, the owner's ask of
//! 2026-11-06): the other players' **name tags** (a setting) and **pings**. Built as JAM's
//! world markers (Just Visual Objectives) look: its arrow pointing down at the point, the
//! distance over it and the name over that, in the HUD's colour and JVO's font
//! (`glow_monofonto_medium`, its `_JVOFont` 3), at full strength near the crosshair and
//! fainter away from it [observed: JAM's `menus\prefabs\JVO\JVO.xml`, `_JVOAlphaMult`
//! 0.6 outside `_JVORadiusMax` 0.06; the arrow is its `textures\interface\JVO\JVOClassic.dds`
//! turned half round]. Without JAM the arrow is a small diamond of our own [design]. JAM's
//! own quest markers are its scripts' HUD tiles, not these.
//!
//! - **Name tags** ([`NameTags`], setting `name-tags`, on at first): each other player in
//!   this player's cell or worldspace, its name just over its head ([`tag_point`]: over
//!   the top of its drawn head, at most [`TAG_GAP_MAX`] of the view above it); not through
//!   walls (the owner, 2026-12-06: a ray from the eye to its head against the static
//!   collision, as the NPCs' bars); not drawn while it is off screen. Its health bar shows
//!   while this player is in combat, while it aims at that player, and after it struck
//!   that player ([`OverheadHealth`]).
//!   None for a player in another interior or worldspace (its `here`), so none through a
//!   door. In full up to the setting `name-tag-near` ([`NEAR_DEFAULT`]), then smaller and
//!   fainter, gone at `name-tag-far` ([`FAR_DEFAULT`]) [design: owner 2026-11-09, queue
//!   item 136, "fade away, get smaller and then disappear"; [`tag_fade`]]. On an online
//!   server they are gone by its range at most ([`ServerTagRange`], `nametag-range`,
//!   online-server.md §26.38), and a player sneaking (crouched) has neither tag nor bar.
//! - **Chat bubbles** (the owner, 2026-12-12; online-server.md §26.117): what a player
//!   wrote in the chat (Nearby or Everyone, [`crate::chat`]) stands over its name tag for
//!   [`bubble_secs`], wrapped at [`BUBBLE_WIDTH`], on a dark plate, in the chat's colours;
//!   only where its name tag is (in sight, in range, not sneaking or cloaked, the setting
//!   on). This player's own line, as the server sent it back, over its own body while the
//!   view is third person.
//! - **Pings** (control Ping, C or the mouse's back button [design]): the point under the
//!   crosshair, out to [`PING_REACH`], is marked for every player for [`PING_SECONDS`],
//!   the pinger's name over it, with the thing pinged when it has a name ("Player 2:
//!   Sunny Smiles"); a ping on an actor follows the actor. A player's new ping takes the
//!   place of its last; pinging again within [`PING_UNDO_SECONDS`] near the last takes it
//!   away. A ping off screen stays at the screen's nearest edge (JVO's off-screen
//!   handling 1). On an online server a ping is a party's (the owner, 2026-12-10;
//!   [`crate::online::party`]): only a member of a party pings, the server passes it to
//!   that party alone, and a ping heard any other way is not shown. Off a server the pings
//!   ride the table actions ([`crate::online::minigames::tables::game::PING`], table
//!   [`EVERYONE`]); alone they are this game's only.
//!
//! Log lines: `world marks: ping at (x, y, z)[ on <name>]` and `world marks: <player>
//! pinged …`; `world marks: name tags on/off`.

use crate::online::PlayerId;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use nvf_assets::GameData;

use crate::bindings::{Control, ControlInput};
use crate::online::social::SocialMates;
use crate::online::minigames::tables::{game, Tables, R, W};
use crate::interface::{amber, at, face, plain_font, set_line, u, Face, FONT_FILES};
use crate::settings::{add_setting, Setting};
use crate::sim::SimState;
use crate::{space, Location, PlayState, PlaySet, PlayerCamera};

/// The top of a standing player's head over its feet (game units), for a player whose
/// puppet is not drawn yet [observed: the 2026-11-20 split relay traces, head bone 130
/// over the feet, the head's top 14 over that].
pub const HEAD_HEIGHT: f32 = 144.0;
/// The top of a drawn head over its head bone (game units) [observed: the 2026-11-20 split
/// relay frames and traces, 13.6 and 14.5 units at 250 to 300 units away].
pub const HEAD_TOP: f32 = 14.0;
/// A tag's gap over the top of the head, as far as it is drawn in the world (game units):
/// the look of queue item 137 (24 over the head bone) at a normal distance [design].
pub const OVER_HEAD: f32 = 10.0;
/// The most that gap takes on the screen, as a part of the view's height: close by, or in
/// a split-screen half (its view is half the height, the world drawn as large as on the
/// whole screen), 10 units grew to 115 pixels of a 720-pixel half and the tags stood
/// over the house behind the players [observed: the 2026-11-20 relay frame,
/// online-relay-c-240s.png, players about 150 units away]; 25 pixels of a 720-pixel view
/// [design].
pub const TAG_GAP_MAX: f32 = 0.035;
/// A name tag is in full up to the near distance, then fades and shrinks, gone by the far
/// distance (game units); the settings offer these [design: queue item 136, the parity
/// session's suggestion of about 1500 and 4000].
pub const NEAR_DEFAULT: f32 = 1500.0;
pub const FAR_DEFAULT: f32 = 4000.0;
pub const NEAR_CHOICES: [f32; 7] = [500.0, 1000.0, 1500.0, 2000.0, 3000.0, 4000.0, 6000.0];
pub const FAR_CHOICES: [f32; 7] = [2000.0, 3000.0, 4000.0, 6000.0, 8000.0, 12000.0, 16000.0];
/// How small and faint a tag gets just before it is gone (parts of its size and
/// strength) [design: kept readable to the cutoff; at 0.1 strength a 640x360 laptop run
/// showed nothing at 3500 of 4000 units, queue item 136].
pub const FAR_SCALE: f32 = 0.5;
pub const FAR_ALPHA: f32 = 0.35;
/// Fade steps: a tag is drawn again only when its fade moves a step [design].
const FADE_STEPS: f32 = 20.0;

/// How a name tag `distance` away is drawn: its strength and its size (parts of full),
/// or `None` when it is gone. Eased (smoothstep) between `near` and `far` down to
/// [`FAR_ALPHA`] and [`FAR_SCALE`], then gone; a `far` not past `near` counts as 500 past
/// it [design].
pub fn tag_fade(distance: f32, near: f32, far: f32) -> Option<(f32, f32)> {
    let far = far.max(near + 500.0);
    if distance >= far {
        return None;
    }
    let t = ((distance - near) / (far - near)).clamp(0.0, 1.0);
    let t = t * t * (3.0 - 2.0 * t);
    let step = |v: f32| (v * FADE_STEPS).round() / FADE_STEPS;
    Some((step(1.0 - (1.0 - FAR_ALPHA) * t), step(1.0 - (1.0 - FAR_SCALE) * t)))
}
/// How far the crosshair's ray reaches for a ping (game units) [design: the loaded cells].
pub const PING_REACH: f32 = 40_000.0;
/// How long a ping stays (real seconds) [design].
pub const PING_SECONDS: f32 = 12.0;
/// Pinging again this soon (real seconds) within [`PING_UNDO_RANGE`] of the last ping
/// takes it away [design].
pub const PING_UNDO_SECONDS: f32 = 1.5;
pub const PING_UNDO_RANGE: f32 = 64.0;
/// A ping on an actor marks this far over its feet (game units) [design].
pub const PING_ACTOR_HEIGHT: f32 = 100.0;
/// The table of a table action for every player.
pub const EVERYONE: u32 = u32::MAX;
/// The near-crosshair radius and the strength away from it [observed: JVO.xml
/// `_JVORadiusMax` 0.06 squared against the screen-height-relative offset,
/// `_JVOAlphaMult` 0.6].
const FOCUS_RADIUS: f32 = 0.06;
const AWAY_ALPHA: f32 = 0.6;
/// JVO's arrow and its size in interface units [observed: JVO.xml `_JVOWidthBase` 24,
/// `_JVOHeightBase` 36].
const ARROW: &str = "textures\\interface\\jvo\\jvoclassic.dds";
const ARROW_SIZE: Vec2 = Vec2::new(24.0, 36.0);
/// The off-screen margin, as parts of the screen [observed: JVO.xml `_JVOOffsetWidth`
/// 0.02, `_JVOOffsetHeight` 0.01].
const EDGE: Vec2 = Vec2::new(0.02, 0.01);
/// A distance in feet [observed: JVO's script divides game units by 21.333 for "ft."].
const UNITS_PER_FOOT: f32 = 21.333;

/// The name-tag setting.
#[derive(Resource, Debug, Clone, Copy)]
pub struct NameTags {
    pub on: bool,
    /// The fade's near and far distances (game units, [`tag_fade`]).
    pub near: f32,
    pub far: f32,
}

/// The other players whose name tag is not drawn (their references): a body a camera shot
/// leaves out is not marked there either (the arm-wrestling end view, `match_end`).
#[derive(Resource, Debug, Clone, Default)]
pub struct HiddenTags(pub Vec<u32>);

/// An online server's word on how far the other players' name tags are seen at most (game
/// units; `None` off a server): their fade ends there whatever the setting says
/// ([`mate_tag_range`], online-server.md §26.38).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct ServerTagRange(pub Option<f32>);

/// The near and far distances of the other players' name tags ([`tag_fade`]): the
/// setting's, the far one no further than the server's range and the near one 500 short
/// of that (as [`tag_fade`] wants it) [design].
pub fn mate_tag_range(tags: &NameTags, server: ServerTagRange) -> (f32, f32) {
    match server.0 {
        Some(r) if r < tags.far => (tags.near.min((r - 500.0).max(0.0)), r),
        _ => (tags.near, tags.far),
    }
}

impl Default for NameTags {
    fn default() -> Self {
        NameTags { on: true, near: NEAR_DEFAULT, far: FAR_DEFAULT }
    }
}

fn choice_of(choices: &[f32], v: f32) -> f32 {
    let i = choices.iter().position(|&c| c >= v).unwrap_or(choices.len() - 1);
    crate::settings::choice_part(i, choices.len())
}

fn value_of(choices: &[f32], part: f32) -> f32 {
    choices[crate::settings::choice_index(part, choices.len()).min(choices.len() - 1)]
}

fn units(v: f32) -> String {
    format!("{v:.0} units")
}

/// What a mark is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKind {
    NameTag,
    Ping,
    /// A health bar over an NPC ([`OverheadHealth`]).
    Health,
}

/// A ping as it goes between the games: the place (worldspace, interior 0 for none), the
/// point (game space) and the reference pinged (0 for none).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PingMsg {
    pub world: u32,
    pub interior: u32,
    pub pos: [f32; 3],
    pub target: u32,
    /// Take the sender's ping away instead.
    pub clear: bool,
    /// `target` is an actor: the ping follows it.
    pub actor: bool,
}

impl PingMsg {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = W::default();
        w.u8(1).u8(u8::from(self.clear) | u8::from(self.actor) << 1).u32(self.world).u32(self.interior).f32(self.pos[0]).f32(self.pos[1]).f32(self.pos[2]).u32(self.target);
        w.0
    }

    pub fn decode(b: &[u8]) -> Option<PingMsg> {
        let mut r = R(b);
        if r.u8()? != 1 {
            return None;
        }
        let flags = r.u8()?;
        Some(PingMsg { clear: flags & 1 != 0, actor: flags & 2 != 0, world: r.u32()?, interior: r.u32()?, pos: [r.f32()?, r.f32()?, r.f32()?], target: r.u32()? })
    }

    fn here(&self, loc: &Location) -> bool {
        match loc.interior {
            Some(c) => self.interior == c,
            None => self.interior == 0 && self.world == loc.world,
        }
    }
}

/// A ping shown: whose (a player id, 255 for this game's own when alone), its words, and
/// until when (real seconds).
#[derive(Debug, Clone, PartialEq)]
pub struct Ping {
    pub from: PlayerId,
    pub msg: PingMsg,
    pub label: String,
    pub at: f32,
    pub until: f32,
    /// Its sound was played ([`ping_sound`]).
    pub sounded: bool,
}

/// The pings shown now.
#[derive(Resource, Debug, Default)]
pub struct Pings(pub Vec<Ping>);

impl Pings {
    /// Take `from`'s ping, or away its last (`msg.clear`).
    pub fn take(&mut self, from: PlayerId, msg: PingMsg, label: String, now: f32) {
        self.0.retain(|p| p.from != from);
        if !msg.clear {
            self.0.push(Ping { from, msg, label, at: now, until: now + PING_SECONDS, sounded: false });
        }
    }

    /// Whether a new ping at `pos` by `from` takes away its last instead
    /// ([`PING_UNDO_SECONDS`]).
    pub fn undoes(&self, from: PlayerId, pos: [f32; 3], now: f32) -> bool {
        self.0.iter().any(|p| {
            p.from == from && now - p.at <= PING_UNDO_SECONDS && (0..3).map(|k| (p.msg.pos[k] - pos[k]).powi(2)).sum::<f32>() <= PING_UNDO_RANGE * PING_UNDO_RANGE
        })
    }
}

/// One mark as drawn this frame.
#[derive(Debug, Clone, PartialEq)]
struct Shown {
    kind: MarkKind,
    label: String,
    distance: Option<String>,
    focus: bool,
    /// A name tag's distance fade: its strength and size (1 for pings, [`tag_fade`]).
    fade: (f32, f32),
    /// Its health bar's fill, percent (a player's tag, an NPC's bar).
    health: Option<u8>,
    /// The bar's sizes on the screen as drawn now (none without a bar).
    bar: BarPx,
    /// What the player just wrote in the chat, over its name (a name tag).
    said: Option<Said>,
    /// The player's faction, over its name and under what it wrote (a name tag; the
    /// server's word, `crate::online::factions`, online-server.md §26.123).
    faction: Option<String>,
}

/// A chat bubble as drawn ([`bubble`]).
#[derive(Debug, Clone, PartialEq)]
struct Said {
    text: String,
    /// Written to Everyone (the chat's amber), not Nearby (white).
    global: bool,
    /// Its strength in tenths: 10 until its last [`BUBBLE_FADE`] seconds.
    strength: u8,
}

/// A chat bubble's widest line and most lines (interface units; more is cut, with dots),
/// its plate's edge round the words and its gap over the name [design].
const BUBBLE_WIDTH: f32 = 330.0;
const BUBBLE_LINES: usize = 5;
const BUBBLE_PAD: f32 = 5.0;
const BUBBLE_GAP: f32 = 4.0;
/// A bubble's last seconds, fading [design].
const BUBBLE_FADE: f32 = 1.0;
/// A word longer than this many characters is broken, so a bubble keeps its width.
const BUBBLE_WORD: usize = 24;
/// This player's own head's top over its body's third-person pivot (game units)
/// [design: the pivot is 5 over the eye, `crate::control::BodyView`].
const OWN_HEAD_OVER_PIVOT: f32 = 9.0;

/// How long a chat line of `chars` characters stays over its player's head, seconds: 4
/// for a short one, longer to read a long one, 10 at most [design].
pub fn bubble_secs(chars: usize) -> f32 {
    (3.0 + chars as f32 * 0.08).clamp(4.0, 10.0)
}

/// The bubble of a line said at `at` (this run's real seconds) as drawn at `now`; none
/// once its time is over.
fn bubble(now: f32, (at, channel, text): (f32, u8, &str)) -> Option<Said> {
    let left = at + bubble_secs(text.chars().count()) - now;
    if left <= 0.0 || text.trim().is_empty() {
        return None;
    }
    let strength = ((left / BUBBLE_FADE).clamp(0.0, 1.0) * 10.0).ceil() as u8;
    Some(Said { text: text.trim().to_string(), global: channel == crate::chat::GLOBAL, strength })
}

/// `text` with each word longer than [`BUBBLE_WORD`] characters broken into pieces of
/// that length (a line is wrapped only between words).
fn break_long_words(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    let mut run = 0;
    for c in text.chars() {
        if c.is_whitespace() {
            run = 0;
        } else if run == BUBBLE_WORD {
            out.push(' ');
            run = 0;
        }
        if !c.is_whitespace() {
            run += 1;
        }
        out.push(if c.is_whitespace() { ' ' } else { c });
    }
    out
}

/// A bubble's lines in `font`: wrapped at [`BUBBLE_WIDTH`], at most [`BUBBLE_LINES`] (the
/// last ending in dots when more were cut).
fn bubble_lines(font: &fnv_font::Font, text: &str) -> Vec<fnv_font::Line> {
    let text = break_long_words(text);
    let mut lines = font.lines(&text, Some(BUBBLE_WIDTH));
    lines.retain(|l| !l.glyphs.is_empty());
    if lines.len() > BUBBLE_LINES {
        lines.truncate(BUBBLE_LINES);
        if let Some(last) = lines.pop() {
            lines.extend(font.lines(&format!("{}...", last.text()), None).into_iter().take(1));
        }
    }
    lines
}

/// A bubble's size over its lines (interface units): its width and height with the
/// plate's edge, for lines `line_h` apart.
fn bubble_size(lines: &[fnv_font::Line], line_h: f32) -> Vec2 {
    let w = lines.iter().map(|l| l.width).fold(0.0, f32::max);
    Vec2::new(w + 2.0 * BUBBLE_PAD, lines.len() as f32 * line_h + 2.0 * BUBBLE_PAD)
}

/// The health bars over the NPCs near this player in an online or online game (the owner's
/// online test, 2026-11-28): each drawn actor's reference, the top of its head (its feet
/// and [`HEAD_HEIGHT`], game space) and its health in percent, nearest first, at most
/// [`BARS_MAX`], out to the name tags' far distance; the dead and the other players'
/// puppets (their name tags carry theirs) have none. Read every [`BARS_EVERY`] seconds.
///
/// Over an NPC (the owner, 2026-12-30: "during a fight, and when you look through the right
/// mouse button"; online-server.md §26.309):
/// - that fights this player: hostile, and it knows of this player ([`fights_player`]);
/// - this player struck in the last [`BAR_AFTER_HIT`] seconds, or in this combat
///   (`crate::online::combat_lock`), however long that lasts;
/// - under the crosshair while this player aims (Block held), and [`AIM_LINGER`] more.
///
/// Over another player the same, but that in combat every one in sight has its bar, friend
/// or foe. A cloaked NPC has one only once struck.
///
/// Only while nothing solid stands between the eye and its head (a ray against the static
/// collision); drawn each frame over the actor's drawn body, not over the position read
/// with the bars (the owner, 2026-12-01: bars over every NPC, through walls, jerky).
///
/// Each has its level and name over it and is red, as a foe's crosshair is
/// (online-server.md 26.5; the owner's picture, 2026-12-02).
#[derive(Resource, Default, Debug)]
pub struct OverheadHealth {
    pub actors: Vec<NpcBar>,
    next: f32,
    /// The NPCs (and other players) this player struck, and when (this run's seconds).
    attacked: std::collections::HashMap<u32, f32>,
    /// The actors this player aimed at with Block held, and when last.
    aimed: std::collections::HashMap<u32, f32>,
    /// This player is in combat (`crate::online::combat_lock`).
    fighting: bool,
    /// The other players (their puppets' references) whose heads this player's eye sees
    /// now: only these get a name tag (not through walls).
    mates_seen: std::collections::HashSet<u32>,
}

impl OverheadHealth {
    /// Whether another player's bar is shown (its puppet's reference).
    fn over_player(&self, reference: u32) -> bool {
        self.fighting || self.attacked.contains_key(&reference) || self.aimed.contains_key(&reference)
    }
}

/// One NPC's bar ([`OverheadHealth`]).
#[derive(Debug, Clone, PartialEq)]
pub struct NpcBar {
    pub reference: u32,
    /// The top of its head as last read (game space).
    pub top: [f32; 3],
    /// Percent.
    pub health: u8,
    /// Its level and name ([`bar_label`]).
    pub label: String,
}

/// The line over an NPC's bar: its level and its name; nothing for one with no name.
fn bar_label(level: f64, name: &str) -> String {
    match name.trim() {
        "" => String::new(),
        n => format!("Lvl.{level:.0} {n}"),
    }
}

/// How long a bar stays over an NPC after this player's last hit on it, seconds [design].
pub const BAR_AFTER_HIT: f32 = 20.0;

/// How long a bar stays after this player's aim left its actor, seconds: the crosshair's ray
/// slips between a moving body's parts [design].
pub const AIM_LINGER: f32 = 1.0;

/// How short of the head a ray's hit may be and still count as seeing it (its own head's
/// collision and the bar's height over it), game units [design].
const BAR_WALL_SLACK: f32 = 24.0;

/// An online guest's NPCs' health as the host's world has it, in percent, by reference
/// (nvforever `online::replication`, from the host's actor stream): a guest's own copy of
/// an NPC takes no damage, so its bar is read here first.
#[derive(Resource, Default, Debug)]
pub struct NpcHealthHeard(pub std::collections::HashMap<u32, u8>);

/// [`OverheadHealth`]'s count and pace.
pub const BARS_MAX: usize = 12;
pub const BARS_EVERY: f32 = 0.25;
/// A health bar: a row of [`BAR_SEGMENTS`] upright segments, each [`BAR_SEG`] wide and
/// [`BAR_HEIGHT`] high with a gap of about a unit between them, on a dark plate that shows
/// through the gaps; the segments for the health left lit, the rest dim. Laid out in whole
/// pixels of the screen (no scaling after layout), so each segment's edges are sharp
/// [design: the owner's picture and ask of 2026-12-06, "sector" bars in place of the
/// blurry strip]. [`BAR_GAP`]: the gap under it (interface units).
const BAR_SEGMENTS: u32 = 30;
const BAR_SEG: f32 = 3.0;
const BAR_HEIGHT: f32 = 9.0;
const BAR_GAP: f32 = 3.0;
/// The plate's dark edge round the segments' row, screen pixels.
const BAR_EDGE_PX: u32 = 1;
/// How far the dark copies of a mark's words stand off them (interface units).
const WORD_EDGE: f32 = 1.25;
/// The gap between a bar and the words over it (interface units) [design: the owner,
/// 2026-12-06, "a gap, a little bigger"].
const WORD_GAP: f32 = 6.0;
/// The words over an NPC's bar this much smaller than the players' tags [design: the owner,
/// 2026-12-06]. A scale, not another font: the marks draw the game's font 3 (`plain_font`
/// is only its stand-in when it cannot be read), and the game has no smaller one of it.
const NPC_WORDS: f32 = 0.8;

/// The scale of a mark's words: the distance fade's, and [`NPC_WORDS`] over an NPC's bar.
fn words_scale(shown: &Shown) -> f32 {
    shown.fade.1 * if shown.kind == MarkKind::Health { NPC_WORDS } else { 1.0 }
}

/// Where a mark's words start, up from the bar's top (or the point): [`WORD_GAP`] over a bar.
fn words_start(shown: &Shown) -> f32 {
    if shown.health.is_some() { -WORD_GAP } else { 0.0 }
}

/// A health bar's sizes in the screen's own (physical) pixels, for a scale of
/// `px_per_unit` physical pixels per interface unit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct BarPx {
    seg: u32,
    gap: u32,
    height: u32,
    under: u32,
}

impl BarPx {
    fn at(px_per_unit: f32) -> BarPx {
        let k = px_per_unit.max(0.1);
        BarPx { seg: (BAR_SEG * k).round().max(2.0) as u32, gap: k.floor().max(1.0) as u32, height: (BAR_HEIGHT * k).round().max(4.0) as u32, under: (BAR_GAP * k).round() as u32 }
    }

    /// The segments' row's width.
    fn row(self) -> u32 {
        BAR_SEGMENTS * (self.seg + self.gap) - self.gap
    }

    /// The plate's margin round the row: a gap and the dark edge.
    fn pad(self) -> u32 {
        self.gap + BAR_EDGE_PX
    }

    /// The plate's size.
    fn outer(self) -> UVec2 {
        UVec2::new(self.row() + 2 * self.pad(), self.height + 2 * self.pad())
    }

    /// From the mark's point up to the plate's top (physical pixels).
    fn lift(self) -> u32 {
        self.under + self.outer().y
    }
}

/// How many of the [`BAR_SEGMENTS`] are lit for `health` percent; a live one shows at
/// least one.
fn bar_lit(health: u8) -> u32 {
    let h = u32::from(health.min(100));
    if h == 0 { 0 } else { (h * BAR_SEGMENTS).div_ceil(100).max(1) }
}

/// `c` darker or lighter by `k` (its alpha kept).
fn shade(c: Color, k: f32) -> Color {
    let s = c.to_srgba();
    Color::srgba((s.red * k).min(1.0), (s.green * k).min(1.0), (s.blue * k).min(1.0), s.alpha)
}

/// A box of physical pixels as a node (`sf`: physical pixels per logical one).
fn px_box(left: i32, top: i32, w: u32, h: u32, sf: f32) -> Node {
    Node { position_type: PositionType::Absolute, left: Val::Px(left as f32 / sf), top: Val::Px(top as f32 / sf), width: Val::Px(w as f32 / sf), height: Val::Px(h as f32 / sf), ..default() }
}

/// A segmented health bar ([`BarPx`]) centred on the mark's point, its plate's bottom
/// [`BarPx::under`] over it.
fn bar_nodes(p: &mut ChildSpawnerCommands, bar: BarPx, sf: f32, health: u8, color: Color, alpha: f32) {
    let o = bar.outer();
    let (left, top) = (-((o.x / 2) as i32), -(bar.lift() as i32));
    p.spawn((px_box(left, top, o.x, o.y, sf), BackgroundColor(Color::BLACK.with_alpha(0.8 * alpha))));
    let inner = px_box(left + BAR_EDGE_PX as i32, top + BAR_EDGE_PX as i32, o.x - 2 * BAR_EDGE_PX, o.y - 2 * BAR_EDGE_PX, sf);
    p.spawn((inner, BackgroundColor(Color::srgba(0.10, 0.09, 0.07, 0.85 * alpha))));
    let lit = bar_lit(health);
    let (x0, y0) = (left + bar.pad() as i32, top + bar.pad() as i32);
    // The top third of each lit segment a shade darker, the bottom row of pixels lighter:
    // the picture's light from below.
    let dark = (bar.height / 3).max(1);
    for i in 0..BAR_SEGMENTS {
        let x = x0 + (i * (bar.seg + bar.gap)) as i32;
        if i < lit {
            p.spawn((px_box(x, y0, bar.seg, bar.height, sf), BackgroundColor(color.with_alpha(alpha))));
            p.spawn((px_box(x, y0, bar.seg, dark, sf), BackgroundColor(shade(color, 0.72).with_alpha(alpha))));
            p.spawn((px_box(x, y0 + (bar.height - 1) as i32, bar.seg, 1, sf), BackgroundColor(shade(color, 1.25).with_alpha(alpha))));
        } else {
            p.spawn((px_box(x, y0, bar.seg, bar.height, sf), BackgroundColor(shade(color, 0.28).with_alpha(0.7 * alpha))));
        }
    }
}

/// A mark's root node on the screen.
#[derive(Component)]
struct MarkRoot;

/// On the root of a mark that stands over a head (a name tag, a health bar): whose head,
/// so [`place`] can put it over the body as this frame draws it.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
struct OverHead {
    reference: u32,
    /// Another player (its head bone, [`crate::emotes::MateHeads`]); else an NPC (its
    /// drawn body).
    mate: bool,
    /// The top of the head as [`draw`] had it (game space), for a head no longer found.
    top: [f32; 3],
}

/// [`place`]'s set in `PostUpdate`: what tells where a head is this frame (nvforever
/// `mate_heads.rs`) runs before it.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlaceMarks;

/// The top of an NPC's head for its bar (game space): [`HEAD_HEIGHT`] over its drawn body.
fn body_top(t: &GlobalTransform) -> [f32; 3] {
    let f = space::to_game(t.translation());
    [f[0], f[1], f[2] + HEAD_HEIGHT]
}

/// The marks over heads put where this frame draws those heads (§26.116). [`draw`] runs in
/// `Update` and sees the camera and the bodies as the frame before left them (their
/// `GlobalTransform`s are worked out in `PostUpdate`), so a tag placed there alone stood a
/// frame behind: it slid off its head whenever the view turned or the body moved, the
/// more the faster [observed in the code: the camera's `Transform` is written in
/// `PlaySet::Physics`, `control.rs`]. Here, after the frame's transforms are worked out and
/// before the interface is laid out, each such mark's root is placed again.
fn place(
    cameras: Query<(&Camera, &GlobalTransform), With<PlayerCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    heads: Res<crate::emotes::MateHeads>,
    bodies: Query<(&crate::RefVisual, &GlobalTransform), With<crate::hitvol::ActorBoundsCandidate>>,
    mut roots: Query<(&OverHead, &mut Node), With<MarkRoot>>,
) {
    if roots.is_empty() {
        return;
    }
    let (Ok((cam, ct)), Ok(window)) = (cameras.single(), windows.single()) else { return };
    let size = window.size();
    let sf = window.scale_factor().max(0.1);
    for (over, mut node) in &mut roots {
        let top = if over.mate {
            heads.0.get(&over.reference).map_or(over.top, |h| head_top(Some(h), over.top))
        } else {
            bodies.iter().find(|(v, _)| v.0 == over.reference).map_or(over.top, |(_, t)| body_top(t))
        };
        // Off the screen this frame: left where it was; `draw` takes it away next frame.
        let Some((s, true)) = tag_point(cam, ct, size, top) else { continue };
        let at = root_node(s, size, sf);
        if node.left != at.left || node.top != at.top {
            node.left = at.left;
            node.top = at.top;
        }
    }
}

struct Kit {
    face: Face,
    arrow: Option<Handle<Image>>,
}

pub struct WorldMarksPlugin;

impl Plugin for WorldMarksPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<NameTags>().init_resource::<ServerTagRange>().init_resource::<HiddenTags>().init_resource::<Pings>().add_systems(Update, ping_input.in_set(PlaySet::Input).after(crate::control::read_controls)).add_systems(
            Update,
            (take_pings, ping_sound, overhead_health, draw, trace_tags).chain().in_set(PlaySet::Ui),
        );
        app.init_resource::<OverheadHealth>().init_resource::<NpcHealthHeard>();
        app.add_systems(PostUpdate, place.in_set(PlaceMarks).after(bevy::transform::TransformSystems::Propagate).before(bevy::ui::UiSystems::Layout));
        add_setting(
            app,
            Setting {
                key: "name-tags",
                group: "Online",
                label: "Player name tags",
                note: "On: the other players' names are shown over their heads while nothing solid stands between. Off: not shown.",
                switches: "",
                get: |w| w.resource::<NameTags>().on,
                set: |w, on| {
                    info!("world marks: name tags {}", if on { "on" } else { "off" });
                    w.resource_mut::<NameTags>().on = on;
                },
                slider: None,
            },
        );
        add_setting(
            app,
            Setting::slider(
                "name-tag-near",
                "Online",
                "Name tags fade from",
                "A player's name tag is in full up to this distance, then fades and shrinks.",
                crate::settings::Slider::choice(
                    NEAR_CHOICES.len(),
                    |w| choice_of(&NEAR_CHOICES, w.resource::<NameTags>().near),
                    |w, v| {
                        let near = value_of(&NEAR_CHOICES, v);
                        info!("world marks: name tags fade from {near:.0} units");
                        w.resource_mut::<NameTags>().near = near;
                    },
                    |v| units(value_of(&NEAR_CHOICES, v)),
                ),
            ),
        );
        add_setting(
            app,
            Setting::slider(
                "name-tag-far",
                "Online",
                "Name tags gone at",
                "A player's name tag is gone at this distance (at least 500 units past where it starts to fade).",
                crate::settings::Slider::choice(
                    FAR_CHOICES.len(),
                    |w| choice_of(&FAR_CHOICES, w.resource::<NameTags>().far),
                    |w, v| {
                        let far = value_of(&FAR_CHOICES, v);
                        info!("world marks: name tags gone at {far:.0} units");
                        w.resource_mut::<NameTags>().far = far;
                    },
                    |v| units(value_of(&FAR_CHOICES, v)),
                ),
            ),
        );
    }
}

/// What a ping changes: the pings, the tables, this player's party and the corner's lines.
type PingState<'w> = (ResMut<'w, Pings>, ResMut<'w, Tables>, Option<ResMut<'w, crate::online::party::PartyState>>, Option<ResMut<'w, crate::corner_messages::CornerMessages>>);

/// This game's player pings what is under the crosshair.
#[allow(clippy::too_many_arguments)]
fn ping_input(
    input: ControlInput,
    state: Res<State<PlayState>>,
    real: Res<Time<Real>>,
    player: Option<Res<crate::player::Player>>,
    control: Option<Res<crate::control::PlayerControl>>,
    phys: Option<ResMut<crate::phys::PhysState>>,
    loc: Option<Res<Location>>,
    sim: Option<Res<SimState>>,
    script: Option<Res<crate::script::ScriptState>>,
    (mut pings, mut tables, mut party, mut corner): PingState,
) {
    if *state.get() != PlayState::Playing || !input.just_pressed(Control::Ping) {
        return;
    }
    // On a server a ping is a party's: none outside one.
    let server = party.as_deref().is_some_and(|p| p.on);
    if server && !party.as_deref().is_some_and(|p| p.in_party()) {
        info!("world marks: ping: not in a party");
        if let Some(c) = corner.as_mut() {
            c.push("Pings are for your party. Invite a player first.".to_string().into());
        }
        return;
    }
    let (Some(player), Some(mut phys), Some(loc)) = (player, phys, loc) else { return };
    let crosshair = control.as_deref().and_then(|c| c.crosshair);
    let (eye, dir) = crate::control::Crosshair::ray(crosshair.as_ref(), player.eye(), player.look_dir());
    let mut filter = fnv_phys::Filter::default();
    filter.exclude_layers.insert(fnv_phys::layers::TRIGGER);
    let Some(hit) = phys.ray(eye, dir, PING_REACH, filter) else {
        info!("world marks: ping: nothing under the crosshair within {PING_REACH} units");
        return;
    };
    let (target, actor) = match hit.owner {
        fnv_phys::Owner::Ref { form_id, .. } => (form_id, false),
        fnv_phys::Owner::Actor { form_id, .. } => (form_id, true),
        _ => (0, false),
    };
    let now = real.elapsed_secs();
    let me = tables.me.filter(|_| tables.on).unwrap_or(255);
    let mut msg = PingMsg { world: loc.world, interior: loc.interior.unwrap_or(0), pos: hit.point, target, clear: false, actor };
    msg.clear = pings.undoes(me, hit.point, now);
    let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    let thing = sim.as_deref().filter(|_| target != 0).and_then(|s| s.ref_name(game, target)).map(str::to_string);
    if msg.clear {
        info!("world marks: ping taken away");
    } else {
        let [x, y, z] = hit.point;
        info!("world marks: ping at ({x:.0}, {y:.0}, {z:.0}){}", thing.as_deref().map(|t| format!(" on {t}")).unwrap_or_default());
    }
    let name = "You";
    pings.take(me, msg, label(name, thing.as_deref()), now);
    match party.as_deref_mut().filter(|_| server) {
        Some(p) => p.out.push(crate::online::party::Ask::Ping(msg.encode())),
        None => tables.send(EVERYONE, game::PING, msg.encode()),
    }
}

/// Each new ping in this player's place is heard from its direction: the Pip-Boy radio's
/// "signal found" (`UIRadioSignalFound`) [design: the owner's ask of 2026-11-06; the base
/// game has no sound for a custom map marker, observed: no such SOUN in FalloutNV.esm].
/// An interface sound plays flat; this one is panned toward the ping
/// (`crate::sfx::Sfx::placed_2d`), at its record's level at any distance. Behind and in
/// front sound alike (the engine's panning is left and right).
fn ping_sound(
    mut pings: ResMut<Pings>,
    loc: Option<Res<Location>>,
    sfx: Option<ResMut<crate::sfx::Sfx>>,
    player: Option<Res<crate::player::Player>>,
    mut out: MessageWriter<crate::sfx::PlaySound>,
    mut sound: Local<Option<Option<fnv_sim::FormId>>>,
) {
    let (Some(loc), Some(mut sfx)) = (loc, sfx) else { return };
    let sound = *sound.get_or_insert_with(|| {
        let id = sfx.forms.sounds.iter().find(|(_, s)| s.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(PING_SOUND))).map(|(id, _)| *id);
        match id {
            Some(id) => {
                sfx.placed_2d.insert(id);
            }
            None => info!("world marks: no {PING_SOUND} in the load order: pings are silent"),
        }
        id
    });
    for p in pings.0.iter_mut().filter(|p| !p.sounded) {
        p.sounded = true;
        let Some(s) = sound.filter(|_| p.msg.here(&loc)) else { continue };
        let [l, r] = player.as_deref().map_or([1.0, 1.0], |pl| crate::sfx::pan_gains(pl.eye(), pl.heading, p.msg.pos));
        info!("world marks: ping heard from ({:.0}, {:.0}, {:.0}), left {l:.2} right {r:.2}", p.msg.pos[0], p.msg.pos[1], p.msg.pos[2]);
        out.write(crate::sfx::PlaySound { sound: s, at: Some(p.msg.pos) });
    }
}

/// The ping's sound's SOUN ([`ping_sound`]).
pub const PING_SOUND: &str = "UIRadioSignalFound";

fn label(who: &str, thing: Option<&str>) -> String {
    match thing.filter(|t| !t.is_empty()) {
        Some(t) => format!("{who}: {t}"),
        None => who.to_string(),
    }
}

/// The other players' pings, and the end of old ones.
fn take_pings(real: Res<Time<Real>>, mut pings: ResMut<Pings>, mut tables: ResMut<Tables>, sim: Option<Res<SimState>>, script: Option<Res<crate::script::ScriptState>>, mut party: Option<ResMut<crate::online::party::PartyState>>) {
    let now = real.elapsed_secs();
    let mut actions = tables.take_actions(game::PING);
    // On a server only the party's pings count, as the server passed them on; a ping sent
    // to everyone as a table action is some other build's and is not shown.
    if let Some(p) = party.as_deref_mut().filter(|p| p.on) {
        actions = std::mem::take(&mut p.pings_in).into_iter().filter(|(from, _)| p.is_member(*from)).map(|(from, blob)| (from, EVERYONE, blob)).collect();
        // A player no longer in the party takes its ping along.
        let me = tables.me.filter(|_| tables.on).unwrap_or(255);
        if pings.0.iter().any(|g| g.from != me && !p.is_member(g.from)) {
            pings.0.retain(|g| g.from == me || p.is_member(g.from));
        }
        if !p.in_party() && !pings.0.is_empty() {
            pings.0.clear();
        }
    }
    let game = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game);
    for (from, table, blob) in actions {
        let Some(msg) = PingMsg::decode(&blob).filter(|_| table == EVERYONE) else { continue };
        let thing = sim.as_deref().filter(|_| msg.target != 0).and_then(|s| s.ref_name(game, msg.target)).map(str::to_string);
        // A member far away is in no list of the players near: the party names it.
        let name = party.as_deref().and_then(|p| p.name(from)).map_or_else(|| tables.name(from), str::to_string);
        if msg.clear {
            info!("world marks: {name} took its ping away");
        } else {
            let [x, y, z] = msg.pos;
            info!("world marks: {name} pinged ({x:.0}, {y:.0}, {z:.0}){}", thing.as_deref().map(|t| format!(" on {t}")).unwrap_or_default());
        }
        pings.take(from, msg, label(&name, thing.as_deref()), now);
    }
    if pings.0.iter().any(|p| p.until <= now) {
        pings.0.retain(|p| p.until > now);
    }
}

/// Where a point of the world is on a `size` screen, as parts of it from the top left, and
/// whether it is in front of the camera.
pub(crate) fn on_screen(cam: &Camera, t: &GlobalTransform, size: Vec2, p: [f32; 3]) -> Option<(Vec2, bool)> {
    let world = space::to_bevy(p);
    let ndc = cam.world_to_ndc(t, world).into_iter().next()?;
    let in_front = ndc.z > 0.0 && ndc.z < 1.0;
    let mut s = Vec2::new((ndc.x + 1.0) / 2.0, (1.0 - ndc.y) / 2.0);
    if !in_front {
        // Behind the camera: mirrored, so it lands on the side it is on (as WorldToScreen,
        // `fnv_game::nvse_jam`), pushed past the nearest edge.
        let d = Vec2::splat(0.5) - s;
        let m = d.x.abs().max(d.y.abs()).max(1e-6);
        s = Vec2::splat(0.5) + d * if m < 0.5 { 0.505 / m } else { 1.0 };
    }
    let _ = size;
    Some((s, in_front))
}

/// The play state and the Pip-Boy (full and glance), which hide the marks.
/// What [`draw`] marks: the pings, the NPCs' bars and the drawn bodies they go over.
type MarkSources<'w, 's> = (Res<'w, Pings>, Res<'w, OverheadHealth>, Query<'w, 's, (&'static crate::RefVisual, &'static GlobalTransform), With<crate::hitvol::ActorBoundsCandidate>>);

/// What [`overhead_health`] reads for whom a bar goes over and whether it is seen: the
/// player's hits, the collision, the player's eye, and what it aims at.
type BarSight<'w> = (Option<ResMut<'w, crate::combat::HitFeedback>>, Option<ResMut<'w, crate::phys::PhysState>>, Option<Res<'w, crate::player::Player>>, (Option<Res<'w, crate::control::PlayerControl>>, Option<Res<'w, crate::hud_target::AimedActor>>));

type PlayAndPipBoy<'w> = (Res<'w, State<PlayState>>, Option<Res<'w, crate::pipboy::PipBoy>>, Option<Res<'w, crate::pipboy::glance::Glance>>);

/// The name tags' switches: on, the hidden ones, and the drinking contest's screen and
/// win shot, which hide them.
type TagParams<'w> = (Res<'w, NameTags>, Res<'w, ServerTagRange>, Res<'w, HiddenTags>, Option<Res<'w, crate::drink_contest::DrinkScreen>>, Option<Res<'w, crate::drink_world::DrinkWorld>>, ChatSaid<'w>, Option<Res<'w, crate::online::factions::Factions>>);

/// What the chat bubbles read: the chat's lines and the clock they are timed by, and this
/// player's own view and body (its own bubble, in third person).
type ChatSaid<'w> = (Option<Res<'w, crate::chat::ChatBox>>, Res<'w, Time<Real>>, Option<Res<'w, crate::control::PlayerControl>>, Option<Res<'w, crate::control::BodyView>>);

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    (tags, range, hidden, drink, stage, (chat, real, control, body), factions): TagParams,
    (pings, bars, bodies): MarkSources,
    mates: Res<SocialMates>,
    heads: Res<crate::emotes::MateHeads>,
    loc: Option<Res<Location>>,
    sim: Option<Res<SimState>>,
    (state, pipboy, glance): PlayAndPipBoy,
    cameras: Query<(&Camera, &GlobalTransform), With<PlayerCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    data: Option<Res<GameData>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    mut images: ResMut<Assets<Image>>,
    mut zone: ResMut<crate::safe_zone::SafeZone>,
    mut kit: Local<Option<Kit>>,
    mut last: Local<Vec<(Shown, Entity)>>,
) {
    // Not over a menu: the paused ones leave `Playing`; the Pip-Boy up over a running game
    // (online's live Pip-Boy, the glance) hides them too, as JVO hides its own on
    // `MenuMode` [design: owner's playtest 2026-11-06, marks drew over the Pip-Boy].
    let playing = matches!(*state.get(), PlayState::Playing) && !crate::reticle::pipboy_hides_crosshair(pipboy.as_deref(), glance.as_deref());
    let (Some(loc), Ok((cam, ct)), Ok(window)) = (loc.as_deref(), cameras.single(), windows.single()) else {
        for (_, e) in last.drain(..) {
            commands.entity(e).despawn();
        }
        return;
    };
    let size = window.size();
    let sf = window.scale_factor().max(0.1);
    // Physical pixels per interface unit, as `u` sizes them (960 units: the view's height).
    let ppu = window.physical_height() as f32 * crate::interface::unit_scale() / 960.0;
    let eye = ct.translation();
    let mut want: Vec<(Shown, Vec2, Option<OverHead>)> = Vec::new();
    if playing {
        let focus = |s: Vec2| {
            let d = Vec2::new((s.x - 0.5) * size.x / size.y.max(1.0), s.y - 0.5);
            d.length_squared() <= FOCUS_RADIUS * FOCUS_RADIUS
        };
        // Not over the drinking contest's screen (its roster names the drinkers; a tag lay
        // over its result banner, parity 2026-11-12), nor under its win shot, which outlasts
        // the loser's screen by a moment.
        let contest = drink.as_deref().is_some_and(|d| d.0.is_some()) || stage.as_deref().is_some_and(|w| w.stage.is_some());
        if tags.on && !contest {
            let chat = chat.as_deref().filter(|c| c.on);
            let now = real.elapsed_secs();
            // Only the players this one sees (not through walls, not sneaking,
            // `overhead_health`), out to the server's range at most.
            let (near, far) = mate_tag_range(&tags, *range);
            for m in mates.mates.iter().filter(|m| m.here && !m.lost && !m.cloaked && !hidden.0.contains(&m.reference) && bars.mates_seen.contains(&m.reference)) {
                // Over its drawn head (queue item 137; seated on furniture too); its feet
                // until its puppet is drawn.
                let top = head_top(heads.0.get(&m.reference), m.feet);
                let Some(fade) = tag_fade(space::to_bevy(top).distance(eye), near, far) else { continue };
                let Some((s, true)) = tag_point(cam, ct, size, top) else { continue };
                if !(0.0..=1.0).contains(&s.x) || !(0.0..=1.0).contains(&s.y) {
                    continue;
                }
                // Its bar in combat, aimed at or struck; none over a dead player (§26.115).
                let health = mate_bar(m, bars.over_player(m.reference));
                let bar = if health.is_some() { BarPx::at(ppu * fade.1) } else { BarPx::default() };
                // What it just wrote in the chat, over its name.
                let said = chat.and_then(|c| c.said_by(&m.name)).and_then(|line| bubble(now, line));
                // Its faction over its name (§26.123).
                let faction = factions.as_deref().and_then(|f| f.tag(m.id));
                want.push((Shown { kind: MarkKind::NameTag, label: m.name.clone(), distance: None, focus: focus(s), fade, health, bar, said, faction }, s, Some(OverHead { reference: m.reference, mate: true, top })));
            }
            // This player's own line, as the server sent it back, over its own body while
            // its view is third person (no name: only the bubble).
            let own = chat.and_then(|c| c.own()).and_then(|line| bubble(now, line));
            let pivot = body.as_deref().and_then(|b| b.pivot).filter(|_| control.as_deref().is_some_and(|c| c.own_third_person() && c.third_person_view()));
            if let (Some(said), Some(p)) = (own, pivot) {
                let top = [p[0], p[1], p[2] + OWN_HEAD_OVER_PIVOT];
                if let Some((s, true)) = tag_point(cam, ct, size, top) {
                    if (0.0..=1.0).contains(&s.x) && (0.0..=1.0).contains(&s.y) {
                        // Over a head, so not moved off the HUD's pieces (§26.116); no
                        // puppet has reference 0, so `place` keeps it over this point.
                        want.push((Shown { kind: MarkKind::NameTag, label: String::new(), distance: None, focus: true, fade: (1.0, 1.0), health: None, bar: BarPx::default(), said: Some(said), faction: None }, s, Some(OverHead { reference: 0, mate: true, top })));
                    }
                }
            }
            // The NPCs' bars, over each one's drawn body this frame (the bars' own read is
            // a quarter second old: drawn there, they jerked behind it).
            for bar in &bars.actors {
                let top = bodies.iter().find(|(v, _)| v.0 == bar.reference).map_or(bar.top, |(_, t)| body_top(t));
                // One aimed at in full however far: a scope reaches past the tags' range.
                let fade = if bars.aimed.contains_key(&bar.reference) { Some((1.0, 1.0)) } else { tag_fade(space::to_bevy(top).distance(eye), tags.near, tags.far) };
                let Some(fade) = fade else { continue };
                let Some((s, true)) = tag_point(cam, ct, size, top) else { continue };
                if !(0.0..=1.0).contains(&s.x) || !(0.0..=1.0).contains(&s.y) {
                    continue;
                }
                want.push((Shown { kind: MarkKind::Health, label: bar.label.clone(), distance: None, focus: focus(s), fade, health: Some(bar.health), bar: BarPx::at(ppu * fade.1), said: None, faction: None }, s, Some(OverHead { reference: bar.reference, mate: false, top })));
            }
        }
        for p in pings.0.iter().filter(|p| p.msg.here(loc)) {
            let followed = sim.as_deref().filter(|_| p.msg.target != 0).filter(|_| p.msg.actor).and_then(|s| s.world.peek(fnv_sim::FormId(p.msg.target))).map(|r| [r.pos[0], r.pos[1], r.pos[2] + PING_ACTOR_HEIGHT]);
            let at = followed.unwrap_or(p.msg.pos);
            let Some((s, _)) = on_screen(cam, ct, size, at) else { continue };
            let s = Vec2::new(s.x.clamp(EDGE.x, 1.0 - EDGE.x), s.y.clamp(EDGE.y, 1.0 - EDGE.y));
            let feet = (space::to_bevy(at).distance(eye) / UNITS_PER_FOOT).round() as i64;
            want.push((Shown { kind: MarkKind::Ping, label: p.label.clone(), distance: Some(format!("{feet} ft")), focus: focus(s), fade: (1.0, 1.0), health: None, bar: BarPx::default(), said: None, faction: None }, s, None));
        }
    }
    let bc = crate::interface::bc_supported(formats.as_deref());
    if !want.is_empty() && kit.is_none() {
        let face = face(FONT_FILES[2], plain_font(20.0, 10.0), data.as_deref(), &mut images, bc);
        let arrow = data.as_deref().and_then(|d| crate::interface::texture(ARROW, d, &mut images, bc)).map(|(h, _)| h);
        info!("world marks: {}", if arrow.is_some() { "JAM's JVO arrow found: pings use it" } else { "no JVO arrow in the load order: pings use a diamond" });
        *kit = Some(Kit { face, arrow });
    }
    // Off the HUD's pieces (`crate::safe_zone`): each ping's box over its point. A name tag
    // or a health bar is not moved: it says whose head it is over, and moved off a piece of
    // the HUD (the chat, the prompt and the target's meter at the crosshair, a corner
    // message) it stood beside the body or over another one (the owner, 2026-12-12: bars
    // and names "slide off somewhere"; §26.116).
    if want.iter().any(|(_, _, over)| over.is_none()) {
        zone.want();
    }
    if let Some(kit) = kit.as_ref() {
        for (shown, s, _) in want.iter_mut().filter(|(_, _, over)| over.is_none()) {
            let area = mark_box(kit, shown, sf);
            let p = *s * size;
            let d = zone.clear(Rect { min: p + area.min, max: p + area.max });
            *s = (p + d) / size;
        }
    }
    let kept = want.len().min(last.len());
    for (_, e) in last.drain(kept..) {
        commands.entity(e).despawn();
    }
    if want.is_empty() {
        return;
    }
    let Some(kit) = kit.as_ref() else { return };
    for (k, (shown, s, over)) in want.iter().enumerate() {
        // Only moved: its root placed again; only the marks that changed are made again.
        let mut said_before = None;
        if let Some((was, e)) = last.get(k) {
            if was == shown {
                commands.entity(*e).insert(root_node(*s, size, sf));
                // Whose head it is over may change with the mark's look the same.
                if let Some(over) = over {
                    commands.entity(*e).insert(*over);
                }
                continue;
            }
            said_before = was.said.as_ref().map(|b| b.text.clone());
            commands.entity(*e).despawn();
        }
        if let Some(b) = shown.said.as_ref().filter(|b| said_before.as_deref() != Some(b.text.as_str())) {
            info!("world marks: chat bubble over {}: {}", if shown.label.is_empty() { "this player" } else { shown.label.as_str() }, b.text);
        }
        let alpha = if shown.focus { 1.0 } else { AWAY_ALPHA } * shown.fade.0;
        // An NPC's bar in the hostile red; the players' tags and pings in the HUD's colour.
        let color = if shown.kind == MarkKind::Health { crate::reticle::crime_colour() } else { amber(255.0) }.with_alpha(alpha);
        let line_h = kit.face.font.size.max(16.0);
        let base = crate::interface::line_base(&kit.face);
        // The root unscaled, so the bar keeps to whole pixels; the words and the arrow in a
        // child scaled by the distance fade, from the bar's top (or the point) up.
        let root = commands.spawn((MarkRoot, crate::safe_zone::SafeZoneIgnore, root_node(*s, size, sf), GlobalZIndex(3))).id();
        if let Some(over) = over {
            commands.entity(root).insert(*over);
        }
        match last.get_mut(k) {
            Some(l) => *l = (shown.clone(), root),
            None => last.push((shown.clone(), root)),
        }
        // The bar at full strength but for the distance fade (the dimming away from the
        // crosshair made it murky, the owner 2026-12-06).
        let bar_color = color.with_alpha(1.0);
        commands.entity(root).with_children(|p| {
            let mut lift = 0.0;
            if let Some(h) = shown.health {
                bar_nodes(p, shown.bar, sf, h, bar_color, shown.fade.0);
                lift = -(shown.bar.lift() as f32) / sf;
            }
            let words = Node { position_type: PositionType::Absolute, left: Val::Px(0.0), top: Val::Px(lift), width: Val::Px(0.0), height: Val::Px(0.0), ..default() };
            p.spawn((words, UiTransform::from_scale(Vec2::splat(words_scale(shown))))).with_children(|p| {
            let mut top = words_start(shown);
            if shown.kind == MarkKind::Ping {
                top -= ARROW_SIZE.y;
                match &kit.arrow {
                    Some(h) => {
                        p.spawn((
                            at(-ARROW_SIZE.x / 2.0, top, ARROW_SIZE.x, ARROW_SIZE.y),
                            ImageNode { color, image_mode: NodeImageMode::Stretch, ..ImageNode::new(h.clone()) },
                            UiTransform::from_rotation(Rot2::radians(std::f32::consts::PI)),
                        ));
                    }
                    None => {
                        let side = 14.0;
                        p.spawn((
                            at(-side / 2.0, -side * 1.3, side, side),
                            BackgroundColor(color),
                            UiTransform::from_rotation(Rot2::radians(std::f32::consts::FRAC_PI_4)),
                        ));
                        top = -side * 2.2;
                    }
                }
            }
            for text in shown.distance.iter().chain(std::iter::once(&shown.label)).chain(shown.faction.iter()).filter(|t| !t.trim().is_empty()) {
                let Some(line) = kit.face.font.lines(text.trim(), None).into_iter().next() else { continue };
                top -= line_h;
                // With a bar, dark edges: read against a bright sky.
                if shown.health.is_some() {
                    for d in [-WORD_EDGE, WORD_EDGE] {
                        set_line(p, &kit.face, &line, -line.width / 2.0 + d, top + base + d, Color::BLACK.with_alpha(alpha));
                    }
                }
                set_line(p, &kit.face, &line, -line.width / 2.0, top + base, color);
            }
            // The chat bubble over the name: a dark plate, the lines centred on it, at
            // full strength wherever the crosshair is (it is there to be read).
            if let Some(said) = &shown.said {
                let lines = bubble_lines(&kit.face.font, &said.text);
                let a = shown.fade.0 * f32::from(said.strength) / 10.0;
                let size = bubble_size(&lines, line_h);
                let bottom = top - BUBBLE_GAP;
                p.spawn((at(-size.x / 2.0, bottom - size.y, size.x, size.y), BackgroundColor(Color::BLACK.with_alpha(0.55 * a))));
                let c = if said.global { Color::srgba(1.0, 0.75, 0.3, a) } else { Color::srgba(1.0, 1.0, 1.0, a) };
                let mut y = bottom - size.y + BUBBLE_PAD;
                for line in &lines {
                    set_line(p, &kit.face, line, -line.width / 2.0, y + base, c);
                    y += line_h;
                }
            }
            });
        });
    }
}

/// Whether an NPC fights this player. A player's game runs no actor's AI, so there it is the
/// server's word: the NPC is hostile (`Game::online_hostile`) and knows of this player
/// (`Detections::server_word`, online-server.md §26.252). A game that runs its own world
/// asks its combat target.
fn fights_player(g: &fnv_game::Game, id: fnv_sim::FormId) -> bool {
    match &g.detection.server_word {
        Some(knows) => knows.contains(&id) && g.online_hostile.contains(&id),
        None => !g.is_remote_client && g.awareness.get(id).and_then(|a| a.combat_target()).is_some_and(|(t, _)| t == fnv_sim::FormId::PLAYER_REF),
    }
}

/// Cloaked (a Stealth Boy, a nightkin): the test of the red crosshair's tweak
/// (`crate::hud_target`).
fn cloaked(g: &mut fnv_game::Game, id: fnv_sim::FormId) -> bool {
    [fnv_game::detection::INVISIBILITY, fnv_game::detection::CHAMELEON].iter().any(|&v| fnv_game::functions::actor_value_capped(g, id, v) >= 1.0)
}

/// The health on another player's bar: only when it is to be `shown`
/// ([`OverheadHealth::over_player`]), only while its health is known, and never while it is
/// dead (its body lies there with its name alone; owner, 2026-12-12, online-server.md
/// §26.115).
fn mate_bar(m: &crate::online::social::Mate, shown: bool) -> Option<u8> {
    Some(m.health).filter(|&h| h <= 100 && shown && !m.down)
}

/// [`OverheadHealth`] read again (module notes): in an online or online game, with the name
/// tags on.
#[allow(clippy::too_many_arguments)]
pub(crate) fn overhead_health(
    time: Res<Time>,
    tags: Res<NameTags>,
    mates: Res<SocialMates>,
    mut bars: ResMut<OverheadHealth>,
    heard: Res<NpcHealthHeard>,
    mut script: Option<ResMut<crate::script::ScriptState>>,
    sim: Option<ResMut<SimState>>,
    drawn: Query<&crate::RefVisual, (With<crate::hitvol::ActorBoundsCandidate>, Without<crate::DrawOnly>)>,
    mut told: Local<Vec<(PlayerId, u8)>>,
    heads: Res<crate::emotes::MateHeads>,
    (feedback, mut phys, player, (control, crosshair)): BarSight,
) {
    let now = time.elapsed_secs();
    // The NPCs this player struck (`crate::combat`), each frame so none is missed.
    if let Some(mut f) = feedback {
        for t in std::mem::take(&mut f.struck) {
            bars.attacked.insert(t.0, now);
        }
    }
    // In combat its bars stay to the end of it (§26.309).
    let fighting = mates.me.is_some() && crate::online::combat_lock::left().is_some();
    if fighting != bars.fighting {
        info!("world marks: {}", if fighting { "in combat: bars over the other players in sight" } else { "combat over: bars only over whom this player struck lately or aims at" });
        bars.fighting = fighting;
    }
    bars.attacked.retain(|_, at| fighting || now - *at <= BAR_AFTER_HIT);
    bars.aimed.retain(|_, at| now - *at <= AIM_LINGER);
    if let Some(r) = crosshair.and_then(|c| c.0).filter(|_| control.is_some_and(|c| c.aiming)) {
        // One newly aimed at has its bar at once, not at the next read.
        if bars.aimed.insert(r, now).is_none() {
            bars.next = 0.0;
        }
    }
    // A dead player's attacker starts anew: no bar over it as it respawns (§26.115).
    for m in mates.mates.iter().filter(|m| m.down) {
        bars.attacked.remove(&m.reference);
    }
    if now < bars.next {
        return;
    }
    // The other players' health as their states tell it (their bars), when it changes.
    let mine: Vec<(PlayerId, u8)> = mates.mates.iter().map(|m| (m.id, m.health)).collect();
    // Logged when a player comes or goes, or its health becomes told or untold.
    let known = |v: &[(PlayerId, u8)]| v.iter().map(|(id, h)| (*id, *h <= 100)).collect::<Vec<_>>();
    if known(&told) != known(&mine) {
        info!("world marks: the other players' health bars: {}", mine.iter().map(|(id, h)| format!("player {} {}", id + 1, if *h <= 100 { format!("{h}%") } else { "not told".into() })).collect::<Vec<_>>().join(", "));
    }
    *told = mine;
    bars.next = now + BARS_EVERY;
    // Not through walls: a ray from the eye to the head against the static collision.
    let eye = player.as_deref().map(|p| p.eye());
    let seen = |phys: &mut Option<ResMut<crate::phys::PhysState>>, top: [f32; 3]| -> bool {
        let (Some(phys), Some(eye)) = (phys.as_deref_mut(), eye) else { return true };
        let d = [top[0] - eye[0], top[1] - eye[1], top[2] - eye[2]];
        let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        if len < 1.0 {
            return true;
        }
        let dir = [d[0] / len, d[1] / len, d[2] / len];
        let filter = fnv_phys::Filter { no_actors: true, no_dynamic: true, ..Default::default() };
        phys.ray(eye, dir, len, filter).is_none_or(|h| h.distance >= len - BAR_WALL_SLACK)
    };
    // The other players seen and not sneaking (§26.38): only these get their name tags
    // (and bars).
    let in_sight: std::collections::HashSet<u32> = mates.mates.iter().filter(|m| m.here && !m.lost && !m.sneaking).filter(|m| seen(&mut phys, head_top(heads.0.get(&m.reference), m.feet))).map(|m| m.reference).collect();
    if in_sight != bars.mates_seen {
        let names = |sneaking: bool| mates.mates.iter().filter(|m| m.here && !m.lost && m.sneaking == sneaking && !in_sight.contains(&m.reference)).map(|m| m.name.clone()).collect::<Vec<_>>().join(", ");
        info!("world marks: name tags: {} player(s) in sight, behind walls: [{}], sneaking: [{}]", in_sight.len(), names(false), names(true));
    }
    bars.mates_seen = in_sight;
    let (Some(mut sim), Some(rt), true, true) = (sim, script.as_deref_mut().and_then(|s| s.rt.as_mut()), tags.on, mates.me.is_some()) else {
        if !bars.actors.is_empty() {
            info!("world marks: no health bars (name tags {}, in an online game {})", tags.on, mates.me.is_some());
        }
        bars.actors.clear();
        return;
    };
    let Some(me) = sim.world.peek(fnv_sim::FormId::PLAYER_REF).map(|s| s.pos) else { return };
    let mut refs: Vec<u32> = drawn.iter().map(|r| r.0).collect();
    refs.sort_unstable();
    refs.dedup();
    let far = tags.far;
    let found = crate::script::with_world(rt, &mut sim, |rt| {
        let g = &mut rt.game;
        let mut v: Vec<(u32, [f32; 3], u8, f32, f64)> = refs
            .iter()
            .filter(|&&r| r != fnv_sim::FormId::PLAYER_REF.0 && !crate::hitvol::is_player_puppet(r) && !mates.mates.iter().any(|m| m.reference == r))
            .filter_map(|&r| {
                let id = fnv_sim::FormId(r);
                // Struck, else in a fight with this player or aimed at, and not cloaked.
                let aimed = bars.aimed.contains_key(&r);
                if !bars.attacked.contains_key(&r) && (!(aimed || fights_player(g, id)) || cloaked(g, id)) {
                    return None;
                }
                if g.is_dead(id) || g.is_online_actor(id) {
                    return None;
                }
                let feet = g.world.peek(id)?.pos;
                let d = ((feet[0] - me[0]).powi(2) + (feet[1] - me[1]).powi(2) + (feet[2] - me[2]).powi(2)).sqrt();
                if d > far && !aimed {
                    return None;
                }
                let top = [feet[0], feet[1], feet[2] + HEAD_HEIGHT];
                // As the host's world has it, when it told (an online guest).
                if let Some(&h) = heard.0.get(&r).filter(|h| **h <= 100) {
                    return Some((r, top, h, d, g.actor_level(id)));
                }
                let max = g.max_health(id);
                let health = fnv_game::functions::actor_health(g, id).ok()?;
                (max > 0.0).then(|| (r, top, ((health / max).clamp(0.0, 1.0) * 100.0).round() as u8, d, g.actor_level(id)))
            })
            .collect();
        v.sort_by(|a, b| a.3.total_cmp(&b.3));
        v.truncate(BARS_MAX);
        v
    });
    let now_bars: Vec<NpcBar> = found
        .into_iter()
        .filter(|b| seen(&mut phys, b.1))
        .map(|(reference, top, health, _, level)| {
            let name = sim.ref_shown_name(Some(&rt.game), reference).unwrap_or_default();
            NpcBar { reference, top, health, label: bar_label(level, name) }
        })
        .collect();
    if now_bars.len() != bars.actors.len() {
        info!("world marks: health bars over {} NPC(s): {}", now_bars.len(), now_bars.iter().map(|b| format!("{:08X} {}% \"{}\"", b.reference, b.health, b.label)).collect::<Vec<_>>().join(", "));
    }
    bars.actors = now_bars;
}

/// A mark's box about its point (logical pixels): the arrow (pings) with its tip on the
/// point, then each line over it, as [`draw`] lays them out.
fn mark_box(kit: &Kit, shown: &Shown, sf: f32) -> Rect {
    let line_h = kit.face.font.size.max(16.0);
    let (mut top, mut half) = (words_start(shown), 0.0f32);
    if shown.kind == MarkKind::Ping {
        if kit.arrow.is_some() {
            top -= ARROW_SIZE.y;
            half = ARROW_SIZE.x / 2.0;
        } else {
            top = -14.0 * 2.2;
            half = 7.0 * std::f32::consts::SQRT_2;
        }
    }
    for text in shown.distance.iter().chain(std::iter::once(&shown.label)).chain(shown.faction.iter()).filter(|t| !t.trim().is_empty()) {
        let Some(line) = kit.face.font.lines(text.trim(), None).into_iter().next() else { continue };
        top -= line_h;
        half = half.max(line.width / 2.0);
    }
    if let Some(said) = &shown.said {
        let size = bubble_size(&bubble_lines(&kit.face.font, &said.text), line_h);
        top -= BUBBLE_GAP + size.y;
        half = half.max(size.x / 2.0);
    }
    let k = words_scale(shown);
    // The bar in whole pixels, unscaled; the words over it scaled by the fade.
    let (lift, bar_half) = if shown.health.is_some() { (shown.bar.lift() as f32 / sf, shown.bar.outer().x as f32 / 2.0 / sf) } else { (0.0, 0.0) };
    let half = (half * k).max(bar_half);
    Rect { min: Vec2::new(-half, top * k - lift), max: Vec2::new(half, 0.0) }
}

/// Test aid `NVF_PLAY_TEST_MARKS_LOG` (any value): every [`TRACE_SECONDS`], each other
/// player's tag point (its head bone, or its feet when no head is known), its feet, this
/// camera's eye and vertical field of view and where the point falls on the window, to
/// check a tag against the body in a frame saved at the same time.
fn trace_tags(
    mates: Res<SocialMates>,
    (tags, range, bars): (Res<NameTags>, Res<ServerTagRange>, Res<OverheadHealth>),
    heads: Res<crate::emotes::MateHeads>,
    cameras: Query<(&Camera, &GlobalTransform, &Projection), With<PlayerCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut next: Local<Option<std::time::Instant>>,
) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("NVF_PLAY_TEST_MARKS_LOG").is_some()) {
        return;
    }
    let now = std::time::Instant::now();
    if next.is_some_and(|n| now < n) {
        return;
    }
    *next = Some(now + std::time::Duration::from_secs_f32(TRACE_SECONDS));
    let (Ok((cam, ct, proj)), Ok(window)) = (cameras.single(), windows.single()) else { return };
    let size = window.size();
    // The setting's (the projection as this frame's systems left it) and the one the
    // camera's matrix was made with (split screen's half, `nvforever` split/view.rs).
    let fov = match proj {
        Projection::Perspective(p) => p.fov.to_degrees(),
        _ => 0.0,
    };
    let drawn = 2.0 * (1.0 / cam.clip_from_view().y_axis.y.max(1e-6)).atan().to_degrees();
    let eye = space::to_game(ct.translation());
    let (near, far) = mate_tag_range(&tags, *range);
    for m in mates.mates.iter().filter(|m| m.here && !m.lost) {
        let head = heads.0.get(&m.reference);
        let p = head_top(head, m.feet);
        // Whether its tag is drawn as far as distance, walls and sneaking go (§26.38).
        let d = space::to_bevy(p).distance(ct.translation());
        let why = if m.sneaking {
            "hidden: sneaking"
        } else if tag_fade(d, near, far).is_none() {
            "hidden: out of range"
        } else if !bars.mates_seen.contains(&m.reference) {
            "hidden: behind a wall"
        } else {
            "shown"
        };
        let at = tag_point(cam, ct, size, p).map(|(s, front)| format!("({:.0}, {:.0}){}", s.x * size.x, s.y * size.y, if front { "" } else { " behind" })).unwrap_or_else(|| "-".into());
        info!(
            "world marks trace: {} {:08X} {} ({:.0}, {:.0}, {:.0}) feet ({:.0}, {:.0}, {:.0}) eye ({:.0}, {:.0}, {:.0}) fov {fov:.1} drawn {drawn:.1} window {:.0}x{:.0}: at {at}, {d:.0} units of {far:.0}: {why}",
            m.name,
            m.reference,
            if head.is_some() { "head" } else { "feet+" },
            p[0],
            p[1],
            p[2],
            m.feet[0],
            m.feet[1],
            m.feet[2],
            eye[0],
            eye[1],
            eye[2],
            size.x,
            size.y
        );
    }
}

/// The top of a player's drawn head (game space): over its head bone, or over its feet
/// until its puppet is drawn.
fn head_top(head: Option<&[f32; 3]>, feet: [f32; 3]) -> [f32; 3] {
    head.map_or([feet[0], feet[1], feet[2] + HEAD_HEIGHT], |h| [h[0], h[1], h[2] + HEAD_TOP])
}

/// Where a name tag's foot stands on the screen (parts of it) for a head whose top is at
/// `top`: [`OVER_HEAD`] over it as the camera draws it, but never more than
/// [`TAG_GAP_MAX`] of the view's height ([`tag_gap`]).
fn tag_point(cam: &Camera, t: &GlobalTransform, size: Vec2, top: [f32; 3]) -> Option<(Vec2, bool)> {
    let (s, front) = on_screen(cam, t, size, top)?;
    if !front {
        return Some((s, front));
    }
    let over = on_screen(cam, t, size, [top[0], top[1], top[2] + OVER_HEAD]).filter(|(_, f)| *f).map_or(0.0, |(o, _)| s.y - o.y);
    Some((Vec2::new(s.x, s.y - tag_gap(over)), front))
}

/// The gap between a head's top and its tag (parts of the view's height): `drawn`, the
/// world gap as the camera draws it, within 0 and [`TAG_GAP_MAX`].
fn tag_gap(drawn: f32) -> f32 {
    drawn.clamp(0.0, TAG_GAP_MAX)
}

/// How often [`trace_tags`] logs (seconds).
const TRACE_SECONDS: f32 = 5.0;

/// A mark's root: a zero-size node at its point on the screen, on a whole screen pixel
/// (`sf`: physical pixels per logical one), so its bar's segments fall on whole pixels.
fn root_node(s: Vec2, size: Vec2, sf: f32) -> Node {
    let snap = |v: f32| (v * sf).round() / sf;
    Node { position_type: PositionType::Absolute, left: Val::Px(snap(s.x * size.x)), top: Val::Px(snap(s.y * size.y)), width: u(0.0), height: u(0.0), ..default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chat bubble stays 4 to 10 seconds by its length, fades in its last second and is
    /// gone after; Everyone's is told from Nearby's.
    #[test]
    fn a_chat_bubble_stays_by_its_length_and_fades() {
        assert_eq!((bubble_secs(2), bubble_secs(50), bubble_secs(180)), (4.0, 7.0, 10.0));
        let said = bubble(10.0, (10.0, crate::chat::NEAR, " hi ")).unwrap();
        assert_eq!((said.text.as_str(), said.global, said.strength), ("hi", false, 10));
        assert_eq!(bubble(13.5, (10.0, crate::chat::GLOBAL, "hi")).map(|b| (b.global, b.strength)), Some((true, 5)));
        assert_eq!(bubble(14.0, (10.0, crate::chat::NEAR, "hi")), None);
        assert_eq!(bubble(10.0, (10.0, crate::chat::NEAR, "  ")), None);
    }

    /// A word too long for a bubble's line is broken; the others are left as they are.
    #[test]
    fn a_long_word_in_a_bubble_is_broken() {
        assert_eq!(break_long_words("hello there"), "hello there");
        let broken = break_long_words(&"a".repeat(BUBBLE_WORD * 2 + 3));
        assert_eq!(broken.split(' ').map(str::len).collect::<Vec<_>>(), vec![BUBBLE_WORD, BUBBLE_WORD, 3]);
    }

    #[test]
    fn a_dead_player_has_no_bar() {
        use crate::online::social::Mate;
        let mate = |down: bool, health: u8| Mate { id: 1, name: "Doug".into(), reference: 7, here: true, feet: [0.0; 3], yaw: 0.0, down, lost: false, weapon: 0, attacks: 0, sights: false, pitch: 0.0, health, cloaked: false, sneaking: false };
        assert_eq!(mate_bar(&mate(false, 40), true), Some(40), "to be shown and alive: its bar");
        assert_eq!(mate_bar(&mate(false, 40), false), None, "not to be shown: none");
        assert_eq!(mate_bar(&mate(true, 0), true), None, "dead: none");
        assert_eq!(mate_bar(&mate(true, 100), true), None, "dead with a full health told: none");
        assert_eq!(mate_bar(&mate(false, 255), true), None, "health not known: none");
    }

    #[test]
    fn a_players_bar_shows_in_combat_aimed_at_or_struck() {
        let mut bars = OverheadHealth::default();
        assert!(!bars.over_player(7), "no fight, not aimed at, not struck");
        bars.aimed.insert(7, 0.0);
        assert!(bars.over_player(7) && !bars.over_player(8), "only the one aimed at");
        bars.aimed.clear();
        bars.attacked.insert(8, 0.0);
        assert!(!bars.over_player(7) && bars.over_player(8), "only the one struck");
        bars.attacked.clear();
        bars.fighting = true;
        assert!(bars.over_player(7) && bars.over_player(8), "in combat: everyone");
    }

    #[test]
    fn a_bar_tells_level_name_and_health() {
        assert_eq!(bar_label(20.0, "Super Mutant"), "Lvl.20 Super Mutant");
        assert_eq!(bar_label(20.0, " "), "", "no name: the bar alone");
        assert_eq!((bar_lit(0), bar_lit(50), bar_lit(100), bar_lit(255)), (0, BAR_SEGMENTS / 2, BAR_SEGMENTS, BAR_SEGMENTS));
        assert_eq!(bar_lit(1), 1, "a live one shows a segment");
    }

    /// The bar's segments keep to whole screen pixels at any scale: at least two wide, a
    /// gap of at least one, about the old strip's width at 1080 lines.
    #[test]
    fn a_bars_segments_are_whole_pixels() {
        let b = BarPx::at(1080.0 / 960.0);
        assert_eq!((b.seg, b.gap, b.height), (3, 1, 10));
        assert_eq!(b.row(), 30 * 4 - 1);
        assert_eq!(b.outer(), UVec2::new(b.row() + 4, 14));
        let small = BarPx::at(0.3);
        assert!(small.seg >= 2 && small.gap >= 1 && small.height >= 4);
        let big = BarPx::at(2.0);
        assert_eq!((big.seg, big.gap), (6, 2));
    }

    /// The tag's gap over the head: as drawn at a normal distance, capped close by or in a
    /// split-screen half (the 2026-11-20 relay frame: 115 of 720 pixels).
    #[test]
    fn a_name_tag_keeps_close_over_the_head() {
        assert_eq!(tag_gap(0.02), 0.02, "a normal distance in a full view: as drawn");
        assert_eq!(tag_gap(115.0 / 720.0), TAG_GAP_MAX, "close by in a half: capped");
        assert_eq!(tag_gap(-0.01), 0.0, "never under the head");
        const { assert!(TAG_GAP_MAX * 720.0 <= 26.0) };
        let top = head_top(Some(&[10.0, 20.0, 130.0]), [10.0, 20.0, 0.0]);
        assert_eq!(top, [10.0, 20.0, 144.0]);
        assert_eq!(head_top(None, [10.0, 20.0, 0.0]), top, "a puppet not drawn yet: about the same");
    }

    /// A server's range (§26.38) ends the fade there; a setting already shorter stays.
    #[test]
    fn a_servers_range_cuts_the_name_tags_short() {
        let tags = NameTags::default();
        assert_eq!(mate_tag_range(&tags, ServerTagRange(None)), (NEAR_DEFAULT, FAR_DEFAULT));
        assert_eq!(mate_tag_range(&tags, ServerTagRange(Some(1350.0))), (850.0, 1350.0));
        assert!(tag_fade(1349.0, 850.0, 1350.0).is_some() && tag_fade(1350.0, 850.0, 1350.0).is_none());
        let short = NameTags { on: true, near: 500.0, far: 1000.0 };
        assert_eq!(mate_tag_range(&short, ServerTagRange(Some(1350.0))), (500.0, 1000.0), "a shorter setting");
        assert_eq!(mate_tag_range(&tags, ServerTagRange(Some(300.0))).1, 300.0);
    }

    #[test]
    fn a_name_tag_is_full_near_then_smaller_and_fainter_then_gone() {
        assert_eq!(tag_fade(0.0, 1500.0, 4000.0), Some((1.0, 1.0)));
        assert_eq!(tag_fade(1500.0, 1500.0, 4000.0), Some((1.0, 1.0)));
        let (a, k) = tag_fade(2750.0, 1500.0, 4000.0).unwrap();
        assert!((0.6..=0.7).contains(&a) && (k - 0.75).abs() < 1e-6, "halfway: {a} {k}");
        let (a2, k2) = tag_fade(3500.0, 1500.0, 4000.0).unwrap();
        assert!(a2 < a && k2 < k && k2 >= FAR_SCALE && a2 >= FAR_ALPHA, "3500: {a2} {k2}");
        // Still readable just before the cutoff, then gone.
        let (a3, k3) = tag_fade(3990.0, 1500.0, 4000.0).unwrap();
        assert!((a3 - FAR_ALPHA).abs() < 0.05 && (k3 - FAR_SCALE).abs() < 0.05);
        assert_eq!(tag_fade(4000.0, 1500.0, 4000.0), None);
        // A far distance not past the near one counts as 500 past it.
        assert!(tag_fade(2400.0, 2000.0, 1000.0).is_some());
        assert_eq!(tag_fade(2500.0, 2000.0, 1000.0), None);
    }

    #[test]
    fn the_fade_settings_go_to_their_choices_and_back() {
        for (choices, v) in [(&NEAR_CHOICES, NEAR_DEFAULT), (&FAR_CHOICES, FAR_DEFAULT)] {
            assert_eq!(value_of(choices, choice_of(choices, v)), v);
        }
    }

    #[test]
    fn a_ping_goes_over_the_wire_and_back() {
        let m = PingMsg { world: 0xDA726, interior: 0, pos: [-68375.5, 4800.0, 8600.25], target: 0x0010_4E84, clear: false, actor: true };
        assert_eq!(PingMsg::decode(&m.encode()), Some(m));
        let c = PingMsg { clear: true, ..m };
        assert_eq!(PingMsg::decode(&c.encode()), Some(c));
        assert_eq!(PingMsg::decode(&[2, 0]), None);
        assert_eq!(PingMsg::decode(&m.encode()[..10]), None);
    }

    #[test]
    fn a_players_new_ping_takes_the_place_of_its_last_and_a_quick_second_takes_it_away() {
        let mut p = Pings::default();
        let m = |x: f32| PingMsg { world: 1, interior: 0, pos: [x, 0.0, 0.0], target: 0, clear: false, actor: false };
        p.take(1, m(0.0), "a".into(), 0.0);
        p.take(2, m(500.0), "b".into(), 0.0);
        p.take(1, m(1000.0), "a2".into(), 5.0);
        assert_eq!(p.0.iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), ["b", "a2"]);
        assert!(p.undoes(1, [1010.0, 0.0, 0.0], 6.0));
        assert!(!p.undoes(1, [1010.0, 0.0, 0.0], 7.0), "too late");
        assert!(!p.undoes(1, [2000.0, 0.0, 0.0], 6.0), "too far");
        p.take(1, PingMsg { clear: true, ..m(1000.0) }, String::new(), 6.0);
        assert_eq!(p.0.len(), 1);
    }

    #[test]
    fn a_ping_is_shown_only_in_its_place() {
        let m = PingMsg { world: 7, interior: 0, pos: [0.0; 3], target: 0, clear: false, actor: false };
        assert!(m.here(&Location { world: 7, interior: None }));
        assert!(!m.here(&Location { world: 8, interior: None }));
        assert!(!m.here(&Location { world: 7, interior: Some(9) }));
        let inside = PingMsg { interior: 9, ..m };
        assert!(inside.here(&Location { world: 3, interior: Some(9) }));
    }
}
