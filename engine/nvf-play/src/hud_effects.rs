//! The status effects over the health piece: a row of pictures, one for each thing
//! taking effect on the player now, with the time it has left under it (the owner,
//! 2026-12-16: "over the HP, a panel of status effects, so that it is seen which effects
//! are on us"). NVForever's own piece [design: the original's HUD has none; the Pip-Boy's
//! STATS > EFFECTS list is where it shows them].
//!
//! - **What is shown** ([`gather`]): the player's active effects that are not held
//!   inactive (a condition failing) and not a worn item's (those last while it is worn and
//!   are on the Pip-Boy's list), grouped by what they came from: an aid item (ALCH: chems,
//!   food, drinks, a Stimpak's healing, a Stealth Boy), an addiction, disease or poison
//!   (SPEL of those types: the withdrawal), a weapon's effect a hit left (ENCH of type
//!   Weapon: poison, burning). Abilities (perks, the needs' and radiation's stages, which
//!   the words beside "HP" show, `crate::hud_needs`) are left out.
//! - **Each picture**: the item's or spell's picture (its ICON, else its first base
//!   effect's), in the HUD's colour, red for a harmful one ([`Shown::harmful`]: all its
//!   base effects Detrimental, or an addiction, disease, poison or weapon's effect); with
//!   no picture, the name's first letters in its box. Under it the time left
//!   ([`time_text`]); one that lasts until cured (an addiction) has none.
//! - **Order**: the harmful first, then the soonest to end; at most [`MOST`], the rest
//!   counted as "+n".
//! - **Place**: over the health piece's top, from its compass's left
//!   (`crate::hud`), hidden with the HUD (and with the Hide HUD key's needs part). The
//!   online chat starts above it (`crate::chat`).
//!
//! Log: `hud effects: ...` when the row changes (names and seconds rounded to tens).

use crate::hud::{HudHidden, HudSet, HudView, HP_PANEL, MARGIN_X, MARGIN_Y};
use crate::interface::{amber, at, bc_supported, u, Pictures};
use crate::reticle::crime_colour;
use crate::script::ScriptState;
use crate::start_menu::{text, Faces};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use fnv_game::data::MagicEffectDef;
use fnv_game::game::ActiveEffect;
use fnv_sim::FormId;
use nvf_assets::GameData;

/// A picture's box, the step from one to the next and the time line's height under it,
/// in interface units [design]. The step leaves room for a time as wide as "4:55" (at 42
/// two such times ran into each other, batch 15).
const SLOT: f32 = 36.0;
const STEP: f32 = 50.0;
const TIME_H: f32 = 18.0;
/// The picture inside its box [design].
const PICTURE: f32 = 30.0;
/// The row's left, in line with the compass window's (20 in from the health piece's
/// left, `crate::hud` `COMPASS_AT`), and its bottom, just over the health piece [design].
const LEFT: f32 = MARGIN_X + 20.0;
pub(crate) const BOTTOM: f32 = MARGIN_Y + HP_PANEL.y + 4.0;
/// The row's height: where the online chat may start (`crate::chat`).
pub(crate) const TOP: f32 = BOTTOM + SLOT + TIME_H;
/// The most pictures in the row [design].
pub const MOST: usize = 10;

/// SPEL types that are shown: 1 Disease, 5 Poison, 10 Addiction [documented: xEdit
/// wbDefinitionsFNV.pas SPEL, `fnv_game::data::GameData::spell_types`].
const SHOWN_SPELLS: [i64; 3] = [1, 5, 10];
/// ENCH type 2: a weapon's, applied by a hit [documented: `GameData::enchantment_types`].
const WEAPON_ENCH: u32 = 2;

/// What an effect's source is, for [`gather`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// An aid item (ALCH): shown, harmful only when all its effects are Detrimental.
    Aid,
    /// An addiction, disease or poison spell, or a weapon's enchantment: shown, harmful.
    Affliction,
    /// Anything else (abilities, powers, worn apparel): not shown.
    Hidden,
}

/// One picture of the row, as gathered from the game.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub source: FormId,
    /// Seconds left (the longest of its effects'); `None` for one that lasts until it is
    /// taken away.
    pub left: Option<f64>,
    pub harmful: bool,
}

/// The pictures of the row from the game's active effects on `player`: grouped by source
/// in the order they started, `kind` of each source and `detrimental` of each base effect
/// (MGEF) deciding as the module says; sorted harmful first, then by time left (lasting
/// ones last). An aid item whose effects all ended (instant ones) is left out.
pub fn gather(effects: &[ActiveEffect], player: FormId, kind: impl Fn(FormId) -> Kind, detrimental: impl Fn(FormId) -> bool) -> Vec<Shown> {
    let mut out: Vec<(Shown, bool)> = Vec::new();
    // A chem's usage monitor (EFID 0x14F, 30 game hours) is the addiction rule's counter, not
    // an effect on the player: without this a chem's picture read "29h" (batch 15).
    for e in effects.iter().filter(|e| e.target == player && !e.inactive && e.worn.is_none() && e.effect != fnv_game::aid::USAGE_MONITOR) {
        let k = kind(e.source);
        if k == Kind::Hidden {
            continue;
        }
        let left = if e.permanent || e.duration <= 0.0 { None } else { Some((e.duration - e.elapsed).max(0.0)) };
        let bad = detrimental(e.effect);
        match out.iter_mut().find(|(s, _)| s.source == e.source) {
            Some((s, all_bad)) => {
                s.left = match (s.left, left) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    _ => None,
                };
                *all_bad &= bad;
            }
            None => out.push((Shown { source: e.source, left, harmful: false }, bad)),
        }
    }
    let mut shown: Vec<Shown> = out
        .into_iter()
        .map(|(mut s, all_bad)| {
            s.harmful = match kind(s.source) {
                Kind::Affliction => true,
                _ => all_bad,
            };
            s
        })
        // An aid item's instant effects (a lasting `None` of a 0-second effect) end at once.
        .filter(|s| !(kind(s.source) == Kind::Aid && s.left.is_none_or(|l| l < 0.5) && !lasting_aid(effects, player, s.source)))
        .collect();
    shown.sort_by(|a, b| b.harmful.cmp(&a.harmful).then_with(|| a.left.unwrap_or(f64::INFINITY).total_cmp(&b.left.unwrap_or(f64::INFINITY))));
    shown
}

/// An aid item's effect that lasts (permanent): kept though it has no time left.
fn lasting_aid(effects: &[ActiveEffect], player: FormId, source: FormId) -> bool {
    effects.iter().any(|e| e.target == player && e.source == source && e.permanent && !e.inactive)
}

/// The time under a picture: seconds under a minute ("45s"), minutes and seconds under ten
/// minutes ("3:05"), minutes under an hour ("12m"), else hours ("2h"); nothing for one that
/// lasts [design].
pub fn time_text(left: Option<f64>) -> String {
    let Some(left) = left else { return String::new() };
    let s = left.ceil().max(0.0) as u64;
    match s {
        0..=59 => format!("{s}s"),
        60..=599 => format!("{}:{:02}", s / 60, s % 60),
        600..=3599 => format!("{}m", s / 60),
        _ => format!("{}h", s / 3600),
    }
}

/// A name's first letters, for a picture missing: up to two, in capitals [design].
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace().filter_map(|w| w.chars().find(|c| c.is_alphanumeric()));
    match (words.next(), words.next()) {
        (Some(a), Some(b)) => format!("{a}{b}").to_uppercase(),
        (Some(_), None) => name.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase(),
        _ => "?".into(),
    }
}

/// The row as drawn: per picture its source, time text and harm, and the "+n" count.
#[derive(Clone, Debug, Default, PartialEq)]
struct Drawn {
    slots: Vec<(FormId, String, bool)>,
    more: usize,
}

#[derive(Component)]
struct EffectsRoot;

pub struct HudEffectsPlugin;

impl Plugin for HudEffectsPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, draw.after(HudSet).in_set(PlaySet::Ui));
    }
}

/// The source's kind from the game's data.
fn kind_of(data: &fnv_game::data::GameData, source: FormId) -> Kind {
    match data.sig(source).as_ref().map(|s| &s[..]) {
        Some(b"ALCH") => Kind::Aid,
        Some(b"SPEL") if data.spell_types.get(&source).is_some_and(|t| SHOWN_SPELLS.contains(t)) => Kind::Affliction,
        Some(b"ENCH") if data.enchantment_types.get(&source) == Some(&WEAPON_ENCH) => Kind::Affliction,
        _ => Kind::Hidden,
    }
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn draw(
    mut commands: Commands,
    view: Res<HudView>,
    hidden: Option<Res<HudHidden>>,
    script: Option<Res<ScriptState>>,
    play: Option<Res<crate::PlayWorld>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    (mut forms, mut pictures, mut faces, mut last): (Local<Option<crate::pipboy::stats::read::Forms>>, Local<Option<Pictures>>, Local<Option<Faces>>, Local<Option<Drawn>>),
    (roots, mut rebuild): (Query<Entity, With<EffectsRoot>>, crate::interface::HudRebuild),
) {
    let _hud = crate::interface::hud_units();
    let rebuilt = rebuild.stale();
    let on = view.shown && !view.pipboy_up && !view.kill_cam && !view.end_view && !view.slideshow && !hidden.as_deref().is_some_and(|h| h.on && h.needs);
    let Some(g) = script.as_deref().and_then(|s| s.rt.as_ref()).map(|rt| &rt.game) else { return };
    let shown = if on {
        let effects = &g.data.magic_effects;
        gather(&g.effects, FormId::PLAYER_REF, |s| kind_of(g.data, s), |m| effects.get(&m).is_some_and(|d| d.flags & MagicEffectDef::DETRIMENTAL != 0))
    } else {
        Vec::new()
    };
    let now = Drawn { slots: shown.iter().take(MOST).map(|s| (s.source, time_text(s.left), s.harmful)).collect(), more: shown.len().saturating_sub(MOST) };
    if !rebuilt && last.as_ref() == Some(&now) {
        return;
    }
    // The log, when what is shown changes (not each second's count).
    let names = |d: &Drawn| d.slots.iter().map(|(s, _, h)| (*s, *h)).collect::<Vec<_>>();
    if last.as_ref().map(names) != Some(names(&now)) {
        let list: Vec<String> = shown.iter().take(MOST).map(|s| format!("{} {}{}", g.data.name(s.source), s.left.map_or("lasting".into(), |l| format!("{:.0}s", (l / 10.0).round() * 10.0)), if s.harmful { " harmful" } else { "" })).collect();
        info!("hud effects: {} shown{}{}", now.slots.len(), if list.is_empty() { String::new() } else { format!(": {}", list.join(", ")) }, if now.more > 0 { format!(" (+{} more)", now.more) } else { String::new() });
    }
    for e in &roots {
        commands.entity(e).try_despawn();
    }
    *last = Some(now.clone());
    if now.slots.is_empty() {
        return;
    }
    let bc = bc_supported(formats.as_deref());
    if forms.is_none() {
        *forms = play.as_ref().map(|p| crate::pipboy::stats::read::Forms::new(p.lo, p.schema));
    }
    let pictures = pictures.get_or_insert_with(|| Pictures::load(data.as_deref()));
    let faces = faces.get_or_insert_with(|| Faces::load(data.as_deref(), &mut images, bc));
    let width = now.slots.len() as f32 * STEP + if now.more > 0 { STEP } else { 0.0 };
    let root = Node { position_type: PositionType::Absolute, left: u(LEFT), bottom: u(BOTTOM), width: u(width), height: u(SLOT + TIME_H), ..default() };
    commands.spawn((EffectsRoot, root, GlobalZIndex(60), Pickable::IGNORE)).with_children(|p| {
        for (i, (source, time, harmful)) in now.slots.iter().enumerate() {
            let x = i as f32 * STEP;
            let colour = if *harmful { crime_colour() } else { amber(255.0) };
            // The name and picture: the source's, else its first base effect's picture.
            let (name, icon) = match forms.as_mut() {
                Some(f) => {
                    let t = f.text(source.0).clone();
                    let icon = t.icon.clone().or_else(|| g.effects.iter().find(|e| e.source == *source).and_then(|e| f.text(e.effect.0).icon.clone()));
                    (t.name, icon)
                }
                None => (g.data.name(*source), None),
            };
            let mut slot = at(x, 0.0, SLOT, SLOT);
            slot.border = UiRect::all(u(1.0));
            p.spawn((slot, BorderColor::all(colour.with_alpha(0.8)), BackgroundColor(Color::BLACK.with_alpha(0.45)))).with_children(|b| {
                let pad = (SLOT - 2.0 - PICTURE) / 2.0;
                let picture = icon.as_deref().and_then(|i| pictures.picture(i, data.as_deref(), &mut images, bc));
                match picture {
                    Some((image, rect)) => {
                        b.spawn((at(pad, pad, PICTURE, PICTURE), ImageNode { rect, color: colour, image_mode: NodeImageMode::Stretch, ..ImageNode::new(image) }));
                    }
                    None => {
                        let letters = initials(&name);
                        let w = faces.small.font.lines(&letters, None).first().map_or(0.0, |l| l.width);
                        text(b, &faces.small, &letters, ((SLOT - 2.0 - w) / 2.0).max(0.0), SLOT * 0.62, colour);
                    }
                }
            });
            if !time.is_empty() {
                let w = faces.small.font.lines(time, None).first().map_or(0.0, |l| l.width);
                p.spawn(at(x, SLOT, SLOT, TIME_H)).with_children(|t| text(t, &faces.small, time, (SLOT - w) / 2.0, TIME_H * 0.85, colour));
            }
        }
        if now.more > 0 {
            let x = now.slots.len() as f32 * STEP;
            let more = format!("+{}", now.more);
            p.spawn(at(x, 0.0, SLOT, SLOT)).with_children(|t| text(t, &faces.small, &more, 2.0, SLOT * 0.62, amber(255.0)));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: FormId = FormId::PLAYER_REF;

    fn effect(source: u32, effect: u32, duration: f64, elapsed: f64) -> ActiveEffect {
        ActiveEffect { id: 0, target: P, source: FormId(source), effect: FormId(effect), index: 0, magnitude: 0, duration, elapsed, permanent: false, caster: None, script: None, change: None, usage: 0.0, worn: None, inactive: false }
    }

    fn kind(s: FormId) -> Kind {
        match s.0 {
            0x100..=0x1ff => Kind::Aid,
            0x200..=0x2ff => Kind::Affliction,
            _ => Kind::Hidden,
        }
    }

    fn bad(m: FormId) -> bool {
        m.0 >= 0x900
    }

    #[test]
    fn an_aid_items_effects_are_one_picture_with_the_longest_time_left() {
        let e = [effect(0x100, 0x10, 240.0, 40.0), effect(0x100, 0x11, 60.0, 40.0)];
        assert_eq!(gather(&e, P, kind, bad), [Shown { source: FormId(0x100), left: Some(200.0), harmful: false }]);
    }

    #[test]
    fn a_chems_usage_monitor_is_not_its_time_left() {
        let e = [effect(0x100, 0x10, 240.0, 40.0), effect(0x100, fnv_game::aid::USAGE_MONITOR.0, 108_000.0, 40.0)];
        assert_eq!(gather(&e, P, kind, bad), [Shown { source: FormId(0x100), left: Some(200.0), harmful: false }]);
        // Once its own effect is over, the monitor alone shows nothing.
        assert!(gather(&e[1..], P, kind, bad).is_empty());
    }

    #[test]
    fn abilities_worn_and_inactive_effects_and_other_actors_are_left_out() {
        let mut worn = effect(0x100, 0x10, 60.0, 0.0);
        worn.worn = Some(FormId(0x55));
        let mut off = effect(0x101, 0x10, 60.0, 0.0);
        off.inactive = true;
        let mut other = effect(0x102, 0x10, 60.0, 0.0);
        other.target = FormId(0x1234);
        let ability = effect(0x300, 0x10, 0.0, 0.0);
        assert!(gather(&[worn, off, other, ability], P, kind, bad).is_empty());
    }

    #[test]
    fn instant_aid_is_not_shown_and_a_lasting_affliction_is() {
        let instant = effect(0x100, 0x10, 0.0, 0.0);
        let mut addiction = effect(0x200, 0x10, 0.0, 0.0);
        addiction.permanent = true;
        assert_eq!(gather(&[instant, addiction], P, kind, bad), [Shown { source: FormId(0x200), left: None, harmful: true }]);
    }

    #[test]
    fn harmful_first_then_the_soonest_to_end() {
        let e = [effect(0x100, 0x10, 300.0, 0.0), effect(0x101, 0x10, 30.0, 0.0), effect(0x102, 0x901, 500.0, 0.0), effect(0x200, 0x10, 90.0, 0.0)];
        let order: Vec<u32> = gather(&e, P, kind, bad).iter().map(|s| s.source.0).collect();
        assert_eq!(order, [0x200, 0x102, 0x101, 0x100]);
    }

    #[test]
    fn an_aid_item_is_harmful_only_when_all_its_effects_are() {
        let mixed = [effect(0x100, 0x10, 60.0, 0.0), effect(0x100, 0x901, 60.0, 0.0)];
        assert!(!gather(&mixed, P, kind, bad)[0].harmful);
        let all = [effect(0x101, 0x901, 60.0, 0.0), effect(0x101, 0x902, 60.0, 0.0)];
        assert!(gather(&all, P, kind, bad)[0].harmful);
    }

    #[test]
    fn time_reads_as_seconds_minutes_or_hours() {
        assert_eq!(time_text(None), "");
        assert_eq!(time_text(Some(0.2)), "1s");
        assert_eq!(time_text(Some(45.0)), "45s");
        assert_eq!(time_text(Some(185.0)), "3:05");
        assert_eq!(time_text(Some(725.0)), "12m");
        assert_eq!(time_text(Some(7300.0)), "2h");
    }

    #[test]
    fn initials_are_two_capitals() {
        assert_eq!(initials("Jet Withdrawal"), "JW");
        assert_eq!(initials("psycho"), "PS");
        assert_eq!(initials(""), "?");
    }
}
