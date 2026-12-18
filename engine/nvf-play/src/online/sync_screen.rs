//! The syncing screen's look (online-server.md §26.91; the owner, 2026-12-10: "no Syncing
//! screen: a nice progress bar there, with one's own picture as the background") [design].
//!
//! While [`SyncingScreen`] is up (a join: `nvforever`'s `online/syncing.rs` decides), over
//! the game and the HUD and under the loading screen:
//!
//! - **The background**: black with the Swift Learner outlines ([`crate::sync_icon`]) in
//!   the middle, or the player's own picture covering the window (cropped evenly, never
//!   stretched) with its lower part darkened so the bar reads on any picture.
//! - **The bar**, low in the middle, in the HUD's colour: a thin frame around
//!   [`SEGMENTS`] blocks, lit up to the progress; over it the step's words on the left
//!   and the percent on the right; under it the detail line ([`SyncingDetail`]: the
//!   server's files being fetched).
//!   Not while the log-in form is over the screen (`crate::account_screen`): only the
//!   background then.
//! - **The progress** ([`SyncingProgress`]): steps reached, not a clock. The bar eases to
//!   a step, creeps on a little so a long step is not a still picture, and never goes
//!   back ([`eased`]); bytes fetched of a known total are shown as they are.
//! - **Alive while it waits** (§26.174; the owner, 2026-12-18: the bar "does nothing"
//!   on a step that takes seconds): a glow runs over the blocks not yet lit, from the
//!   last lit one to the bar's end and again ([`glow`]), so a step that is waited for
//!   never looks like a stopped program.
//!
//! **One's own picture** ([`backgrounds`]): `online-loading.png` beside the program, and
//! every `.png` in the folder `online-loading` beside it (one of them each time the
//! screen comes up); `NVF_ONLINE_LOADING_IMAGE` names another file or folder instead. PNG,
//! 8 bits a channel, RGB or RGBA, up to [`MAX_SIDE`] a side. A server's owner hands a
//! picture to the players with the build they are given. Nothing is written anywhere.
//!
//! Log: `online syncing screen: ...`.

use super::downed::{SyncingDetail, SyncingProgress, SyncingScreen, SYNC_ICON, SYNC_TEXT};
use crate::interface::{amber, at, face, plain_font, scaled_face, Face};
use bevy::asset::RenderAssetUsages;
use bevy::image::{CompressedImageFormatSupport, ImageSampler};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::PrimaryWindow;
use nvf_assets::GameData;
use std::path::{Path, PathBuf};

/// Over the game and the HUD, under the loading screen (200).
const SYNC_Z: i32 = 150;
/// The picture's side on the black screen, interface units (960 high).
const ICON_SIZE: f32 = 128.0;
/// The bar's blocks.
pub const SEGMENTS: usize = 40;
/// The bar: its widest, its part of the window's width, its height, its top above the
/// window's bottom, the gap between blocks, the frame's line and its distance from the
/// blocks, interface units.
const BAR_MAX: f32 = 760.0;
const BAR_PART: f32 = 0.56;
const BAR_HEIGHT: f32 = 18.0;
const BAR_FROM_BOTTOM: f32 = 132.0;
const GAP: f32 = 3.0;
const LINE: f32 = 2.0;
const PAD: f32 = 5.0;
/// An unlit block's strength.
const UNLIT: f32 = 0.14;
/// The words' size against the HUD's large face, and the detail line's.
const WORDS: f32 = 0.72;
const DETAIL: f32 = 0.55;
/// How far past a step the bar creeps while the next has not come, and how fast it gets
/// there (a part of what is left, a second); how fast it eases to a step reached.
const CREEP: f32 = 0.09;
const CREEP_RATE: f32 = 0.25;
const EASE_RATE: f32 = 5.0;
/// The glow over the unlit blocks: blocks a second, and how many blocks its tail is.
const GLOW_RATE: f32 = 22.0;
const GLOW_TAIL: usize = 3;
/// The glow's strongest (its head; the tail fades to [`UNLIT`]).
const GLOW: f32 = 0.6;
/// A background picture's longest side, pixels, and its file's largest size, bytes.
pub const MAX_SIDE: u32 = 8192;
const MAX_FILE: u64 = 64 << 20;
/// The file and the folder beside the program, and the variable naming another.
pub const FILE: &str = "online-loading.png";
pub const FOLDER: &str = "online-loading";
pub const ENV: &str = "NVF_ONLINE_LOADING_IMAGE";

#[derive(Component)]
pub(super) struct SyncingRoot;

/// One of the bar's blocks, counted from the left.
#[derive(Component)]
pub(super) struct Block(usize);

/// The bar's fraction a frame of `dt` seconds later (module notes), from the one `shown`.
pub fn eased(shown: f32, to: SyncingProgress, dt: f32) -> f32 {
    let goal = to.fraction.clamp(0.0, 1.0);
    if to.measured {
        return goal;
    }
    let dt = dt.max(0.0);
    if shown < goal {
        // To the step: a part of the way each frame, and never slower than a crawl.
        (shown + ((goal - shown) * (1.0 - (-EASE_RATE * dt).exp())).max(0.05 * dt)).min(goal)
    } else {
        let cap = (goal + CREEP).min(0.99).max(shown);
        shown + (cap - shown) * (1.0 - (-CREEP_RATE * dt).exp())
    }
}

/// Block `i`'s strength with `on` blocks lit, `ran` seconds into the screen (module
/// notes): 1 when lit; otherwise [`UNLIT`], or more where the glow passes. The glow's
/// head runs from the first unlit block to the last and starts again, its tail behind it.
pub fn glow(i: usize, on: usize, ran: f32) -> f32 {
    if i < on {
        return 1.0;
    }
    let span = SEGMENTS.saturating_sub(on);
    if span == 0 || i >= SEGMENTS {
        return UNLIT;
    }
    // The head leaves the bar by its tail's length before it starts again.
    let head = (ran.max(0.0) * GLOW_RATE) as usize % (span + GLOW_TAIL);
    match head.checked_sub(i - on) {
        Some(behind) if behind < GLOW_TAIL => UNLIT + (GLOW - UNLIT) * (1.0 - behind as f32 / GLOW_TAIL as f32),
        _ => UNLIT,
    }
}

/// How many blocks are lit at `percent`.
pub fn lit(percent: u8) -> usize {
    usize::from(percent.min(100)) * SEGMENTS / 100
}

/// A picture of `aspect` (width over height) covering a window of `window` aspect: its
/// width and height and its left and top, percent of the window (the overflow cropped
/// evenly on both sides).
pub fn cover_percent(aspect: f32, window: f32) -> (f32, f32, f32, f32) {
    if aspect <= 0.0 || window <= 0.0 {
        return (100.0, 100.0, 0.0, 0.0);
    }
    if aspect > window {
        let w = 100.0 * aspect / window;
        (w, 100.0, (100.0 - w) / 2.0, 0.0)
    } else {
        let h = 100.0 * window / aspect;
        (100.0, h, 0.0, (100.0 - h) / 2.0)
    }
}

fn pngs_in(dir: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .collect();
    found.sort();
    found
}

/// The player's background pictures (module notes): `named` (the variable's file or
/// folder) alone when given, else [`FILE`] and [`FOLDER`]'s pictures in `beside` (the
/// program's folder).
pub fn backgrounds(beside: Option<&Path>, named: Option<&Path>) -> Vec<PathBuf> {
    if let Some(n) = named {
        return if n.is_dir() { pngs_in(n) } else if n.is_file() { vec![n.to_path_buf()] } else { Vec::new() };
    }
    let Some(dir) = beside else { return Vec::new() };
    let mut found = Vec::new();
    let one = dir.join(FILE);
    if one.is_file() {
        found.push(one);
    }
    found.extend(pngs_in(&dir.join(FOLDER)));
    found
}

fn candidates() -> Vec<PathBuf> {
    let named = std::env::var_os(ENV).filter(|v| !v.is_empty()).map(PathBuf::from);
    let beside = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    backgrounds(beside.as_deref(), named.as_deref())
}

/// A background picture read: the image and its width over its height; why not otherwise.
fn read_background(path: &Path) -> Result<(Image, f32), String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_FILE {
        return Err(format!("{size} bytes: too large"));
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let (w, h, rgba) = crate::save::decode_thumbnail(&bytes).ok_or("not a PNG of 8 bits a channel, RGB or RGBA")?;
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("{w}x{h}: up to {MAX_SIDE} a side"));
    }
    let extent = Extent3d { width: w, height: h, depth_or_array_layers: 1 };
    let mut image = Image::new(extent, TextureDimension::D2, rgba, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD);
    image.sampler = ImageSampler::linear();
    Ok((image, w as f32 / h as f32))
}

struct Kit {
    words: Face,
    detail: Face,
}

/// What the screen last drew: the window's width, the detail line, the step's words, the
/// percent, whether the log-in form was over it.
type Drawn = (i32, Option<String>, &'static str, u8, bool);

/// The screen's state between frames.
#[derive(Default)]
pub(super) struct State {
    last: Option<Drawn>,
    /// The fraction shown.
    shown: f32,
    /// How long the bar has been drawn this rise, seconds (the glow's clock).
    ran: f32,
    kit: Option<Kit>,
    /// The outlines once made: None before, then the image or nothing to draw.
    icon: Option<Option<Handle<Image>>>,
    /// The background of this rise (its aspect), and the file it came from.
    background: Option<(Handle<Image>, f32)>,
    from: Option<PathBuf>,
    /// How many times the screen came up (which of several pictures).
    rises: usize,
}

/// The syncing screen (module notes).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw(
    mut commands: Commands,
    time: Res<Time<Real>>,
    (screen, detail, progress): (Res<SyncingScreen>, Res<SyncingDetail>, Res<SyncingProgress>),
    roots: Query<Entity, With<SyncingRoot>>,
    mut blocks: Query<(&Block, &mut BackgroundColor)>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (data, formats): (Option<Res<GameData>>, Option<Res<CompressedImageFormatSupport>>),
    mut images: ResMut<Assets<Image>>,
    account: Option<Res<crate::account_screen::AccountScreen>>,
    mut st: Local<State>,
) {
    let st = &mut *st;
    // While the log-in form is up (`crate::account_screen`, drawn over this screen) the
    // bar and its words are not drawn: nothing moves until the player has logged in, and
    // the owner took the still bar under the form for a stuck load (2026-12-11, §26.102).
    let form = account.is_some_and(|a| a.is_open());
    let was = st.last.is_some();
    if !screen.0 {
        if was {
            for e in &roots {
                commands.entity(e).despawn();
            }
            st.last = None;
            st.shown = 0.0;
            st.ran = 0.0;
            info!("online syncing screen: down");
        }
        return;
    }
    if !was {
        // Coming up: from nothing, with one of the player's pictures.
        st.shown = 0.0;
        st.ran = 0.0;
        let found = candidates();
        let pick = (!found.is_empty()).then(|| found[st.rises % found.len()].clone());
        st.rises += 1;
        if pick != st.from || st.background.is_none() {
            st.background = pick.as_deref().and_then(|p| match read_background(p) {
                Ok((image, aspect)) => {
                    info!("online syncing screen: background {}", p.display());
                    Some((images.add(image), aspect))
                }
                Err(why) => {
                    warn!("online syncing screen: background {}: {why}", p.display());
                    None
                }
            });
            st.from = pick;
        }
    }
    if !form {
        st.shown = eased(st.shown, *progress, time.delta_secs());
        st.ran += time.delta_secs();
    }
    let width = windows.single().map_or(1280.0, |w| 960.0 * w.width() / w.height().max(1.0));
    let percent = (st.shown * 100.0).floor().clamp(0.0, 100.0) as u8;
    let label = if progress.label.is_empty() { SYNC_TEXT.trim_end_matches('.') } else { progress.label };
    let now: Drawn = (width.round() as i32, detail.0.clone(), label, percent, form);
    if st.last.as_ref() == Some(&now) {
        // Nothing to draw again: only the glow moves on over the blocks that are there.
        let (bright, on) = (amber(255.0), lit(percent));
        for (block, mut color) in &mut blocks {
            let to = bright.with_alpha(glow(block.0, on, st.ran));
            if color.0 != to {
                color.0 = to;
            }
        }
        return;
    }
    st.last = Some(now);
    for e in &roots {
        commands.entity(e).despawn();
    }
    let bc = crate::interface::bc_supported(formats.as_deref());
    let data = data.as_deref();
    let kit = st.kit.get_or_insert_with(|| {
        let large = face(crate::hud::FONT, plain_font(36.0, 15.0), data, &mut images, bc);
        Kit { words: scaled_face(&large, WORDS), detail: scaled_face(&large, DETAIL) }
    });
    let background = st.background.clone();
    // The outlines only on the black screen: made once from the player's own perk
    // picture, decoded to its pixels so its outlines can be drawn from it.
    let icon = if background.is_some() || form {
        None
    } else {
        st.icon
            .get_or_insert_with(|| {
                let bytes = data?.read(SYNC_ICON)?;
                match crate::sync_icon::outline_image(&bytes) {
                    Ok(i) => Some(images.add(i)),
                    Err(e) => {
                        warn!("online syncing screen: {SYNC_ICON}: {e}");
                        None
                    }
                }
            })
            .clone()
    };
    let bright = amber(255.0);
    let cx = width / 2.0;
    let bar_w = (width * BAR_PART).min(BAR_MAX);
    let (left, top) = (cx - bar_w / 2.0, 960.0 - BAR_FROM_BOTTOM);
    let full = Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), overflow: Overflow::clip(), ..default() };
    commands.spawn((SyncingRoot, full, BackgroundColor(Color::BLACK), GlobalZIndex(SYNC_Z))).with_children(|r| {
        if let Some((image, aspect)) = background {
            let (w, h, x, y) = cover_percent(aspect, width / 960.0);
            let node = Node { position_type: PositionType::Absolute, width: Val::Percent(w), height: Val::Percent(h), left: Val::Percent(x), top: Val::Percent(y), ..default() };
            r.spawn((node, ImageNode { image_mode: NodeImageMode::Stretch, ..ImageNode::new(image) }));
            // The lower part darkened in three steps, the darkest behind the bar.
            for (height, alpha) in [(340.0, 0.22), (250.0, 0.28), (170.0, 0.34)].into_iter().filter(|_| !form) {
                r.spawn((at(0.0, 960.0 - height, width, height), BackgroundColor(Color::BLACK.with_alpha(alpha))));
            }
        }
        if let Some(image) = icon {
            let y = 960.0 / 2.0 - ICON_SIZE + 20.0;
            r.spawn((at(cx - ICON_SIZE / 2.0, y, ICON_SIZE, ICON_SIZE), ImageNode { color: bright, image_mode: NodeImageMode::Stretch, ..ImageNode::new(image) }));
        }
        if form {
            return;
        }
        // The frame: four lines around the blocks.
        let (fx, fy, fw, fh) = (left - PAD - LINE, top - PAD - LINE, bar_w + 2.0 * (PAD + LINE), BAR_HEIGHT + 2.0 * (PAD + LINE));
        let frame = bright.with_alpha(0.85);
        for (x, y, w, h) in [(fx, fy, fw, LINE), (fx, fy + fh - LINE, fw, LINE), (fx, fy, LINE, fh), (fx + fw - LINE, fy, LINE, fh)] {
            r.spawn((at(x, y, w, h), BackgroundColor(frame)));
        }
        let block = (bar_w - GAP * (SEGMENTS as f32 - 1.0)) / SEGMENTS as f32;
        let on = lit(percent);
        for i in 0..SEGMENTS {
            let color = bright.with_alpha(glow(i, on, st.ran));
            r.spawn((Block(i), at(left + i as f32 * (block + GAP), top, block, BAR_HEIGHT), BackgroundColor(color)));
        }
        let words_top = fy - kit.words.font.size - 8.0;
        crate::weapon_wheel::draw::text(r, &kit.words, label, fx, words_top, -1, bright);
        crate::weapon_wheel::draw::text(r, &kit.words, &format!("{percent}%"), fx + fw, words_top, 1, bright);
        if let Some(line) = &detail.0 {
            crate::weapon_wheel::draw::text(r, &kit.detail, line, cx, fy + fh + 10.0, 0, bright.with_alpha(0.75));
        }
    });
    if !was {
        info!("online syncing screen: up ({SYNC_TEXT})");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(fraction: f32) -> SyncingProgress {
        SyncingProgress { fraction, label: "", measured: false }
    }

    #[test]
    fn the_bar_eases_to_a_step_creeps_on_and_never_goes_back() {
        // To the step, not past it in one frame.
        let mut shown = 0.0;
        for _ in 0..600 {
            let next = eased(shown, step(0.5), 1.0 / 60.0);
            assert!(next >= shown);
            shown = next;
        }
        assert!((0.5..=0.5 + CREEP).contains(&shown), "{shown}");
        // A long step: on a little, never to the next step's place.
        for _ in 0..60_000 {
            shown = eased(shown, step(0.5), 1.0 / 60.0);
        }
        assert!(shown > 0.5 && shown <= 0.5 + CREEP + 1e-4, "{shown}");
        // A step that names less (a second trip's loading) does not take the bar back.
        assert!(eased(shown, step(0.2), 1.0 / 60.0) >= shown);
        // Never full before the end is told.
        let mut last = 0.95;
        for _ in 0..60_000 {
            last = eased(last, step(0.95), 1.0 / 60.0);
        }
        assert!(last <= 0.99);
        assert_eq!(eased(0.3, step(1.0), 100.0), 1.0);
    }

    #[test]
    fn bytes_fetched_are_shown_as_they_are() {
        let got = SyncingProgress { fraction: 0.25, label: "", measured: true };
        assert_eq!(eased(0.9, got, 1.0 / 60.0), 0.25);
    }

    #[test]
    fn a_glow_runs_over_the_unlit_blocks_only() {
        let on = 10;
        for frame in 0..600 {
            let ran = frame as f32 / 60.0;
            let all: Vec<f32> = (0..SEGMENTS).map(|i| glow(i, on, ran)).collect();
            assert!(all[..on].iter().all(|&a| a == 1.0), "the lit blocks stay lit");
            assert!(all[on..].iter().all(|&a| (UNLIT..=GLOW).contains(&a)), "{all:?}");
            assert!(all[on..].iter().filter(|&&a| a > UNLIT).count() <= GLOW_TAIL);
        }
        // It starts at the first unlit block and reaches the last.
        assert_eq!(glow(on, on, 0.0), GLOW);
        assert!((0..600).any(|f| glow(SEGMENTS - 1, on, f as f32 / 60.0) == GLOW));
        // A full bar has none; nothing breaks past its end.
        assert!((0..SEGMENTS).all(|i| glow(i, SEGMENTS, 1.0) == 1.0));
        assert_eq!(glow(SEGMENTS, 0, 1.0), UNLIT);
    }

    #[test]
    fn the_blocks_lit() {
        assert_eq!(lit(0), 0);
        assert_eq!(lit(50), SEGMENTS / 2);
        assert_eq!(lit(100), SEGMENTS);
        assert_eq!(lit(250), SEGMENTS);
    }

    #[test]
    fn a_picture_covers_the_window_cropped_evenly() {
        // A wider picture: full height, the sides cropped.
        let (w, h, x, y) = cover_percent(2.0, 1.0);
        assert_eq!((w, h, x, y), (200.0, 100.0, -50.0, 0.0));
        // A taller one: full width, top and bottom cropped.
        let (w, h, x, y) = cover_percent(1.0, 2.0);
        assert_eq!((w, h, x, y), (100.0, 200.0, 0.0, -50.0));
        assert_eq!(cover_percent(0.0, 1.0), (100.0, 100.0, 0.0, 0.0));
    }

    #[test]
    fn the_players_pictures_are_the_file_and_the_folders() {
        let dir = std::env::temp_dir().join(format!("nvf-sync-screen-{}", std::process::id()));
        let folder = dir.join(FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        assert!(backgrounds(Some(&dir), None).is_empty());
        for f in [dir.join(FILE), folder.join("b.PNG"), folder.join("a.png"), folder.join("notes.txt")] {
            std::fs::write(f, b"x").unwrap();
        }
        assert_eq!(backgrounds(Some(&dir), None), vec![dir.join(FILE), folder.join("a.png"), folder.join("b.PNG")]);
        // The variable's file or folder alone.
        assert_eq!(backgrounds(Some(&dir), Some(&folder.join("a.png"))), vec![folder.join("a.png")]);
        assert_eq!(backgrounds(Some(&dir), Some(&folder)).len(), 2);
        assert!(backgrounds(Some(&dir), Some(&dir.join("none.png"))).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
