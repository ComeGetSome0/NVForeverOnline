//! The capture of a point this player stands in, on its screen (docs/design/online-server.md
//! §26.293; the owner, 2026-12-28): what is captured and by whom, the time left, how many of
//! the capturing faction are in the zone of those it needs, and a bar that fills to the end.
//! The server says it (`repl::Faction::Capture`, nvforever's `online::faction_tags`) to
//! everyone in the zone, the capturers and their foes, as it changes and every few seconds;
//! this game counts the seconds between.
//!
//! At the top of the screen, in the middle, with the HUD [design: clear of the combat's
//! crosshair at the right]. The words are the server's, in the player's language. Off a
//! server, or out of the zone, nothing is drawn. Log: `capture: ...`.

use crate::hud::{HudSet, HudView, MARGIN_Y};
use crate::interface::{amber, at, bc_supported, u};
use crate::start_menu::{text, Faces};
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use nvf_assets::GameData;
use std::sync::Mutex;
use std::time::Instant;

/// The panel's width, a line, the bar's height, interface units.
const WIDTH: f32 = 520.0;
const LINE: f32 = 30.0;
const BAR: f32 = 8.0;
const SHADOW: Color = Color::srgba(0.0, 0.0, 0.0, 0.7);

/// What the server says of the capture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub title: String,
    pub by: String,
    /// Seconds to its end, and its whole time.
    pub left: u16,
    pub whole: u16,
    pub here: u8,
    pub need: u8,
}

static TOLD: Mutex<Option<(Told, Instant)>> = Mutex::new(None);

/// The server says it (`None`: no capture where this player stands).
pub fn told(what: Option<Told>) {
    let mut t = TOLD.lock().unwrap_or_else(|e| e.into_inner());
    match (&what, t.as_ref()) {
        (Some(w), None) => info!("capture: {} by {}, {} s left, {} of {} there", w.title, w.by, w.left, w.here, w.need),
        (None, Some((w, _))) => info!("capture: {}: over, or left", w.title),
        _ => {}
    }
    *t = what.map(|w| (w, Instant::now()));
}

/// The seconds left of `t`, `since` seconds after it was told.
fn left(t: &Told, since: f32) -> u16 {
    (f32::from(t.left) - since).ceil().max(0.0) as u16
}

/// Seconds as `m:ss`.
fn clock(seconds: u16) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The part of the whole time gone with `left` seconds to go.
fn part(whole: u16, left: u16) -> f32 {
    if whole == 0 {
        return 0.0;
    }
    (1.0 - f32::from(left) / f32::from(whole)).clamp(0.0, 1.0)
}

/// What is on the screen: the server's words and the seconds shown.
type Drawn = (Told, u16);

#[derive(Component)]
struct CaptureRoot;

pub struct CapturePlugin;

impl Plugin for CapturePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Update, draw.after(HudSet).in_set(PlaySet::Ui));
    }
}

fn draw(
    mut commands: Commands,
    view: Res<HudView>,
    data: Option<Res<GameData>>,
    mut images: ResMut<Assets<Image>>,
    formats: Option<Res<CompressedImageFormatSupport>>,
    (mut faces, mut last): (Local<Option<Faces>>, Local<Option<Drawn>>),
    (roots, mut rebuild): (Query<Entity, With<CaptureRoot>>, crate::interface::HudRebuild),
) {
    let _hud = crate::interface::hud_units();
    let rebuilt = rebuild.stale();
    let on = view.shown && !view.pipboy_up && !view.kill_cam && !view.end_view && !view.slideshow;
    let now = TOLD.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|_| on).map(|(t, at)| (t.clone(), left(t, at.elapsed().as_secs_f32())));
    // The seconds alone tell two of the server's words of one capture apart.
    let same = |a: &Drawn, b: &Drawn| a.1 == b.1 && Told { left: 0, ..a.0.clone() } == Told { left: 0, ..b.0.clone() };
    if !rebuilt && (last.is_none() && now.is_none() || last.as_ref().zip(now.as_ref()).is_some_and(|(a, b)| same(a, b))) {
        return;
    }
    for e in &roots {
        commands.entity(e).try_despawn();
    }
    last.clone_from(&now);
    let Some((t, secs)) = now else { return };
    let faces = faces.get_or_insert_with(|| Faces::load(data.as_deref(), &mut images, bc_supported(formats.as_deref())));
    let face = &faces.small;
    let lines = [t.title.clone(), format!("{}   {}   {}/{}", t.by, clock(secs), t.here, t.need)];
    let root = Node { position_type: PositionType::Absolute, left: Val::Percent(50.0), top: u(MARGIN_Y), margin: UiRect { left: u(-WIDTH / 2.0), ..default() }, width: u(WIDTH), height: u(LINE * 2.0 + BAR + 6.0), ..default() };
    commands.spawn((CaptureRoot, root, GlobalZIndex(60), Pickable::IGNORE)).with_children(|p| {
        for (i, line) in lines.iter().enumerate() {
            let x = (WIDTH - crate::quick_loot::ink_width(face, line)) / 2.0;
            let base = LINE * (i as f32 + 0.8);
            text(p, face, line, x + 1.5, base + 1.5, SHADOW);
            text(p, face, line, x, base, amber(255.0));
        }
        let y = LINE * 2.0 + 6.0;
        p.spawn((at(0.0, y, WIDTH, BAR), BackgroundColor(SHADOW)));
        p.spawn((at(0.0, y, WIDTH * part(t.whole, secs), BAR), BackgroundColor(amber(255.0))));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_counts_down_between_the_servers_words() {
        let t = Told { title: "Hoover Dam".into(), by: "Khans".into(), left: 754, whole: 900, here: 5, need: 5 };
        assert_eq!((left(&t, 0.0), left(&t, 3.5), left(&t, 9000.0)), (754, 751, 0));
        assert_eq!((clock(754), clock(9), clock(0)), ("12:34".to_string(), "0:09".to_string(), "0:00".to_string()));
        assert_eq!((part(900, 900), part(900, 450), part(900, 0), part(0, 5)), (0.0, 0.5, 1.0, 0.0));
    }
}
