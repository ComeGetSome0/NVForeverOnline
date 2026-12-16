//! An online server's chat (the fork; the owner, 2026-12-01: "a chat, to write to
//! everyone, and in a radius round yourself"). The network side is nvforever's `online::chat`
//! (the server sends each line to whom it is for, with the sayer's name).
//!
//! - **Lines**: the newest at the bottom left, over the HUD, each shown [`SHOWN_SECS`]
//!   then fading; all of the last [`KEPT_OPEN`] while the chat is open. Nearby lines are
//!   white, everyone's amber, the faction's blue, the server's green.
//! - **Writing**: Y opens it (an online server's player, playing); Tab switches between
//!   Nearby, Everyone and, for one of a faction ([`ChatBox::faction`]), Faction (heard by
//!   its members wherever they are, §26.129; `/f <words>` says so on any channel); Enter sends (an empty line only closes); Escape closes;
//!   Backspace takes the last character away. While it is open no game control reads a
//!   key (`crate::bindings::KeyboardCapture`, set by `crate::pause`).
//!
//! - **Over the head** (the owner, 2026-12-12: "what a player wrote in the chat is over
//!   its head"): a player's newest line is also drawn over that player
//!   (`crate::world_marks`, [`ChatBox::said_by`]); this player's own, heard back from the
//!   server, over its own body in third person ([`ChatBox::own`]).
//!
//! The words are NVForever's own. Log: `chat: ...`.
//!
//! Test aid `NVF_PLAY_TEST_CHAT="<seconds>:<all|near|faction>:<text>;..."` (real seconds): says
//! each line at its time, as typed.

use crate::interface::{bc_supported, u};
use crate::start_menu::{text, Faces};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::prelude::*;
use nvf_assets::GameData;
use std::collections::VecDeque;

/// How long a line shows after it came, seconds (its last [`FADE_SECS`] fading).
pub const SHOWN_SECS: f32 = 12.0;
const FADE_SECS: f32 = 2.0;
/// Lines kept, and shown while the chat is open.
const KEPT: usize = 60;
const KEPT_OPEN: usize = 12;
/// The longest line typed, characters.
const TYPED_MAX: usize = 180;
const LEFT: f32 = 24.0;
/// The lowest the lines start; over the status effects' list when it reaches higher
/// (`crate::hud_effects::EffectsTop`, §26.148, §26.151).
const BOTTOM: f32 = 190.0;
const LINE_H: f32 = 22.0;
const WIDTH: f32 = 640.0;

/// The channels (nvf-net `repl::chat_channel`).
pub const GLOBAL: u8 = 0;
pub const NEAR: u8 = 1;
/// The members of this player's faction (§26.129).
pub const FACTION: u8 = 2;

/// The channel Tab goes to from `channel`: Nearby, Everyone, then Faction for one of a
/// faction (`faction`).
fn next_channel(channel: u8, faction: bool) -> u8 {
    match channel {
        NEAR => GLOBAL,
        GLOBAL if faction => FACTION,
        _ => NEAR,
    }
}

/// The chat (module notes).
#[derive(Resource)]
pub struct ChatBox {
    /// This game is an online server's player (set by nvforever each frame).
    pub on: bool,
    /// This player is of a faction (set by nvforever each frame): Tab reaches its channel.
    pub faction: bool,
    open: bool,
    channel: u8,
    typed: String,
    /// Lines heard: when (this run's seconds), the channel, who, what.
    lines: VecDeque<(f32, u8, String, String)>,
    /// Lines said, for nvforever to send: (channel, text).
    pub said: Vec<(u8, String)>,
    /// This player's last line sent and not heard back yet: when, and its channel.
    sent: Option<(f32, u8)>,
    /// This player's own newest line as the server sent it back: when, the channel, what.
    own: Option<(f32, u8, String)>,
}

/// How long after a line was sent the server's line on its channel counts as its echo,
/// seconds [design: the server sends it back at once; a line carries its sayer's name and
/// no player number].
const ECHO_SECS: f32 = 3.0;

impl Default for ChatBox {
    fn default() -> ChatBox {
        ChatBox { on: false, faction: false, open: false, channel: NEAR, typed: String::new(), lines: VecDeque::new(), said: Vec::new(), sent: None, own: None }
    }
}

impl ChatBox {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// The lines heard and kept, oldest first: when (this run's seconds), the channel,
    /// who ("" for the server) and what (nvforever's agent bridge reports them).
    pub fn heard(&self) -> impl Iterator<Item = &(f32, u8, String, String)> {
        self.lines.iter()
    }

    /// The lines said since the last call, for nvforever to send at `now` (this run's
    /// seconds). The newest that is not a command (`/...`, which the server answers and
    /// sends to nobody) nor the faction's (never over a head) is remembered, to know its
    /// echo ([`ChatBox::own`]).
    pub fn take_said(&mut self, now: f32) -> Vec<(u8, String)> {
        let said = std::mem::take(&mut self.said);
        if let Some((channel, _)) = said.iter().rev().find(|(ch, t)| *ch != FACTION && !t.trim_start().starts_with('/')) {
            self.sent = Some((now, *channel));
        }
        said
    }

    /// The newest line `name` said for those round it to read (not its faction's, which
    /// is its members' alone): when, the channel and what.
    pub fn said_by(&self, name: &str) -> Option<(f32, u8, &str)> {
        self.lines.iter().rev().find(|(_, ch, from, _)| *ch != FACTION && !from.is_empty() && from == name).map(|(at, ch, _, t)| (*at, *ch, t.as_str()))
    }

    /// This player's own newest line as the server sent it back: when, the channel, what.
    pub fn own(&self) -> Option<(f32, u8, &str)> {
        self.own.as_ref().map(|(at, ch, t)| (*at, *ch, t.as_str()))
    }

    /// A line heard (nvforever `online::chat`); `now` this run's seconds.
    pub fn hear(&mut self, now: f32, channel: u8, from: String, text: String) {
        // This player's own, sent back: the first player's line on the channel it wrote
        // to, soon after.
        if !from.is_empty() && self.sent.is_some_and(|(at, ch)| ch == channel && now - at <= ECHO_SECS) {
            self.sent = None;
            self.own = Some((now, channel, text.clone()));
        }
        info!("chat: [{}] {}: {text}", channel_name(channel), if from.is_empty() { "Server" } else { from.as_str() });
        self.lines.push_back((now, channel, from, text));
        while self.lines.len() > KEPT {
            self.lines.pop_front();
        }
    }
}

fn channel_name(channel: u8) -> &'static str {
    match channel {
        GLOBAL => "Everyone",
        FACTION => "Faction",
        _ => "Nearby",
    }
}

#[derive(Resource)]
struct ChatLook(Faces);

#[derive(Component)]
struct ChatRoot;

pub struct ChatPlugin;

impl Plugin for ChatPlugin {
    fn build(&self, app: &mut App) {
        let mut aid: Vec<(f32, u8, String)> = crate::online_aid("NVF_PLAY_TEST_CHAT")
            .unwrap_or_default()
            .split(';')
            .filter_map(|s| {
                let mut p = s.splitn(3, ':');
                let t: f32 = p.next()?.trim().parse().ok()?;
                let channel = match p.next()?.trim() {
                    "all" => GLOBAL,
                    "faction" => FACTION,
                    _ => NEAR,
                };
                Some((t, channel, p.next()?.to_string()))
            })
            .collect();
        aid.sort_by(|a, b| a.0.total_cmp(&b.0));
        app.init_resource::<ChatBox>().insert_resource(ChatAid(aid)).add_systems(Update, (input, draw).chain().in_set(PlaySet::Ui));
    }
}

/// The test aid's lines (module notes), soonest first.
#[derive(Resource)]
struct ChatAid(Vec<(f32, u8, String)>);

#[allow(clippy::too_many_arguments)]
fn input(mut chat: ResMut<ChatBox>, keys: Res<ButtonInput<KeyCode>>, capture: Option<Res<crate::bindings::KeyboardCapture>>, mut typed: MessageReader<KeyboardInput>, state: Res<State<crate::PlayState>>, real: Res<Time<Real>>, mut aid: ResMut<ChatAid>, ask: Option<Res<crate::bindings::AskHold>>) {
    let events: Vec<KeyboardInput> = typed.read().cloned().collect();
    if !chat.on {
        chat.open = false;
        return;
    }
    let now = real.elapsed_secs();
    while aid.0.first().is_some_and(|(t, ..)| *t <= now) {
        let (_, channel, text) = aid.0.remove(0);
        info!("test aid NVF_PLAY_TEST_CHAT: [{}] {text}", channel_name(channel));
        chat.said.push((channel, text));
    }
    // Out of its faction: its channel is no more.
    if chat.channel == FACTION && !chat.faction {
        chat.channel = NEAR;
    }
    if !chat.open {
        // Not while another window has the keys (the game master window's search), nor
        // while a question is up: Y answers it (an invitation's Accept), and opened the
        // chat box behind the answer too (seen live, §26.88).
        if *state.get() == crate::PlayState::Playing && keys.just_pressed(KeyCode::KeyY) && !capture.is_some_and(|c| c.0) && !ask.is_some_and(|a| a.held()) {
            chat.open = true;
            chat.typed.clear();
        }
        return;
    }
    for k in events.iter().filter(|k| k.state.is_pressed()) {
        match &k.logical_key {
            Key::Enter => {
                let line = chat.typed.trim().to_string();
                if !line.is_empty() {
                    let channel = chat.channel;
                    chat.said.push((channel, line));
                }
                chat.typed.clear();
                chat.open = false;
                return;
            }
            Key::Escape => {
                chat.typed.clear();
                chat.open = false;
                return;
            }
            Key::Tab => chat.channel = next_channel(chat.channel, chat.faction),
            Key::Backspace => {
                chat.typed.pop();
            }
            _ => {
                if let Some(t) = k.text.as_deref() {
                    for c in t.chars().filter(|c| !c.is_control()) {
                        if chat.typed.chars().count() < TYPED_MAX {
                            chat.typed.push(c);
                        }
                    }
                }
            }
        }
    }
    // A key pressed with no keyboard event (the agent bridge's `key`): Escape and Enter
    // still close the box, which otherwise stayed open over everything that game did.
    if keys.any_just_pressed([KeyCode::Escape, KeyCode::Enter]) && events.is_empty() {
        let line = chat.typed.trim().to_string();
        if keys.just_pressed(KeyCode::Enter) && !line.is_empty() {
            let channel = chat.channel;
            chat.said.push((channel, line));
        }
        chat.typed.clear();
        chat.open = false;
    }
}

/// What is drawn: the lines shown (with their strength in tenths) and the typing line.
type Drawn = (Vec<(String, u8, u8)>, Option<String>, u32);

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    time: Res<Time<Real>>,
    chat: Res<ChatBox>,
    look: Option<Res<ChatLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<ChatRoot>>,
    mut last: Local<Option<Drawn>>,
    effects: Option<Res<crate::hud_effects::EffectsTop>>,
) {
    let now = time.elapsed_secs();
    let shown: Vec<(String, u8, u8)> = if !chat.on {
        Vec::new()
    } else if chat.open {
        chat.lines.iter().rev().take(KEPT_OPEN).rev().map(|(_, ch, from, t)| (line_text(*ch, from, t), line_kind(*ch, from), 10)).collect()
    } else {
        chat.lines
            .iter()
            .filter(|(at, ..)| now - *at < SHOWN_SECS)
            .map(|(at, ch, from, t)| {
                let left = SHOWN_SECS - (now - *at);
                let strength = (left / FADE_SECS).clamp(0.0, 1.0);
                (line_text(*ch, from, t), line_kind(*ch, from), (strength * 10.0).round() as u8)
            })
            .collect()
    };
    let typing = chat.open.then(|| format!("[{}] {}_", channel_name(chat.channel), chat.typed));
    // Over the status effects' list (§26.151).
    let bottom = BOTTOM.max(effects.map_or(0.0, |t| t.0 + 8.0)).round();
    let key = (shown.clone(), typing.clone(), bottom as u32);
    if last.as_ref() == Some(&key) {
        return;
    }
    *last = Some(key);
    for e in &roots {
        commands.entity(e).despawn();
    }
    if shown.is_empty() && typing.is_none() {
        return;
    }
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(ChatLook(faces));
        *last = None;
        return;
    };
    let f = &look.0;
    let rows = shown.len() + usize::from(typing.is_some());
    let height = rows as f32 * LINE_H + 8.0;
    commands
        .spawn((ChatRoot, Node { position_type: PositionType::Absolute, left: u(LEFT), bottom: u(bottom), width: u(WIDTH), height: u(height), ..default() }, GlobalZIndex(70), Pickable::IGNORE, BackgroundColor(Color::BLACK.with_alpha(if chat.open { 0.45 } else { 0.0 }))))
        .with_children(|p| {
            let mut y = 4.0;
            for (t, kind, strength) in &shown {
                let a = f32::from(*strength) / 10.0;
                let c = match *kind {
                    SERVER_LINE => Color::srgba(0.55, 1.0, 0.55, a),
                    NEAR => Color::srgba(1.0, 1.0, 1.0, a),
                    FACTION => Color::srgba(0.45, 0.8, 1.0, a),
                    _ => Color::srgba(1.0, 0.75, 0.3, a),
                };
                p.spawn(Node { position_type: PositionType::Absolute, left: u(6.0), top: u(y), width: u(WIDTH - 12.0), height: u(LINE_H), ..default() }).with_children(|n| text(n, &f.small, t, 0.0, LINE_H * 0.8, c));
                y += LINE_H;
            }
            if let Some(t) = &typing {
                p.spawn(Node { position_type: PositionType::Absolute, left: u(6.0), top: u(y), width: u(WIDTH - 12.0), height: u(LINE_H), ..default() }).with_children(|n| text(n, &f.small, t, 0.0, LINE_H * 0.8, Color::WHITE));
            }
        });
}

/// The kind of a drawn line that is the server's own (the others are their channels).
const SERVER_LINE: u8 = 3;

/// What a heard line is drawn as: its channel, or the server's own.
fn line_kind(channel: u8, from: &str) -> u8 {
    if from.is_empty() {
        SERVER_LINE
    } else {
        channel.min(FACTION)
    }
}

/// A heard line as shown.
fn line_text(channel: u8, from: &str, text: &str) -> String {
    let who = if from.is_empty() { "Server" } else { from };
    match channel {
        GLOBAL => format!("[Everyone] {who}: {text}"),
        FACTION => format!("[Faction] {who}: {text}"),
        _ => format!("{who}: {text}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_say_who_and_where() {
        assert_eq!(line_text(GLOBAL, "Cass", "hi"), "[Everyone] Cass: hi");
        assert_eq!(line_text(NEAR, "", "restart soon"), "Server: restart soon");
        assert_eq!(line_text(FACTION, "Cass", "hi"), "[Faction] Cass: hi");
        assert_eq!((line_kind(FACTION, "Cass"), line_kind(FACTION, ""), line_kind(GLOBAL, "Cass"), line_kind(NEAR, "Cass")), (FACTION, SERVER_LINE, GLOBAL, NEAR));
        let mut c = ChatBox::default();
        for i in 0..(KEPT + 5) {
            c.hear(0.0, NEAR, "a".into(), i.to_string());
        }
        assert_eq!(c.lines.len(), KEPT);
    }

    /// Tab reaches the faction's channel only for one of a faction, and a faction's line
    /// is never the one over a head.
    #[test]
    fn the_factions_channel_is_its_members_alone() {
        assert_eq!((next_channel(NEAR, false), next_channel(GLOBAL, false), next_channel(FACTION, false)), (GLOBAL, NEAR, NEAR));
        assert_eq!((next_channel(NEAR, true), next_channel(GLOBAL, true), next_channel(FACTION, true)), (GLOBAL, FACTION, NEAR));
        let mut chat = ChatBox::default();
        chat.hear(1.0, NEAR, "Doug".into(), "aloud".into());
        chat.hear(2.0, FACTION, "Doug".into(), "the plan".into());
        assert_eq!(chat.said_by("Doug"), Some((1.0, NEAR, "aloud")));
        chat.said.push((FACTION, "mine".into()));
        chat.take_said(3.0);
        chat.hear(3.1, FACTION, "Me".into(), "mine".into());
        assert_eq!(chat.own(), None);
    }

    /// The newest line of a player is the one over its head; this player's own is the
    /// first line on its channel heard soon after it was sent, not a command's answer.
    #[test]
    fn a_players_newest_line_and_this_players_own_echo() {
        let mut chat = ChatBox::default();
        chat.hear(1.0, NEAR, "Doug".into(), "one".into());
        chat.hear(2.0, GLOBAL, "Doug".into(), "two".into());
        chat.hear(3.0, GLOBAL, String::new(), "the server's".into());
        assert_eq!(chat.said_by("Doug"), Some((2.0, GLOBAL, "two")));
        assert_eq!(chat.said_by(""), None);
        assert_eq!(chat.own(), None, "nothing was sent");
        chat.said.push((NEAR, "/party".into()));
        assert_eq!(chat.take_said(4.0).len(), 1);
        chat.hear(4.1, NEAR, "Doug".into(), "three".into());
        assert_eq!(chat.own(), None, "a command has no echo");
        chat.said.push((NEAR, "mine".into()));
        chat.take_said(5.0);
        chat.hear(5.1, GLOBAL, "Doug".into(), "another channel".into());
        chat.hear(5.2, NEAR, "Me".into(), "mine".into());
        chat.hear(5.3, NEAR, "Doug".into(), "four".into());
        assert_eq!(chat.own(), Some((5.2, NEAR, "mine")));
    }
}
