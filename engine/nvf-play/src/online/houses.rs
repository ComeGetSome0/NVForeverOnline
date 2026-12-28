//! A house's panel at its door on an online server (docs/design/online-server.md §26.119;
//! the owner, 2026-12-13: dealing with a house is to be pleasant, not a line of words at
//! the top of the screen: aiming at it shows its price and what there is to know as a
//! part of the screen, it is bought right there, and a house with an owner shows only its
//! owner's name).
//!
//! The server owns the houses (nvforever `online::server::housing`) and tells this game
//! of each as this player reads it ([`Card`]); nvforever's `online::houses` moves that
//! and this player's purchase over the link. Here:
//!
//! - **Shown** while the crosshair is on one of a house's doors outside ([`follow`], after
//!   the target is found): a framed panel over the place of the crosshair's prompt
//!   ([`Panel::of`]). For sale: "For sale", its price, its upkeep, and the Activate
//!   control's "Buy". One's own: "Your house", how long its upkeep is paid, and that the
//!   rest is done at a bank (§26.290). Another
//!   player's: "Owner" and its name, nothing more (one it lets in reads "You are a guest"
//!   under it).
//! - **Bought there**: Activate on a house for sale asks once more ("Confirm: buy for N
//!   caps", [`CONFIRM`] seconds to press again, so no house is bought by a slip of the
//!   finger), then asks the server ([`Houses::out`]); the server's new card ("Your
//!   house") is the answer, or its words why not. With too few caps the line is greyed and
//!   says so, and Activate does nothing.
//! - **The door's own prompt** ("Inaccessible") is not drawn and Activate does
//!   not go to the door while the server does not let this player through it
//!   ([`holds`], [`take_activate`]): the panel stands for it. A door the player passes
//!   (its own house, one it is a guest of) keeps its prompt, under the panel.
//!
//! The words are this game's own, in English: the HUD's font has no Cyrillic letters yet.
//!
//! Log lines: `house panel: …`.

use crate::interface::{amber, at, face, plain_font, Face};
use crate::sim::SimState;
use crate::PlaySet;
use bevy::image::CompressedImageFormatSupport;
use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use fnv_sim::FormId;
use nvf_assets::GameData;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Seconds the purchase waits for its second press [design].
pub const CONFIRM: f64 = 5.0;
/// Seconds a purchase asked waits for the server's answer before the panel offers it again.
const ANSWER: f64 = 4.0;
/// Bottle caps [observed: FalloutNV.esm Caps001].
const CAPS: FormId = FormId(0x0F);

/// What this player is to a house.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    #[default]
    Stranger,
    Owner,
    /// Its owner lets this player in (on its list, or of its party).
    Guest,
}

/// A house as the server tells it to this player.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Card {
    pub id: u16,
    /// Its doors outside (references).
    pub doors: Vec<u32>,
    pub title: String,
    pub price: u32,
    pub upkeep: u32,
    /// Days a period of upkeep lasts.
    pub days: u16,
    /// Empty: for sale.
    pub owner: String,
    pub role: Role,
    /// The owner's: days of upkeep paid ahead (the house's account counted); negative: days before the house is lost.
    pub left: i16,
}

/// The houses as this player's game knows them (module notes).
#[derive(Resource, Debug, Default)]
pub struct Houses {
    pub cards: Vec<Card>,
    /// The houses this player asks to buy, for nvforever to send.
    pub out: Vec<u16>,
    /// The purchase waiting for its second press: the house and until when.
    armed: Option<(u16, f64)>,
    /// The purchase asked of the server: the house and until when its answer is awaited.
    asked: Option<(u16, f64)>,
    /// What is drawn now.
    shown: Option<Panel>,
}

impl Houses {
    /// The server's word on a house: a new one, or one changed.
    pub fn told(&mut self, card: Card) {
        info!("house panel: {} ({}): {}", card.title, card.id, if card.owner.is_empty() { format!("for sale, {} caps", card.price) } else { format!("{}'s", card.owner) });
        // Its answer to a purchase asked.
        if self.asked.is_some_and(|a| a.0 == card.id) {
            self.asked = None;
        }
        match self.cards.iter_mut().find(|c| c.id == card.id) {
            Some(c) => *c = card,
            None => self.cards.push(card),
        }
    }

    /// The house whose door outside `door` is.
    pub fn at(&self, door: u32) -> Option<&Card> {
        self.cards.iter().find(|c| c.doors.contains(&door))
    }

    /// Off the server: no houses.
    pub fn clear(&mut self) {
        if !self.cards.is_empty() || self.shown.is_some() || !self.out.is_empty() {
            *self = Houses::default();
        }
        HELD.store(0, Ordering::Relaxed);
    }

    /// What is drawn now.
    pub fn shown(&self) -> Option<&Panel> {
        self.shown.as_ref()
    }
}

/// How the panel's purchase stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Offered,
    /// Pressed once.
    Armed,
    /// Asked of the server.
    Asked,
}

/// The panel as drawn: its head, the line under it, rows of a word and its figure, a
/// note, and the action line with whether it is greyed.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Panel {
    pub title: String,
    pub state: String,
    pub rows: Vec<(String, String)>,
    pub note: Option<String>,
    pub action: Option<(String, bool)>,
}

fn caps(n: u32) -> String {
    format!("{n} caps")
}

fn days(n: i64) -> String {
    if n == 1 {
        "1 day".into()
    } else {
        format!("{n} days")
    }
}

impl Panel {
    /// The panel of house `c` for a player who carries `held` caps: `passes` whether the
    /// server lets it through the door, `step` how its purchase stands, `key` the Activate
    /// control's prompt ("E)").
    pub fn of(c: &Card, passes: bool, held: i64, step: Step, key: &str) -> Panel {
        let upkeep = (c.upkeep > 0).then(|| ("Upkeep".to_string(), format!("{} / {}", caps(c.upkeep), days(i64::from(c.days)))));
        let mut p = Panel { title: c.title.clone(), ..default() };
        if c.owner.is_empty() {
            p.state = "For sale".into();
            p.rows.push(("Price".into(), caps(c.price)));
            p.rows.extend(upkeep);
            // The server lets this player through any door (an admin): Activate is the door's,
            // and the house is not bought here (the server's `house give`).
            p.action = (!passes).then(|| match step {
                Step::Asked => ("Buying...".into(), true),
                _ if held < i64::from(c.price) => (format!("Not enough caps (you have {})", held.max(0)), true),
                Step::Armed => (format!("{key} Confirm: buy for {}", caps(c.price)), false),
                Step::Offered => (format!("{key} Buy"), false),
            });
        } else if c.role == Role::Owner {
            p.state = "Your house".into();
            p.rows.extend(upkeep);
            match c.left {
                n if n < 0 => {
                    p.rows.push(("Not paid".into(), format!("lost in {}", days(i64::from(-n)))));
                    p.note = Some("Pay at a bank".into());
                }
                n => {
                    p.rows.push(("Paid for".into(), days(i64::from(n))));
                    p.note = Some("Upkeep, guests and sale: at a bank".into());
                }
            }
        } else {
            p.rows.push(("Owner".into(), c.owner.clone()));
            p.note = (c.role == Role::Guest).then(|| "You are a guest".to_string());
        }
        p
    }
}

/// The door whose Activate and prompt the panel holds this frame (0: none).
static HELD: AtomicU32 = AtomicU32::new(0);
/// Activate was pressed on that door ([`take_activate`]), not yet looked at.
static PRESSED: AtomicBool = AtomicBool::new(false);

/// Whether a house's panel stands for the prompt of what the crosshair is on
/// (`crate::reticle`).
pub fn holds() -> bool {
    HELD.load(Ordering::Relaxed) != 0
}

/// Activate on reference `door` (`crate::activate`): whether the panel takes it (the
/// door is a house's the server does not let this player through).
pub fn take_activate(door: u32) -> bool {
    let held = door != 0 && HELD.load(Ordering::Relaxed) == door;
    if held {
        PRESSED.store(true, Ordering::Relaxed);
    }
    held
}

/// After the target is found, before Activate acts on it (module notes).
pub(crate) fn follow(target: Res<crate::activate::Target>, houses: Option<ResMut<Houses>>, sim: Res<SimState>, time: Res<Time<Real>>, bindings: Option<Res<crate::bindings::Bindings>>) {
    let pressed = PRESSED.swap(false, Ordering::Relaxed);
    let Some(mut houses) = houses else { return };
    let h = &mut *houses;
    let now = time.elapsed_secs_f64();
    let door = target.0.as_ref().map(|t| t.form_id).filter(|d| h.at(*d).is_some());
    let Some((door, card)) = door.and_then(|d| Some((d, h.at(d)?.clone()))) else {
        if h.shown.take().is_some() {
            info!("house panel: gone (the crosshair left the door)");
        }
        h.armed = None;
        HELD.store(0, Ordering::Relaxed);
        return;
    };
    let passes = sim.world.door_granted(FormId(door));
    let held = sim.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).map_or(0, |inv| i64::from(inv.count(CAPS)));
    h.armed = h.armed.filter(|a| a.0 == card.id && now < a.1);
    h.asked = h.asked.filter(|a| a.0 == card.id && now < a.1);
    let for_sale = card.owner.is_empty() && !passes;
    if pressed && for_sale && h.asked.is_none() && held >= i64::from(card.price) {
        if h.armed.take().is_some() {
            info!("house panel: {} ({}): asked to buy for {} caps", card.title, card.id, card.price);
            h.out.push(card.id);
            h.asked = Some((card.id, now + ANSWER));
        } else {
            h.armed = Some((card.id, now + CONFIRM));
        }
    }
    let step = match (h.asked, h.armed) {
        (Some(_), _) => Step::Asked,
        (_, Some(_)) => Step::Armed,
        _ => Step::Offered,
    };
    let key = bindings.as_deref().map_or_else(|| "E)".to_string(), |b| b.prompt(crate::bindings::Control::Activate));
    let panel = Panel::of(&card, passes, held, step, &key);
    if h.shown.as_ref() != Some(&panel) {
        info!("house panel: {}: {}{}{}", panel.title, if panel.state.is_empty() { String::new() } else { format!("{}; ", panel.state) }, panel.rows.iter().map(|r| format!("{} {}", r.0, r.1)).collect::<Vec<_>>().join(", "), panel.action.as_ref().map_or(String::new(), |a| format!("; {}", a.0)));
        h.shown = Some(panel);
    }
    HELD.store(if passes { 0 } else { door }, Ordering::Relaxed);
}

/// Play left (a menu, a loading screen): nothing is drawn and nothing held.
fn leave_play(houses: Option<ResMut<Houses>>) {
    if let Some(mut h) = houses {
        h.shown = None;
        h.armed = None;
    }
    HELD.store(0, Ordering::Relaxed);
    PRESSED.store(false, Ordering::Relaxed);
}

pub struct OnlineHousesPlugin;

impl Plugin for OnlineHousesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Houses>().add_systems(OnExit(crate::PlayState::Playing), leave_play);
        if app.world().contains_resource::<bevy::asset::io::embedded::EmbeddedAssetRegistry>() {
            app.add_systems(Update, draw.in_set(PlaySet::Ui));
        }
    }
}

// ---- drawing [design: ours; interface units, 960 to the view's height] -------------------

/// The panel's bottom edge, down from the view's middle: over the crosshair's prompt
/// (`crate::reticle`, its action line at 326.5).
const BOTTOM: f32 = 286.0;
/// The least width, the room inside the frame, and between a row's word and its figure.
const MIN_WIDTH: f32 = 300.0;
const PAD: f32 = 14.0;
const GAP: f32 = 36.0;
/// The frame's line, and the room around the line under the head.
const LINE: f32 = 2.0;
const RULE_ROOM: f32 = 6.0;
/// The small lines' size against the head's.
const SMALL: f32 = 0.72;
/// How dark the panel's backing is, and a greyed line's strength.
const BACKING: f32 = 0.6;
const GREY: f32 = 0.45;

#[derive(Component)]
struct PanelRoot;

struct Kit {
    large: Face,
    small: Face,
}

/// A line's width in `f`.
fn width(f: &Face, text: &str) -> f32 {
    crate::quick_loot::ink_width(f, text)
}

/// Where the panel's pieces stand: its width and height, and each line's top.
#[derive(Debug, Clone, PartialEq)]
struct Laid {
    size: Vec2,
    title: f32,
    rule: f32,
    state: Option<f32>,
    rows: Vec<f32>,
    note: Option<f32>,
    action: Option<f32>,
}

/// The panel laid out for lines `large` and `small` high, the widest line `widest` wide.
fn lay(p: &Panel, large: f32, small: f32, widest: f32) -> Laid {
    let pitch = small + 4.0;
    let mut y = PAD;
    let title = y;
    y += large + RULE_ROOM;
    let rule = y;
    y += LINE + RULE_ROOM;
    let mut line = |on: bool, high: f32| {
        on.then(|| {
            let top = y;
            y += high;
            top
        })
    };
    let state = line(!p.state.is_empty(), pitch);
    let rows = p.rows.iter().filter_map(|_| line(true, pitch)).collect();
    let note = line(p.note.is_some(), pitch);
    let action = line(p.action.is_some(), pitch + RULE_ROOM).map(|top| top + RULE_ROOM);
    Laid { size: Vec2::new((widest + 2.0 * PAD).max(MIN_WIDTH), y + PAD), title, rule, state, rows, note, action }
}

#[allow(clippy::too_many_arguments)]
fn draw(
    mut commands: Commands,
    houses: Res<Houses>,
    roots: Query<Entity, With<PanelRoot>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    (data, formats): (Option<Res<GameData>>, Option<Res<CompressedImageFormatSupport>>),
    mut images: ResMut<Assets<Image>>,
    mut last: Local<Option<(Panel, i32)>>,
    mut kit: Local<Option<Kit>>,
) {
    let view = windows.single().map_or(1280.0, |w| 960.0 * w.width() / w.height().max(1.0));
    let now = houses.shown.clone().map(|p| (p, view.round() as i32));
    if now == *last {
        return;
    }
    *last = now.clone();
    for e in &roots {
        commands.entity(e).despawn();
    }
    let Some((p, _)) = now else { return };
    let bc = crate::interface::bc_supported(formats.as_deref());
    let data = data.as_deref();
    let kit = kit.get_or_insert_with(|| {
        let large = face(crate::hud::FONT, plain_font(36.0, 15.0), data, &mut images, bc);
        Kit { small: crate::interface::scaled_face(&large, SMALL), large }
    });
    let (large, small) = (&kit.large, &kit.small);
    let widest = [width(large, &p.title), width(small, &p.state)]
        .into_iter()
        .chain(p.rows.iter().map(|r| width(small, &r.0) + GAP + width(small, &r.1)))
        .chain(p.note.iter().map(|n| width(small, n)))
        .chain(p.action.iter().map(|a| width(small, &a.0)))
        .fold(0.0, f32::max);
    let laid = lay(&p, large.font.size, small.font.size, widest);
    let (w, h) = (laid.size.x, laid.size.y);
    let (left, top) = (view / 2.0 - w / 2.0, 480.0 + BOTTOM - h);
    let bright = amber(255.0);
    let full = Node { position_type: PositionType::Absolute, width: Val::Percent(100.0), height: Val::Percent(100.0), ..default() };
    commands.spawn((PanelRoot, full, Pickable::IGNORE)).with_children(|r| {
        let mut bar = |x: f32, y: f32, w: f32, h: f32, color: Color| {
            r.spawn((at(left + x, top + y, w, h), BackgroundColor(color), Pickable::IGNORE));
        };
        bar(0.0, 0.0, w, h, Color::BLACK.with_alpha(BACKING));
        // The frame, and the line under the head.
        bar(0.0, 0.0, w, LINE, bright);
        bar(0.0, h - LINE, w, LINE, bright);
        bar(0.0, 0.0, LINE, h, bright);
        bar(w - LINE, 0.0, LINE, h, bright);
        bar(PAD, laid.rule, w - 2.0 * PAD, LINE, bright.with_alpha(0.6));
        let cx = left + w / 2.0;
        let text = crate::weapon_wheel::draw::text;
        text(r, large, &p.title, cx, top + laid.title, 0, bright);
        if let Some(y) = laid.state {
            text(r, small, &p.state, cx, top + y, 0, bright);
        }
        for ((word, figure), y) in p.rows.iter().zip(&laid.rows) {
            text(r, small, word, left + PAD, top + y, -1, bright.with_alpha(0.75));
            text(r, small, figure, left + w - PAD, top + y, 1, bright);
        }
        if let (Some(n), Some(y)) = (&p.note, laid.note) {
            text(r, small, n, cx, top + y, 0, bright.with_alpha(0.75));
        }
        if let (Some((a, grey)), Some(y)) = (&p.action, laid.action) {
            text(r, small, a, cx, top + y, 0, bright.with_alpha(if *grey { GREY } else { 1.0 }));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> Card {
        Card { id: 3, doors: vec![0x0012_5BB1], title: "Abandoned Shack".into(), price: 5000, upkeep: 250, days: 7, ..default() }
    }

    /// For sale: the price, the upkeep and Buy, which asks once more; too few caps greys it.
    #[test]
    fn a_house_for_sale_shows_its_price_and_is_bought_in_two_presses() {
        let p = Panel::of(&card(), false, 6000, Step::Offered, "E)");
        assert_eq!((p.title.as_str(), p.state.as_str()), ("Abandoned Shack", "For sale"));
        assert_eq!(p.rows, vec![("Price".to_string(), "5000 caps".to_string()), ("Upkeep".to_string(), "250 caps / 7 days".to_string())]);
        assert_eq!(p.action, Some(("E) Buy".into(), false)));
        assert_eq!(Panel::of(&card(), false, 6000, Step::Armed, "E)").action, Some(("E) Confirm: buy for 5000 caps".into(), false)));
        assert_eq!(Panel::of(&card(), false, 6000, Step::Asked, "E)").action, Some(("Buying...".into(), true)));
        assert_eq!(Panel::of(&card(), false, 120, Step::Armed, "E)").action, Some(("Not enough caps (you have 120)".into(), true)));
        // No upkeep: no row for it. A door the server lets one through is the door's.
        let free = Panel::of(&Card { upkeep: 0, ..card() }, true, 6000, Step::Offered, "E)");
        assert_eq!((free.rows.len(), free.action), (1, None));
    }

    /// With an owner: only its name; one's own: how its upkeep stands.
    #[test]
    fn a_house_with_an_owner_shows_its_name_and_ones_own_its_upkeep() {
        let other = Panel::of(&Card { owner: "Ann".into(), ..card() }, false, 0, Step::Offered, "E)");
        assert_eq!((other.state.as_str(), other.rows.clone(), other.note.clone(), other.action.clone()), ("", vec![("Owner".to_string(), "Ann".to_string())], None, None));
        let guest = Panel::of(&Card { owner: "Ann".into(), role: Role::Guest, ..card() }, true, 0, Step::Offered, "E)");
        assert_eq!(guest.note.as_deref(), Some("You are a guest"));
        let mine = Panel::of(&Card { owner: "Me".into(), role: Role::Owner, left: 1, ..card() }, true, 0, Step::Offered, "E)");
        assert_eq!((mine.state.as_str(), mine.rows.last().cloned(), mine.action.clone()), ("Your house", Some(("Paid for".to_string(), "1 day".to_string())), None));
        let behind = Panel::of(&Card { owner: "Me".into(), role: Role::Owner, left: -3, ..card() }, true, 0, Step::Offered, "E)");
        assert_eq!((behind.rows.last().cloned(), behind.note.as_deref()), (Some(("Not paid".to_string(), "lost in 3 days".to_string())), Some("Pay at a bank")));
    }

    /// The server's word replaces a house's card and answers a purchase asked.
    #[test]
    fn a_card_told_again_replaces_the_house_and_answers_the_purchase() {
        let mut h = Houses::default();
        h.told(card());
        h.asked = Some((3, 10.0));
        h.told(Card { owner: "Me".into(), role: Role::Owner, left: 7, ..card() });
        assert_eq!((h.cards.len(), h.asked, h.at(0x0012_5BB1).map(|c| c.owner.as_str()), h.at(1).is_some()), (1, None, Some("Me"), false));
    }

    /// The frame holds every line, each under the one before; it is never narrower than
    /// its least width.
    #[test]
    fn the_panel_holds_its_lines_in_order() {
        let p = Panel::of(&card(), false, 6000, Step::Offered, "E)");
        let l = lay(&p, 36.0, 26.0, 180.0);
        let tops: Vec<f32> = [Some(l.title), Some(l.rule), l.state].into_iter().flatten().chain(l.rows.iter().copied()).chain(l.note).chain(l.action).collect();
        assert!(tops.windows(2).all(|w| w[0] < w[1]), "{tops:?}");
        assert_eq!((l.rows.len(), l.note, l.size.x), (2, None, MIN_WIDTH));
        assert!(l.action.unwrap() + 26.0 + PAD <= l.size.y + 4.0);
        assert_eq!(lay(&p, 36.0, 26.0, 500.0).size.x, 500.0 + 2.0 * PAD);
    }
}
