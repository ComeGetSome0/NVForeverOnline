//! An online server's level-up notice (the fork; the owner, 2026-12-05: the level-up
//! window "comes up by itself and takes the controls, which is bad online: the level-up
//! should show at the bottom as a notice, and a click on it open the level-up window,
//! and the C key too").
//!
//! - **On** only in an online server's player's game (nvforever's `online::client` sets
//!   [`LevelUpNotice::on`]); a game alone keeps the original's way, the menu opening by
//!   itself (`crate::xp_meter`).
//! - **When a level is earned** the meter's LEVEL UP and its sound come as before; then,
//!   instead of the menu, a small notice right over the action points' bracket says a
//!   level-up waits and how many ([`LevelUpNotice::waiting`]). It stays, through fights and menus, until the
//!   player takes it: the level is not raised before (so the server, which owns the
//!   experience and judges every level-up, online-server.md §26.13, sees nothing new until
//!   the menu's Done is sent).
//! - **Taking it**: C (not while a text field has the keys: chat, the game master window,
//!   the console) or a click on the notice (the pointer is out with the live Pip-Boy, for
//!   one). Playing and out of every menu, the level-up is taken at once (the level goes up
//!   by one and the menu opens, as before); with the live Pip-Boy up, the Pip-Boy is put
//!   away first. In any other menu the press does nothing. After the menu, a second level
//!   earned shows the notice again.
//! - **Look** (owner 2026-12-16: "on the right above AP, with the least text, in our
//!   common style"; then, on the dark panel: "an ugly black background"; then, on the
//!   filled square, 2026-12-18: "the C is off centre, the box should be see-through, just
//!   an amber frame"): no panel, as the HUD's own pieces: the key `C` in amber in a
//!   see-through square with an amber frame, centred by its ink
//!   (`crate::quick_loot::ink_centred`), and `LEVEL UP` (`LEVEL UP x2` for two) in amber
//!   beside it, both with the status list's dark shadow so that they read over a bright
//!   sky; its right edge on the AP bracket's upright (`crate::hud::RIGHT_EDGE_IN`), just
//!   over the bracket. A faint amber light under the pointer.
//! - The words are NVForever's own. Log: `levelup notice: <n> waiting`, `levelup notice:
//!   asked (<how>)`, `levelup notice: not now (<why>)`.
//! - Test aid `NVF_PLAY_TEST_LEVELUP_NOTICE=<seconds>[,<seconds>...]` (real seconds, an
//!   online aid): presses C at those times.

use crate::interface::{amber, bc_supported, u};
use crate::start_menu::{text, Faces};
use crate::ui_pointer::{Button, PointerState};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use nvf_assets::GameData;

/// The notice's height, the room between the key square and the word, and the square's
/// side. Its top (the AP bracket's top + 3 + 28 = 188 units up)
/// stays under the XP meter's amount line (194): at 34 high the meter's "+15" stood on the
/// notice's frame (batch 15, §26.150).
const HEIGHT: f32 = 28.0;
const GAP: f32 = 10.0;
const KEY: f32 = 26.0;
/// The key square's frame's thickness, and the shadow's step and colour (the status
/// list's, `crate::hud_effects`).
const FRAME: f32 = 2.0;
const SHADOW: f32 = 1.5;
const SHADE: Color = Color::srgba(0.0, 0.0, 0.0, 0.8);
/// Room between the AP bracket's top and the notice.
const OVER_AP: f32 = 3.0;
/// The key that takes the level-up, as the notice shows it.
const KEY_WORD: &str = "C";

/// The level-up by notice: whether it is on, how many levels wait, and a press to take
/// the next one.
#[derive(Resource, Debug, Default, Clone, PartialEq, Eq)]
pub struct LevelUpNotice {
    /// An online server's player's game.
    pub on: bool,
    /// The levels earned and not yet taken (0: no notice); kept by `crate::xp_meter`.
    pub waiting: u32,
    /// The player pressed C or clicked the notice: `crate::xp_meter` takes the level-up
    /// as soon as it can (this frame, or once the live Pip-Boy is put away).
    pub asked: bool,
    /// The notice can be seen this frame (the HUD or the live Pip-Boy is up).
    pub shown: bool,
}

impl LevelUpNotice {
    /// The notice's word (the key `C` stands beside it in its own box).
    pub fn line(&self) -> String {
        if self.waiting > 1 {
            format!("{} x{}", crate::xp_meter::LEVEL_UP_WORD, self.waiting)
        } else {
            crate::xp_meter::LEVEL_UP_WORD.to_string()
        }
    }
}

#[derive(Component)]
struct NoticeRoot;

#[derive(Resource)]
struct NoticeLook(Faces);

/// The panel's fill when the pointer is not over it.
#[derive(Component)]
struct Rest(Color);

/// `NVF_PLAY_TEST_LEVELUP_NOTICE`'s presses, soonest first.
#[derive(Resource, Default)]
struct NoticeAid(Vec<f32>);

pub struct LevelUpNoticePlugin;

impl Plugin for LevelUpNoticePlugin {
    fn build(&self, app: &mut App) {
        let mut aid: Vec<f32> = crate::online_aid("NVF_PLAY_TEST_LEVELUP_NOTICE").unwrap_or_default().split(',').filter_map(|s| s.trim().parse().ok()).collect();
        aid.sort_by(f32::total_cmp);
        app.init_resource::<LevelUpNotice>().insert_resource(NoticeAid(aid)).add_systems(Update, (ask, draw, hover).chain().in_set(PlaySet::Ui).before(crate::xp_meter::XpMeterSet));
    }
}

/// C or a click on the notice asks for the level-up.
#[allow(clippy::too_many_arguments)]
fn ask(
    mut notice: ResMut<LevelUpNotice>,
    keys: Res<ButtonInput<KeyCode>>,
    state: Res<State<crate::PlayState>>,
    capture: Option<Res<crate::bindings::KeyboardCapture>>,
    console: Option<Res<crate::console::Console>>,
    real: Res<Time<Real>>,
    mut aid: ResMut<NoticeAid>,
    clicks: Query<&PointerState, (Changed<PointerState>, With<NoticeRoot>)>,
) {
    if !notice.on || notice.waiting == 0 {
        notice.asked = false;
        return;
    }
    let mut how = None;
    let now = real.elapsed_secs();
    while aid.0.first().is_some_and(|t| *t <= now) {
        aid.0.remove(0);
        how = Some("test aid NVF_PLAY_TEST_LEVELUP_NOTICE");
    }
    let typing = capture.is_some_and(|c| c.0) || console.is_some_and(|c| c.open);
    if *state.get() == crate::PlayState::Playing && !typing && keys.just_pressed(KeyCode::KeyC) {
        how = Some("C");
    }
    if notice.shown && clicks.iter().any(|p| *p == PointerState::Pressed) {
        how = Some("a click on the notice");
    }
    if let Some(how) = how {
        if !notice.asked {
            info!("levelup notice: asked ({how})");
        }
        notice.asked = true;
    }
}

/// The notice over the AP bracket while a level-up waits.
#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    notice: Res<LevelUpNotice>,
    look: Option<Res<NoticeLook>>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    roots: Query<Entity, With<NoticeRoot>>,
    building: Option<Res<crate::online::build::Build>>,
    mut last: Local<Option<Option<String>>>,
) {
    // Not over the placing mode's bar (C still asks).
    let building = building.is_some_and(|b| b.is_open());
    let key = (!building && notice.on && notice.shown && notice.waiting > 0).then(|| notice.line());
    if last.as_ref() == Some(&key) {
        return;
    }
    if last.as_ref().and_then(|k| k.as_ref()).is_none() && key.is_some() {
        info!("levelup notice: {} waiting", notice.waiting);
    }
    *last = Some(key.clone());
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some(line) = key else { return };
    let Some(look) = look else {
        let faces = Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref()));
        commands.insert_resource(NoticeLook(faces));
        *last = None;
        return;
    };
    let face = &look.0.small;
    let word = crate::quick_loot::ink_width(face, &line);
    let width = KEY + GAP + word;
    let at = |x: f32, y: f32, w: f32, h: f32| Node { position_type: PositionType::Absolute, left: u(x), top: u(y), width: u(w), height: u(h), ..default() };
    let key_y = (HEIGHT - KEY) / 2.0;
    let colour = amber(255.0);
    // The capitals' baseline that puts their ink in the middle of a line `h` high.
    let base = |h: f32| (h + crate::quick_loot::cap(face)) / 2.0;
    let key_x = crate::quick_loot::ink_centred(face, KEY_WORD, KEY);
    commands
        .spawn((
            NoticeRoot,
            Button,
            Node {
                position_type: PositionType::Absolute,
                right: u(crate::hud::RIGHT_EDGE_IN),
                bottom: u(crate::hud::AP_TOP + OVER_AP),
                width: u(width),
                height: u(HEIGHT),
                ..default()
            },
            GlobalZIndex(80),
            BackgroundColor(Color::NONE),
            Rest(Color::NONE),
        ))
        .with_children(|p| {
            // The frame alone, nothing inside it: the letter is the notice's own child, so
            // that the frame's thickness does not move it.
            p.spawn((Node { border: UiRect::all(u(FRAME)), ..at(0.0, key_y, KEY, KEY) }, BorderColor::all(colour)));
            p.spawn(at(0.0, key_y, KEY, KEY)).with_children(|n| {
                text(n, face, KEY_WORD, key_x + SHADOW, base(KEY) + SHADOW, SHADE);
                text(n, face, KEY_WORD, key_x, base(KEY), colour);
            });
            p.spawn(at(KEY + GAP, 0.0, word, HEIGHT)).with_children(|n| {
                text(n, face, &line, SHADOW, base(HEIGHT) + SHADOW, SHADE);
                text(n, face, &line, 0.0, base(HEIGHT), colour);
            });
        });
}

/// The notice is lit under the pointer, as the server windows' pieces.
#[allow(clippy::type_complexity)]
fn hover(mut pieces: Query<(&PointerState, &Rest, &mut BackgroundColor), (Changed<PointerState>, With<NoticeRoot>)>) {
    for (state, rest, mut fill) in &mut pieces {
        fill.0 = match state {
            PointerState::None => rest.0,
            _ => amber(255.0).with_alpha(0.12),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_notice_says_how_many_levels_wait() {
        let one = LevelUpNotice { on: true, waiting: 1, ..Default::default() };
        assert_eq!(one.line(), "LEVEL UP");
        let two = LevelUpNotice { on: true, waiting: 2, ..Default::default() };
        assert_eq!(two.line(), "LEVEL UP x2");
    }
}
