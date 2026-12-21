//! Floating combat text (the fork, the owner's ask of 2026-12-09; online-server.md
//! §26.67): a number for each of this player's hits rises over the actor it struck and
//! fades, a critical hit's larger, in gold and marked "Crit" (`fnv_util::words`, so a
//! language file names it).
//!
//! The numbers are the server's: an online server judges each of a client's hits by its
//! own rules (`authority`, `hits`, §26.21-26.22) and applies it on its own actor; the
//! health that took is what its game sends the hitting player back as hit credit
//! (`net::Progress::HitCredit`, its `dealt` and `critical`, the same message that counts
//! the player's hit and damage challenges, `crate::online::progress`). So a number is the
//! damage the hit really did (no more than the health left), after the target's armour, a
//! critical one only if the server let it stand, and a hit the server refused shows none.
//! No protocol change. A game hosted by a player sends its guests the same; the host's
//! own hits and a game alone show none [design: the owner asked it for the online server].
//!
//! Where it stands: over the struck actor's drawn body ([`BODY_LIFT`] over its feet),
//! following it while it shows. Another player's hit credit names the server's actor for
//! that player, which this screen draws as a puppet of its own: a target this screen does
//! not know is taken as the actor this player struck last ([`STRUCK_WINDOW`]).
//!
//! On players too (§26.70): an online server's hit on another player's stand-in is applied
//! by that player's own game, not the server's, so it gave no hit credit; now the server
//! sends the hitting player one with the hit player's public id
//! (`HitCredit::player`), and the number stands over that player's puppet here
//! ([`Heard::player`]; such a credit counts to no challenge). And the damage this player
//! takes, an NPC's hit or another player's, as the server sends it (`RemoteHit` on this
//! player, `crate::combat::remote_hits`): a red "-n" over its own body when that is on the
//! screen (third person), else just under the crosshair ([`TAKEN_AT`]), a critical's
//! marked the same way.
//!
//! Setting `combat-text` (Online group, on at first). Log lines: `combat text: <n> on
//! <ref>[ (critical)]` for each number shown, `combat text: took <n>[ (critical)]` for the
//! damage taken.

use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use fnv_sim::FormId;
use nvf_assets::GameData;

use crate::interface::{face, plain_font, set_line, Face, FONT_FILES};
use crate::online::social::SocialMates;
use crate::settings::{add_setting, Setting};
use crate::sim::SimState;
use crate::{space, PlayState, PlaySet, PlayerCamera};

/// How high over the feet a number starts (game units): about the chest, under the health
/// bar over the head [design].
pub const BODY_LIFT: f32 = 90.0;
/// How long a number shows, and a critical's (seconds) [design].
pub const LIFE: f32 = 1.2;
pub const CRIT_LIFE: f32 = 1.6;
/// How far a number rises over its life, as a part of the view's height [design].
pub const RISE: f32 = 0.07;
/// A number is at full strength for this part of its life, then fades out [design].
const HOLD: f32 = 0.55;
/// A critical's size, and how much larger it starts (its pop, over [`POP_TIME`]) [design].
pub const CRIT_SCALE: f32 = 1.4;
const POP_SCALE: f32 = 1.9;
const POP_TIME: f32 = 0.15;
/// How long after this player struck an actor its hit credit may name an actor this
/// screen does not know (another player's), seconds [design: the server's answer comes a
/// round trip later].
pub const STRUCK_WINDOW: f32 = 2.0;
/// The most numbers shown at once (the oldest go first) [design].
pub const MAX_SHOWN: usize = 24;
/// Each number a little aside from the last, so a burst does not write over itself (parts
/// of the view's height) [design].
const ASIDE: [f32; 5] = [0.0, 0.018, -0.018, 0.009, -0.009];
/// Strength and size steps: a number is made again only when it moves a step [design].
const STEPS: f32 = 12.0;
/// The words' dark edge, against a bright sky (interface units), as the health bars'.
const EDGE: f32 = 1.25;
/// Where the damage this player takes shows when its own body is not on the screen (first
/// person), as parts of the screen: just under the crosshair [design].
pub const TAKEN_AT: Vec2 = Vec2::new(0.5, 0.6);

/// One hit credit heard (`crate::online::progress`): the server's target, the public id of
/// the player it hit (0: an NPC), the damage, critical.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heard {
    pub target: u32,
    pub player: u32,
    pub dealt: u32,
    pub critical: bool,
}

/// The setting and the numbers.
#[derive(Resource, Debug)]
pub struct CombatText {
    pub on: bool,
    /// Hit credit heard and not yet placed.
    pub heard: Vec<Heard>,
    /// Damage this player took and not yet shown, and whether it was a critical.
    pub taken: Vec<(f32, bool)>,
    shown: Vec<Pop>,
    /// The actors this player struck lately, and when (this run's seconds).
    struck: Vec<(u32, f32)>,
    count: u32,
}

impl Default for CombatText {
    fn default() -> Self {
        Self { on: true, heard: Vec::new(), taken: Vec::new(), shown: Vec::new(), struck: Vec::new(), count: 0 }
    }
}

/// One number on the screen.
#[derive(Debug, Clone, PartialEq)]
struct Pop {
    /// The actor it stands over (this screen's reference).
    reference: u32,
    /// Where it stood when last seen (game space, feet).
    feet: [f32; 3],
    dealt: u32,
    critical: bool,
    /// Damage this player took (red, "-n"), not dealt.
    taken: bool,
    born: f32,
    aside: f32,
}

/// The red of a critical (the owner's word 2026-12-10: plain hits amber, criticals red),
/// the same as the HUD's hostile red (`crate::reticle::crime_colour`) [design].
pub const CRIT_RGB: [u8; 3] = [255, 67, 42];
/// The damage taken, a darker red than a critical's, so the two tell apart [design].
pub const TAKEN_RGB: [u8; 3] = [214, 48, 30];

/// A number's colour, in the game's look (online-server.md §26.89): the hits dealt in the
/// HUD's own colour (`hud`, amber unless the settings page changed it), a critical red,
/// the damage taken a darker red, its critical [`CRIT_RGB`].
pub fn pop_rgb(taken: bool, critical: bool, hud: [u8; 3]) -> [u8; 3] {
    match (taken, critical) {
        (false, false) => hud,
        (_, true) => CRIT_RGB,
        (true, false) => TAKEN_RGB,
    }
}

/// What a number shows: the damage (taken: "-n"), a critical's marked.
pub fn pop_text(dealt: u32, critical: bool, taken: bool, crit_word: &str) -> String {
    let n = if taken { format!("-{dealt}") } else { dealt.to_string() };
    if critical {
        format!("{crit_word} {n}")
    } else {
        n
    }
}

/// A number `age` seconds old: its rise (parts of the view's height), strength and size,
/// or `None` once gone.
pub fn pop_look(age: f32, critical: bool) -> Option<(f32, f32, f32)> {
    let life = if critical { CRIT_LIFE } else { LIFE };
    if !(0.0..life).contains(&age) {
        return None;
    }
    let t = age / life;
    // Eased out: quick at first, slowing.
    let rise = RISE * (1.0 - (1.0 - t) * (1.0 - t));
    let alpha = if t <= HOLD { 1.0 } else { 1.0 - (t - HOLD) / (1.0 - HOLD) };
    let scale = if critical {
        let k = (age / POP_TIME).min(1.0);
        POP_SCALE + (CRIT_SCALE - POP_SCALE) * k
    } else {
        1.0
    };
    let step = |v: f32| (v * STEPS).round() / STEPS;
    Some((rise, step(alpha), step(scale)))
}

/// The actor a hit credit's `target` stands for on this screen: itself when this screen
/// knows it, else the one this player struck last within [`STRUCK_WINDOW`].
pub fn anchor(target: u32, known: impl Fn(u32) -> bool, struck: &[(u32, f32)], now: f32) -> Option<u32> {
    if known(target) {
        return Some(target);
    }
    struck.iter().rev().find(|(_, at)| now - at <= STRUCK_WINDOW).map(|(r, _)| *r)
}

/// The words' letters: the game's font when it writes all of them, else English (a
/// language the install's font has no letters for, Russian on an English install).
pub(crate) fn writable(face: &Face, text: &str) -> bool {
    face.font.lines(text, None).iter().all(|l| l.glyphs.iter().all(|g| g.ch == '?' || g.code != b'?'))
}

#[derive(Component)]
struct PopRoot;

pub struct CombatTextPlugin;

impl Plugin for CombatTextPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CombatText>().add_systems(Update, (note_struck.before(crate::world_marks::overhead_health), (place, draw).chain().after(crate::world_marks::overhead_health)).in_set(PlaySet::Ui));
        add_setting(
            app,
            Setting {
                key: "combat-text",
                group: "Online",
                label: "Damage numbers",
                note: "On: on an online server, the damage of your hits rises over what they struck and the damage you take shows in red; a critical's marked. Off: not shown.",
                switches: "",
                get: |w| w.resource::<CombatText>().on,
                set: |w, on| {
                    info!("combat text: {}", if on { "on" } else { "off" });
                    w.resource_mut::<CombatText>().on = on;
                },
                slider: None,
            },
        );
    }
}

/// The actors this player struck (before the health bars take them).
fn note_struck(time: Res<Time>, feedback: Option<Res<crate::combat::HitFeedback>>, mut text: ResMut<CombatText>) {
    let now = time.elapsed_secs();
    if let Some(f) = feedback {
        for t in &f.struck {
            text.struck.retain(|(r, _)| *r != t.0);
            text.struck.push((t.0, now));
        }
    }
    text.struck.retain(|(_, at)| now - at <= STRUCK_WINDOW);
}

/// The hit credit heard placed over its actors.
fn place(
    time: Res<Time>,
    mut text: ResMut<CombatText>,
    sim: Option<Res<SimState>>,
    mates: Res<SocialMates>,
    bodies: Query<&crate::RefVisual, With<crate::hitvol::ActorBoundsCandidate>>,
) {
    let now = time.elapsed_secs();
    let text = &mut *text;
    let heard = std::mem::take(&mut text.heard);
    let taken = std::mem::take(&mut text.taken);
    if !text.on {
        text.shown.clear();
        return;
    }
    for (amount, critical) in taken {
        let dealt = amount.max(0.0).round() as u32;
        if dealt == 0 {
            continue;
        }
        info!("combat text: took {dealt}{}", if critical { " (critical)" } else { "" });
        text.shown.push(Pop { reference: FormId::PLAYER_REF.0, feet: [0.0; 3], dealt, critical, taken: true, born: now, aside: 0.0 });
    }
    for Heard { target, player, dealt, critical } in heard {
        let known = |r: u32| bodies.iter().any(|v| v.0 == r) || mates.mates.iter().any(|m| m.reference == r) || sim.as_deref().is_some_and(|s| s.world.peek(FormId(r)).is_some());
        // Another player: its puppet here, by its public id.
        let mate = (player != 0).then(|| mates.mates.iter().find(|m| m.id == player).map(|m| m.reference)).flatten();
        let Some(reference) = mate.or_else(|| anchor(target, known, &text.struck, now)) else {
            info!("combat text: {dealt} on {target:08X} not shown: no such actor here");
            continue;
        };
        let feet = mates.mates.iter().find(|m| m.reference == reference).map(|m| m.feet).or_else(|| sim.as_deref().and_then(|s| s.world.peek(FormId(reference))).map(|s| s.pos)).unwrap_or([0.0; 3]);
        info!("combat text: {dealt} on {reference:08X}{}{}", if critical { " (critical)" } else { "" }, if reference != target { format!(" (the server's {target:08X})") } else { String::new() });
        let aside = ASIDE[text.count as usize % ASIDE.len()];
        text.count = text.count.wrapping_add(1);
        text.shown.push(Pop { reference, feet, dealt, critical, taken: false, born: now, aside });
        if text.shown.len() > MAX_SHOWN {
            text.shown.remove(0);
        }
    }
    text.shown.retain(|p| pop_look(now - p.born, p.critical).is_some());
}

/// What one number looks like this frame ([`draw`] makes it again when it changes).
#[derive(Debug, Clone, PartialEq)]
struct Look {
    dealt: u32,
    critical: bool,
    taken: bool,
    alpha: f32,
    scale: f32,
}

/// What [`draw`] reads its font from.
type FontSource<'w> = (Option<Res<'w, GameData>>, Option<Res<'w, CompressedImageFormatSupport>>, ResMut<'w, Assets<Image>>);

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    time: Res<Time>,
    mut text: ResMut<CombatText>,
    state: Res<State<PlayState>>,
    (pipboy, glance): (Option<Res<crate::pipboy::PipBoy>>, Option<Res<crate::pipboy::glance::Glance>>),
    mates: Res<SocialMates>,
    bodies: Query<(&crate::RefVisual, &GlobalTransform), With<crate::hitvol::ActorBoundsCandidate>>,
    cameras: Query<(&Camera, &GlobalTransform), With<PlayerCamera>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (data, formats, mut images): FontSource,
    mut kit: Local<Option<(Face, String)>>,
    mut last: Local<Vec<(Look, Entity)>>,
) {
    let now = time.elapsed_secs();
    let playing = matches!(*state.get(), PlayState::Playing) && !crate::reticle::pipboy_hides_crosshair(pipboy.as_deref(), glance.as_deref());
    let (Ok((cam, ct)), Ok(window)) = (cameras.single(), windows.single()) else {
        for (_, e) in last.drain(..) {
            commands.entity(e).despawn();
        }
        return;
    };
    let size = window.size();
    let mut want: Vec<(Look, Vec2)> = Vec::new();
    if playing && text.on {
        for p in text.shown.iter_mut() {
            let Some((rise, alpha, scale)) = pop_look(now - p.born, p.critical) else { continue };
            // Over its drawn body this frame; where it was last seen once gone.
            if let Some(f) = bodies.iter().find(|(v, _)| v.0 == p.reference).map(|(_, t)| space::to_game(t.translation())).or_else(|| mates.mates.iter().find(|m| m.reference == p.reference && m.here).map(|m| m.feet)) {
                p.feet = f;
            }
            let at = [p.feet[0], p.feet[1], p.feet[2] + BODY_LIFT];
            let seen = crate::world_marks::on_screen(cam, ct, size, at).filter(|(s, front)| *front && (0.0..=1.0).contains(&s.x) && (0.0..=1.0).contains(&s.y)).map(|(s, _)| s);
            // This player's own body off the screen (first person): under the crosshair.
            let at_body = seen.filter(|_| !p.taken || bodies.iter().any(|(v, _)| v.0 == p.reference));
            let Some(s) = at_body.or(p.taken.then_some(TAKEN_AT)) else { continue };
            let s = Vec2::new(s.x + p.aside * size.y / size.x.max(1.0), s.y - rise);
            if !(0.0..=1.0).contains(&s.x) || !(0.0..=1.0).contains(&s.y) {
                continue;
            }
            want.push((Look { dealt: p.dealt, critical: p.critical, taken: p.taken, alpha, scale }, s));
        }
    }
    if !want.is_empty() && kit.is_none() {
        let bc = crate::interface::bc_supported(formats.as_deref());
        let f = face(FONT_FILES[2], plain_font(20.0, 10.0), data.as_deref(), &mut images, bc);
        let word = fnv_util::words::tr("Crit").to_string();
        let word = if writable(&f, &word) { word } else { "Crit".to_string() };
        *kit = Some((f, word));
    }
    let kept = want.len().min(last.len());
    for (_, e) in last.drain(kept..) {
        commands.entity(e).despawn();
    }
    let Some((kit, word)) = kit.as_ref() else { return };
    let line_h = kit.font.size.max(16.0);
    let base = crate::interface::line_base(kit);
    for (k, (look, s)) in want.iter().enumerate() {
        let node = Node { position_type: PositionType::Absolute, left: Val::Px(s.x * size.x), top: Val::Px(s.y * size.y), width: Val::Px(0.0), height: Val::Px(0.0), ..default() };
        if let Some((was, e)) = last.get(k) {
            if was == look {
                commands.entity(*e).insert(node);
                continue;
            }
            commands.entity(*e).despawn();
        }
        let root = commands.spawn((PopRoot, crate::safe_zone::SafeZoneIgnore, node, GlobalZIndex(4), UiTransform::from_scale(Vec2::splat(look.scale)))).id();
        match last.get_mut(k) {
            Some(l) => *l = (look.clone(), root),
            None => last.push((look.clone(), root)),
        }
        // A critical's word in the letters the font has ([`writable`]).
        let shown = pop_text(look.dealt, look.critical, look.taken, word);
        // The HUD's look: the glow font in the number's colour ([`pop_rgb`]) over a halo of
        // the same colour, dark, as the HUD's words stand out over the world.
        let rgb = pop_rgb(look.taken, look.critical, crate::interface::hud_rgb());
        let color = Color::srgb_u8(rgb[0], rgb[1], rgb[2]).with_alpha(look.alpha);
        let edge = crate::interface::tint(rgb, 40.0).with_alpha(look.alpha * 0.75);
        commands.entity(root).with_children(|p| {
            let Some(line) = kit.font.lines(&shown, None).into_iter().next() else { return };
            let top = -line_h / 2.0;
            for (dx, dy) in [(-EDGE, -EDGE), (EDGE, EDGE), (-EDGE, EDGE), (EDGE, -EDGE)] {
                set_line(p, kit, &line, -line.width / 2.0 + dx, top + base + dy, edge);
            }
            set_line(p, kit, &line, -line.width / 2.0, top + base, color);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_are_the_huds_colour_and_criticals_red() {
        let amber = [255, 182, 66];
        assert_eq!(pop_rgb(false, false, amber), amber);
        assert_eq!(pop_rgb(false, true, amber), CRIT_RGB);
        assert_eq!(pop_rgb(true, true, amber), CRIT_RGB);
        assert_ne!(pop_rgb(true, false, amber), CRIT_RGB, "the damage taken tells apart from a critical");
    }

    #[test]
    fn a_number_tells_its_damage_and_a_critical_is_marked() {
        assert_eq!(pop_text(37, false, false, "Crit"), "37");
        assert_eq!(pop_text(84, true, false, "Crit"), "Crit 84");
        assert_eq!(pop_text(12, false, true, "Crit"), "-12");
        assert_eq!(pop_text(30, true, true, "Crit"), "Crit -30");
    }

    #[test]
    fn a_number_rises_fades_and_goes() {
        let (r0, a0, s0) = pop_look(0.0, false).unwrap();
        let (r1, a1, _) = pop_look(LIFE * 0.9, false).unwrap();
        assert_eq!((r0, a0, s0), (0.0, 1.0, 1.0));
        assert!(r1 > r0 && r1 <= RISE && a1 < a0);
        assert!(pop_look(LIFE, false).is_none());
        assert!(pop_look(LIFE + 0.1, true).is_some(), "a critical stays longer");
        let (_, _, pop) = pop_look(0.0, true).unwrap();
        let (_, _, settled) = pop_look(0.5, true).unwrap();
        assert!(pop > settled && (settled - CRIT_SCALE).abs() < 0.1);
    }

    #[test]
    fn an_unknown_target_is_the_one_struck_last() {
        let struck = [(0xA, 10.0), (0xFE00_C001, 10.5)];
        assert_eq!(anchor(0x5, |r| r == 0x5, &struck, 11.0), Some(0x5));
        assert_eq!(anchor(0x99, |_| false, &struck, 11.0), Some(0xFE00_C001));
        assert_eq!(anchor(0x99, |_| false, &struck, 20.0), None, "too long ago");
    }
}
